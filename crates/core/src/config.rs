use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub model: Option<String>,
    pub source: Option<String>,
    pub threads: i32,
    pub partial_interval_ms: u64,
    pub tail_ms: u64,
    pub min_length_ms: u64,
    pub max_length_ms: u64,
    pub final_full_max_ms: u64,
    /// Silence between speech segments that starts a new sentence in the final text; 0 never splits.
    pub final_split_silence_ms: u64,
    /// Catalog id of the model that decodes the final text; empty in the file means none.
    pub final_model: Option<String>,
    pub dictionary: Option<PathBuf>,
    /// Whether to use the term list that comes with KoeInput.
    pub builtin_terms: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: None,
            source: None,
            threads: 8,
            partial_interval_ms: 500,
            tail_ms: 250,
            min_length_ms: 500,
            max_length_ms: 120_000,
            final_full_max_ms: 30_000,
            final_split_silence_ms: 1000,
            final_model: None,
            dictionary: None,
            builtin_terms: true,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read or write config: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid config: {0}")]
    Parse(String),
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let mut cfg: Config =
                toml::from_str(&text).map_err(|e| ConfigError::Parse(e.to_string()))?;
            cfg.validate()?;
            cfg.final_model = cfg.final_model.filter(|id| !id.is_empty());
            Ok(cfg)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}

impl Config {
    fn validate(&self) -> Result<(), ConfigError> {
        fn check(key: &str, v: i64, lo: i64, hi: i64) -> Result<(), ConfigError> {
            if (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(ConfigError::Parse(format!(
                    "{key} = {v} is out of range ({lo} to {hi})"
                )))
            }
        }
        let ms = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        check("threads", self.threads.into(), 1, 256)?;
        check(
            "partial_interval_ms",
            ms(self.partial_interval_ms),
            100,
            10_000,
        )?;
        check("tail_ms", ms(self.tail_ms), 0, 2_000)?;
        check("min_length_ms", ms(self.min_length_ms), 0, 10_000)?;
        check("max_length_ms", ms(self.max_length_ms), 1_000, 600_000)?;
        check("final_full_max_ms", ms(self.final_full_max_ms), 0, 120_000)?;
        check(
            "final_split_silence_ms",
            ms(self.final_split_silence_ms),
            0,
            10_000,
        )?;
        if self.min_length_ms > self.max_length_ms {
            return Err(ConfigError::Parse(format!(
                "min_length_ms = {} must not exceed max_length_ms = {}",
                self.min_length_ms, self.max_length_ms
            )));
        }
        Ok(())
    }
}

pub fn set_model(path: &Path, model_id: &str) -> Result<(), ConfigError> {
    set_value(path, "model", model_id)
}

/// `None` writes an empty `final_model`, which keeps a comment above the key.
pub fn set_final_model(path: &Path, model_id: Option<&str>) -> Result<(), ConfigError> {
    set_value(path, "final_model", model_id.unwrap_or(""))
}

fn set_value(path: &Path, key: &str, value: &str) -> Result<(), ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| ConfigError::Parse(e.to_string()))?;
    doc[key] = toml_edit::value(value);
    Ok(write_atomic(path, &doc.to_string())?)
}

/// Follows symlinks to the file that would be written, including links whose target does not exist yet.
fn resolve_target(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    let mut cur = path.to_path_buf();
    // Bounded like the kernel's own limit, so a link loop ends.
    for _ in 0..40 {
        match std::fs::read_link(&cur) {
            Ok(target) => {
                cur = match cur.parent() {
                    Some(parent) => parent.join(target),
                    None => target,
                };
            }
            Err(_) => break,
        }
    }
    cur
}

/// Writes through a temporary file and a rename. A symlinked `path` is resolved first,
/// because renaming over a symlink would replace it with a regular file.
pub fn write_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    let path = &resolve_target(path);
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let dir = parent.unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".tmp{}", std::process::id()));
    let tmp = dir.join(tmp_name);
    let result = std::fs::write(&tmp, contents).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paths {
    pub config_file: PathBuf,
    pub dictionary_file: PathBuf,
    pub terms_file: PathBuf,
    pub models_dir: PathBuf,
    pub catalog_file: PathBuf,
    pub builtin_terms_file: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        Self::from_vars(|k| std::env::var(k).ok())
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Self {
        let get = |k: &str| get(k).filter(|v| !v.is_empty());
        let home = PathBuf::from(get("HOME").unwrap_or_else(|| "/".into()));
        let config_home = get("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".config"));
        let data_home = get("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".local/share"));
        let data_dir = get("KOEINPUT_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/share/koeinput"));
        let config_dir = config_home.join("koeinput");
        Self {
            config_file: config_dir.join("config.toml"),
            dictionary_file: config_dir.join("dictionary.tsv"),
            terms_file: config_dir.join("terms.tsv"),
            models_dir: data_home.join("koeinput/models"),
            catalog_file: data_dir.join("models.toml"),
            builtin_terms_file: data_dir.join("terms.tsv"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = load(&dir.path().join("none.toml")).unwrap();
        assert_eq!(cfg, Config::default());
        assert_eq!(cfg.threads, 8);
        assert_eq!(cfg.partial_interval_ms, 500);
        assert_eq!(cfg.tail_ms, 250);
        assert_eq!(cfg.min_length_ms, 500);
        assert_eq!(cfg.max_length_ms, 120_000);
        assert_eq!(cfg.final_full_max_ms, 30_000);
        assert_eq!(cfg.final_split_silence_ms, 1000);
    }

    #[test]
    fn values_override_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        std::fs::write(&p, "model = \"zipformer-ja\"\nthreads = 4\n").unwrap();
        let cfg = load(&p).unwrap();
        assert_eq!(cfg.model.as_deref(), Some("zipformer-ja"));
        assert_eq!(cfg.threads, 4);
        assert_eq!(cfg.tail_ms, 250);
    }

    #[test]
    fn unknown_key_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        std::fs::write(&p, "modle = \"x\"\n").unwrap();
        assert!(matches!(load(&p), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn set_model_keeps_other_keys_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/c.toml");
        set_model(&p, "parakeet-ja").unwrap();
        assert_eq!(load(&p).unwrap().model.as_deref(), Some("parakeet-ja"));
        std::fs::write(&p, "# mine\nthreads = 4\nmodel = \"a\"\n").unwrap();
        set_model(&p, "b").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("# mine"));
        assert!(text.contains("threads = 4"));
        assert_eq!(load(&p).unwrap().model.as_deref(), Some("b"));
    }

    #[test]
    fn final_model_is_none_by_default_and_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        assert_eq!(Config::default().final_model, None);
        std::fs::write(&p, "final_model = \"\"\n").unwrap();
        assert_eq!(load(&p).unwrap().final_model, None);
        std::fs::write(&p, "final_model = \"cohere-transcribe\"\n").unwrap();
        assert_eq!(
            load(&p).unwrap().final_model.as_deref(),
            Some("cohere-transcribe")
        );
    }

    #[test]
    fn set_final_model_sets_and_clears_keeping_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/c.toml");
        set_final_model(&p, Some("cohere-transcribe")).unwrap();
        assert_eq!(
            load(&p).unwrap().final_model.as_deref(),
            Some("cohere-transcribe")
        );
        std::fs::write(
            &p,
            "# mine\nmodel = \"a\"\n# second stage\nfinal_model = \"b\"\n",
        )
        .unwrap();
        set_final_model(&p, None).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("# mine"), "{text}");
        assert!(text.contains("# second stage"), "{text}");
        let cfg = load(&p).unwrap();
        assert_eq!(cfg.final_model, None);
        assert_eq!(cfg.model.as_deref(), Some("a"));
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("c.toml")]);
    }

    #[test]
    fn paths_follow_xdg_and_data_dir_override() {
        let vars: HashMap<&str, &str> = [
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("KOEINPUT_DATA_DIR", "/repo/data"),
        ]
        .into();
        let p = Paths::from_vars(|k| vars.get(k).map(|v| v.to_string()));
        assert_eq!(p.config_file, PathBuf::from("/cfg/koeinput/config.toml"));
        assert_eq!(
            p.dictionary_file,
            PathBuf::from("/cfg/koeinput/dictionary.tsv")
        );
        assert_eq!(p.terms_file, PathBuf::from("/cfg/koeinput/terms.tsv"));
        assert_eq!(p.builtin_terms_file, PathBuf::from("/repo/data/terms.tsv"));
        assert_eq!(
            p.models_dir,
            PathBuf::from("/h/.local/share/koeinput/models")
        );
        assert_eq!(p.catalog_file, PathBuf::from("/repo/data/models.toml"));
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".to_string()));
        assert_eq!(
            p.config_file,
            PathBuf::from("/h/.config/koeinput/config.toml")
        );
        assert_eq!(
            p.catalog_file,
            PathBuf::from("/usr/share/koeinput/models.toml")
        );
        assert_eq!(
            p.builtin_terms_file,
            PathBuf::from("/usr/share/koeinput/terms.tsv")
        );
    }

    #[test]
    fn builtin_terms_are_on_unless_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        assert!(load(&p).unwrap().builtin_terms);
        std::fs::write(&p, "builtin_terms = false\n").unwrap();
        assert!(!load(&p).unwrap().builtin_terms);
    }

    #[test]
    fn set_model_writes_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a/b/c.toml");
        set_model(&p, "x").unwrap();
        assert_eq!(load(&p).unwrap().model.as_deref(), Some("x"));
        set_model(&p, "y").unwrap();
        assert_eq!(load(&p).unwrap().model.as_deref(), Some("y"));
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("c.toml")]);
    }

    #[cfg(unix)]
    #[test]
    fn set_model_keeps_a_symlinked_config() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles/config.toml");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "threads = 2\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        set_model(&link, "x").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(load(&real).unwrap().model.as_deref(), Some("x"));
        assert_eq!(load(&real).unwrap().threads, 2);
    }

    #[cfg(unix)]
    #[test]
    fn set_model_writes_through_a_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles/config.toml");
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink("dotfiles/config.toml", &link).unwrap();
        set_model(&link, "x").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(load(&real).unwrap().model.as_deref(), Some("x"));

        let second = dir.path().join("second.toml");
        let hop = dir.path().join("hop.toml");
        std::os::unix::fs::symlink("hop.toml", &second).unwrap();
        std::os::unix::fs::symlink("elsewhere/c.toml", &hop).unwrap();
        set_model(&second, "y").unwrap();
        assert!(std::fs::symlink_metadata(&second).unwrap().is_symlink());
        assert!(std::fs::symlink_metadata(&hop).unwrap().is_symlink());
        assert_eq!(
            load(&dir.path().join("elsewhere/c.toml"))
                .unwrap()
                .model
                .as_deref(),
            Some("y")
        );
    }

    #[test]
    fn empty_env_values_are_ignored() {
        let vars: HashMap<&str, &str> = [
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", ""),
            ("XDG_DATA_HOME", ""),
            ("KOEINPUT_DATA_DIR", ""),
        ]
        .into();
        let p = Paths::from_vars(|k| vars.get(k).map(|v| v.to_string()));
        assert_eq!(
            p.config_file,
            PathBuf::from("/h/.config/koeinput/config.toml")
        );
        assert_eq!(
            p.models_dir,
            PathBuf::from("/h/.local/share/koeinput/models")
        );
        assert_eq!(
            p.catalog_file,
            PathBuf::from("/usr/share/koeinput/models.toml")
        );
        let p = Paths::from_vars(|k| (k == "HOME").then(String::new));
        assert_eq!(
            p.config_file,
            PathBuf::from("/.config/koeinput/config.toml")
        );
    }

    #[test]
    fn rejects_invalid_timing_values() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        let cases = [
            ("partial_interval_ms = 0", "partial_interval_ms"),
            ("partial_interval_ms = 10001", "partial_interval_ms"),
            ("tail_ms = 2001", "tail_ms"),
            ("max_length_ms = 0", "max_length_ms"),
            ("max_length_ms = 600001", "max_length_ms"),
            ("min_length_ms = 10001", "min_length_ms"),
            (
                "min_length_ms = 3000\nmax_length_ms = 2000",
                "min_length_ms",
            ),
            ("threads = 0", "threads"),
            ("threads = 257", "threads"),
            ("final_full_max_ms = 120001", "final_full_max_ms"),
            ("final_split_silence_ms = 10001", "final_split_silence_ms"),
        ];
        for (text, key) in cases {
            std::fs::write(&p, text).unwrap();
            match load(&p) {
                Err(ConfigError::Parse(m)) => assert!(m.contains(key), "{text}: {m}"),
                other => panic!("{text}: {other:?}"),
            }
        }
        std::fs::write(
            &p,
            "tail_ms = 0\nmin_length_ms = 0\nthreads = 1\nfinal_full_max_ms = 0\nfinal_split_silence_ms = 0\n",
        )
        .unwrap();
        assert!(load(&p).is_ok());
        std::fs::write(&p, "final_full_max_ms = 120000\n").unwrap();
        assert_eq!(load(&p).unwrap().final_full_max_ms, 120_000);
        std::fs::write(&p, "final_split_silence_ms = 10000\n").unwrap();
        assert_eq!(load(&p).unwrap().final_split_silence_ms, 10_000);
    }
}
