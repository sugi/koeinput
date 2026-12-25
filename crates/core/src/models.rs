use bzip2::read::BzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const VAD_MODEL_ID: &str = "silero-vad";
pub const DEFAULT_MODEL_ID: &str = "parakeet-ja";

const PROGRESS_STEP: u64 = 4 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("invalid catalog: {0}")]
    Parse(String),
    #[error("download failed: {0}")]
    Download(String),
    #[error("checksum mismatch for {file}: expected {expected}, got {actual}")]
    Checksum {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("unsafe archive entry: {0}")]
    UnsafeArchive(String),
    #[error("model file missing after install: {0}")]
    MissingFile(String),
    #[error("unknown model: {0}")]
    UnknownModel(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// A download that is stored unchanged at `path` inside the model directory.
#[derive(Debug, Clone, Deserialize)]
pub struct ModelFile {
    pub path: String,
    #[serde(flatten)]
    pub download: Download,
}

#[derive(Debug, Clone)]
pub enum Package {
    TarBz2 {
        download: Download,
        root: Option<String>,
    },
    Files {
        first: ModelFile,
        rest: Vec<ModelFile>,
    },
}

#[derive(Debug, Clone)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub license: String,
    pub default: bool,
    /// Role to path inside the model directory.
    pub files: BTreeMap<String, String>,
    pub package: Package,
}

#[derive(Debug)]
pub struct Catalog {
    pub models: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct RawCatalog {
    #[serde(rename = "model")]
    models: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    id: String,
    name: String,
    kind: String,
    license: String,
    #[serde(default)]
    default: bool,
    files: BTreeMap<String, String>,
    format: String,
    url: Option<String>,
    sha256: Option<String>,
    size: Option<u64>,
    archive_root: Option<String>,
    #[serde(default)]
    download: Vec<ModelFile>,
}

impl RawEntry {
    fn into_entry(self) -> Result<ModelEntry, String> {
        let single = match (self.url, self.sha256, self.size) {
            (Some(url), Some(sha256), Some(size)) => Some(Download { url, sha256, size }),
            (None, None, None) => None,
            _ => return Err("`url`, `sha256` and `size` must be given together".into()),
        };
        let mut listed = self.download.into_iter();
        let package = match (self.format.as_str(), single, listed.next()) {
            ("tar.bz2", Some(download), None) => Package::TarBz2 {
                download,
                root: self.archive_root,
            },
            ("file", Some(download), None) => Package::Files {
                first: ModelFile {
                    path: self
                        .files
                        .get("model")
                        .ok_or("`files.model` is missing")?
                        .clone(),
                    download,
                },
                rest: Vec::new(),
            },
            ("files", None, Some(first)) if self.archive_root.is_none() => Package::Files {
                first,
                rest: listed.collect(),
            },
            (format @ ("file" | "tar.bz2"), ..) => {
                return Err(format!(
                    "`format` {format:?} needs `url`, `sha256` and `size`, and no `download`"
                ));
            }
            ("files", ..) => {
                return Err(
                    "`format` \"files\" needs `download`, and no `url`, `sha256`, `size` or `archive_root`"
                        .into(),
                );
            }
            (other, ..) => {
                return Err(format!(
                    "`format` must be `file`, `tar.bz2` or `files`, not {other:?}"
                ));
            }
        };
        Ok(ModelEntry {
            id: self.id,
            name: self.name,
            kind: self.kind,
            license: self.license,
            default: self.default,
            files: self.files,
            package,
        })
    }
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Self, ModelError> {
        let raw: RawCatalog = toml::from_str(text).map_err(|e| ModelError::Parse(e.to_string()))?;
        let mut models: Vec<ModelEntry> = Vec::new();
        for (i, raw) in raw.models.into_iter().enumerate() {
            let id = raw.id.clone();
            let at =
                |problem: String| ModelError::Parse(format!("model {} ({id:?}): {problem}", i + 1));
            let entry = raw.into_entry().map_err(at)?;
            entry.check().map_err(at)?;
            if models.iter().any(|m| m.id == entry.id) {
                return Err(at("duplicate `id`".into()));
            }
            models.push(entry);
        }
        Ok(Self { models })
    }

    pub fn load(path: &Path) -> Result<Self, ModelError> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn default_model(&self) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.default)
    }
}

impl ModelEntry {
    pub fn dir(&self, models_dir: &Path) -> PathBuf {
        models_dir.join(&self.id)
    }

    pub fn file(&self, models_dir: &Path, key: &str) -> Result<PathBuf, ModelError> {
        self.files
            .get(key)
            .map(|f| self.dir(models_dir).join(f))
            .ok_or_else(|| ModelError::MissingFile(format!("{}: no file role {key}", self.id)))
    }

    pub fn is_installed(&self, models_dir: &Path) -> bool {
        let d = self.dir(models_dir);
        d.is_dir() && self.required_paths().all(|f| d.join(f).exists())
    }

    pub fn download_size(&self) -> u64 {
        match &self.package {
            Package::TarBz2 { download, .. } => download.size,
            Package::Files { first, rest } => each(first, rest).map(|f| f.download.size).sum(),
        }
    }

    fn required_paths(&self) -> impl Iterator<Item = &str> {
        let downloaded = match &self.package {
            Package::TarBz2 { .. } => None,
            Package::Files { first, rest } => Some(each(first, rest).map(|f| f.path.as_str())),
        };
        self.files
            .values()
            .map(String::as_str)
            .chain(downloaded.into_iter().flatten())
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        self.check()
            .map_err(|problem| ModelError::Parse(format!("model {:?}: {problem}", self.id)))
    }

    fn check(&self) -> Result<(), String> {
        if !is_single_component(&self.id) {
            return Err("`id` must be a single path component".into());
        }
        for (role, f) in &self.files {
            if !is_relative_path(f) {
                return Err(format!(
                    "`files.{role}` must be a relative path without `.` or `..`"
                ));
            }
        }
        match &self.package {
            Package::TarBz2 { download, root } => {
                if let Some(root) = root
                    && !is_single_component(root)
                {
                    return Err("`archive_root` must be a single path component".into());
                }
                check_sha256(&download.sha256)
            }
            Package::Files { first, rest } => {
                let mut paths = HashSet::new();
                for f in each(first, rest) {
                    let at = |problem: &str| format!("`download` {:?}: {problem}", f.path);
                    if !is_relative_path(&f.path) {
                        return Err(at("`path` must be a relative path without `.` or `..`"));
                    }
                    if !paths.insert(Path::new(&f.path)) {
                        return Err(at("duplicate `path`"));
                    }
                    check_sha256(&f.download.sha256).map_err(|e| at(&e))?;
                }
                for (role, f) in &self.files {
                    if !paths.iter().any(|p| p.starts_with(f)) {
                        return Err(format!("`files.{role}`: no `download` provides {f:?}"));
                    }
                }
                Ok(())
            }
        }
    }
}

fn each<'a>(first: &'a ModelFile, rest: &'a [ModelFile]) -> impl Iterator<Item = &'a ModelFile> {
    std::iter::once(first).chain(rest)
}

fn check_sha256(s: &str) -> Result<(), String> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("`sha256` must be 64 hex digits".into());
    }
    Ok(())
}

fn is_relative_path(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('\0')
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn is_single_component(s: &str) -> bool {
    is_relative_path(s) && !s.contains('/')
}

#[derive(Clone, Copy)]
pub enum InstallSource<'a> {
    Url,
    /// The downloaded file, or the directory that holds the files of a multi-file model.
    File(&'a Path),
}

pub fn install(
    entry: &ModelEntry,
    source: InstallSource,
    models_dir: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, ModelError> {
    entry.validate()?;
    std::fs::create_dir_all(models_dir)?;
    let partial = models_dir.join(format!(".{}.download", entry.id));
    let staging = models_dir.join(format!(".{}.staging", entry.id));
    let old = models_dir.join(format!(".{}.old", entry.id));
    for p in [&partial, &staging, &old] {
        remove_path(p)?;
    }

    let dest = entry.dir(models_dir);
    let result = stage(entry, source, &partial, &staging, progress)
        .and_then(|()| replace_dir(&staging, &dest, &old));
    let _ = remove_path(&partial);
    if result.is_err() {
        let _ = remove_path(&staging);
    }
    result.map(|()| dest)
}

fn replace_dir(new: &Path, dest: &Path, old: &Path) -> Result<(), ModelError> {
    let had_old = match std::fs::rename(dest, old) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if let Err(e) = std::fs::rename(new, dest) {
        if had_old && let Err(back) = std::fs::rename(old, dest) {
            tracing::warn!("could not restore {}: {back}", dest.display());
        }
        return Err(e.into());
    }
    if had_old && let Err(e) = remove_path(old) {
        tracing::warn!("could not remove {}: {e}", old.display());
    }
    Ok(())
}

fn stage(
    entry: &ModelEntry,
    source: InstallSource,
    partial: &Path,
    staging: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), ModelError> {
    if let InstallSource::File(path) = source {
        check_local_source(entry, path)?;
    }
    std::fs::create_dir_all(staging)?;
    let total = entry.download_size();
    match &entry.package {
        Package::TarBz2 { download, root } => {
            fetch(download, source, partial, &mut |done| progress(done, total))?;
            extract(root.as_deref(), partial, staging)?;
        }
        Package::Files { first, rest } => {
            let mut before = 0;
            for f in each(first, rest) {
                let target = checked_join(staging, Path::new(&f.path))?;
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let local = match source {
                    InstallSource::File(dir) if !rest.is_empty() => Some(dir.join(&f.path)),
                    _ => None,
                };
                let source = local.as_deref().map_or(source, InstallSource::File);
                fetch(&f.download, source, &target, &mut |done| {
                    progress(before + done, total)
                })?;
                before += f.download.size;
            }
        }
    }

    for f in entry.required_paths() {
        if !staging.join(f).exists() {
            return Err(ModelError::MissingFile(f.to_string()));
        }
    }
    Ok(())
}

fn check_local_source(entry: &ModelEntry, path: &Path) -> Result<(), ModelError> {
    let shown = path.display();
    let is_dir = std::fs::metadata(path)
        .map_err(|e| std::io::Error::new(e.kind(), format!("{shown}: {e}")))?
        .is_dir();
    let several = matches!(&entry.package, Package::Files { rest, .. } if !rest.is_empty());
    let (kind, problem) = match (several, is_dir) {
        (true, false) => (
            std::io::ErrorKind::NotADirectory,
            "is a file, but this model has several files; give the directory that holds them",
        ),
        (false, true) => (
            std::io::ErrorKind::IsADirectory,
            "is a directory, but this model is one download; give that file",
        ),
        _ => return Ok(()),
    };
    Err(std::io::Error::new(kind, format!("{shown} {problem}")).into())
}

fn fetch(
    download: &Download,
    source: InstallSource,
    dest: &Path,
    progress: &mut dyn FnMut(u64),
) -> Result<(), ModelError> {
    let (file, actual) = match source {
        InstallSource::File(path) => {
            let shown = path.display().to_string();
            let failed = |e: std::io::Error| {
                ModelError::Io(std::io::Error::new(e.kind(), format!("{shown}: {e}")))
            };
            let reader = File::open(path).map_err(failed)?;
            let actual = copy_hashed(reader, dest, download.size, &failed, progress)?;
            (shown, actual)
        }
        InstallSource::Url => {
            let failed = |e: std::io::Error| ModelError::Download(format!("{}: {e}", download.url));
            let response = http_agent()
                .get(&download.url)
                .call()
                .map_err(|e| failed(e.into_io()))?;
            let reader = response.into_body().into_reader();
            let actual = copy_hashed(reader, dest, download.size, &failed, progress)?;
            (download.url.clone(), actual)
        }
    };
    if !actual.eq_ignore_ascii_case(&download.sha256) {
        return Err(ModelError::Checksum {
            file,
            expected: download.sha256.clone(),
            actual,
        });
    }
    Ok(())
}

fn http_agent() -> ureq::Agent {
    // No limit on the whole body: large models take minutes to download.
    // rustls deprecates ring because it has no post-quantum key exchange. That protects
    // secrecy, and these downloads are public files checked against a pinned SHA-256.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .build(),
    )
}

fn copy_hashed(
    reader: impl Read,
    dest: &Path,
    limit: u64,
    read_err: &dyn Fn(std::io::Error) -> ModelError,
    progress: &mut dyn FnMut(u64),
) -> Result<String, ModelError> {
    let mut reader = reader.take(limit.saturating_add(1));
    let mut out = File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut reported = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(read_err)?;
        if n == 0 {
            break;
        }
        if done + n as u64 > limit {
            return Err(read_err(std::io::Error::other(format!(
                "larger than the catalog size ({limit} bytes)"
            ))));
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        done += n as u64;
        if done - reported >= PROGRESS_STEP {
            reported = done;
            progress(done);
        }
    }
    out.flush()?;
    progress(done);
    Ok(hex::encode(hasher.finalize()))
}

fn extract(root: Option<&str>, archive: &Path, staging: &Path) -> Result<(), ModelError> {
    let mut tar = tar::Archive::new(BzDecoder::new(File::open(archive)?));
    for item in tar.entries()? {
        let mut item = item?;
        let path = item.path()?.into_owned();
        let shown = path.display().to_string();
        let kind = item.header().entry_type();
        if !matches!(kind, tar::EntryType::Regular | tar::EntryType::Directory) {
            return Err(ModelError::UnsafeArchive(shown));
        }
        let mut comps = path.components().peekable();
        if let Some(root) = root {
            match comps.next() {
                Some(Component::Normal(first)) if first == root => {}
                _ => return Err(ModelError::UnsafeArchive(shown)),
            }
        }
        let rest: PathBuf = comps.collect();
        if rest.as_os_str().is_empty() {
            continue;
        }
        let target = checked_join(staging, &rest).map_err(|_| ModelError::UnsafeArchive(shown))?;
        if kind == tar::EntryType::Directory {
            std::fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            item.unpack(&target)?;
        }
    }
    Ok(())
}

fn checked_join(base: &Path, rel: &Path) -> Result<PathBuf, ModelError> {
    for c in rel.components() {
        if !matches!(c, Component::Normal(_) | Component::CurDir) {
            return Err(ModelError::UnsafeArchive(rel.display().to_string()));
        }
    }
    Ok(base.join(rel))
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    let r = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match r {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

pub fn remove(entry: &ModelEntry, models_dir: &Path) -> Result<(), ModelError> {
    entry.validate()?;
    match std::fs::remove_dir_all(entry.dir(models_dir)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => Ok(other?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    fn bz_tar(entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        {
            let mut b = tar::Builder::new(&mut enc);
            for (path, data, kind) in entries {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(*kind);
                h.set_size(data.len() as u64);
                h.set_mode(0o644);
                let name = path.as_bytes();
                h.as_old_mut().name[..name.len()].copy_from_slice(name);
                if *kind == tar::EntryType::Symlink {
                    h.set_link_name("/etc/passwd").unwrap();
                }
                h.set_cksum();
                b.append(&h, *data).unwrap();
            }
            b.finish().unwrap();
        }
        enc.finish().unwrap()
    }

    fn entry_for(bytes: &[u8], format: &str) -> ModelEntry {
        parse_one(&model_toml(&[
            ("sha256", &format!("{:?}", sha256(bytes))),
            ("size", &bytes.len().to_string()),
            ("format", &format!("{format:?}")),
            ("files", "{ model = \"m.onnx\" }"),
        ]))
    }

    fn parse_one(toml: &str) -> ModelEntry {
        Catalog::parse(toml).unwrap().models.remove(0)
    }

    fn sha256(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn first_download(e: &mut ModelEntry) -> &mut Download {
        match &mut e.package {
            Package::TarBz2 { download, .. } => download,
            Package::Files { first, .. } => &mut first.download,
        }
    }

    const SEVERAL: [(&str, &[u8]); 3] = [
        ("encoder.onnx", b"graph"),
        ("encoder.onnx.data", b"weights"),
        ("doc/LICENSE", b"license"),
    ];

    fn several_toml(files: &[(&str, &[u8])], base_url: &str) -> String {
        let mut s = String::from(
            "[[model]]\nid = \"s\"\nname = \"S\"\nkind = \"cohere\"\nlicense = \"MIT\"\n\
             format = \"files\"\nfiles = { encoder = \"encoder.onnx\" }\n",
        );
        for (path, bytes) in files {
            s.push_str(&format!(
                "[[model.download]]\npath = {path:?}\nurl = \"{base_url}/{path}\"\nsize = {}\nsha256 = {:?}\n",
                bytes.len(),
                sha256(bytes)
            ));
        }
        s
    }

    fn several(base_url: &str) -> ModelEntry {
        parse_one(&several_toml(&SEVERAL, base_url))
    }

    fn write_files(dir: &Path, files: &[(&str, &[u8])]) {
        for (path, bytes) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
    }

    fn write_tmp(dir: &Path, bytes: &[u8]) -> PathBuf {
        let p = dir.join("a.tar.bz2");
        std::fs::File::create(&p).unwrap().write_all(bytes).unwrap();
        p
    }

    #[test]
    fn repository_catalog_parses_and_has_defaults() {
        let c = Catalog::load(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/models.toml"
        )))
        .unwrap();
        assert_eq!(c.default_model().unwrap().id, DEFAULT_MODEL_ID);
        assert!(c.get(VAD_MODEL_ID).is_some());
        for m in &c.models {
            assert!(!m.files.is_empty(), "{}", m.id);
        }
    }

    #[test]
    fn installs_archive_and_strips_root() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[
            ("root/m.onnx", b"onnx", tar::EntryType::Regular),
            ("root/extra/x.txt", b"x", tar::EntryType::Regular),
        ]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        let dir = install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("m.onnx")).unwrap(), b"onnx");
        assert!(dir.join("extra/x.txt").exists());
        assert!(e.is_installed(&models));
    }

    #[test]
    fn missing_source_file_error_names_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let e = entry_for(b"x", "tar.bz2");
        let src = tmp.path().join("nope.tar.bz2");
        let err = install(
            &e,
            InstallSource::File(&src),
            &tmp.path().join("models"),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("nope.tar.bz2"), "{err}");
    }

    #[test]
    fn checksum_mismatch_leaves_nothing_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[("root/m.onnx", b"onnx", tar::EntryType::Regular)]);
        let src = write_tmp(tmp.path(), &bytes);
        let mut e = entry_for(&bytes, "tar.bz2");
        first_download(&mut e).sha256 = "0".repeat(64);
        let models = tmp.path().join("models");
        assert!(matches!(
            install(&e, InstallSource::File(&src), &models, &mut |_, _| {}),
            Err(ModelError::Checksum { .. })
        ));
        assert!(!e.is_installed(&models));
        assert!(!e.dir(&models).exists());
        let leftovers: Vec<_> = std::fs::read_dir(&models)
            .map(|d| d.collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn rejects_parent_dir_absolute_and_symlink_entries() {
        for bad in [
            vec![("root/../evil", &b"x"[..], tar::EntryType::Regular)],
            vec![("/abs", &b"x"[..], tar::EntryType::Regular)],
            vec![("root/link", &b""[..], tar::EntryType::Symlink)],
            vec![("other/m.onnx", &b"x"[..], tar::EntryType::Regular)],
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let bytes = bz_tar(&bad);
            let src = write_tmp(tmp.path(), &bytes);
            let e = entry_for(&bytes, "tar.bz2");
            let models = tmp.path().join("models");
            let r = install(&e, InstallSource::File(&src), &models, &mut |_, _| {});
            assert!(
                matches!(r, Err(ModelError::UnsafeArchive(_))),
                "{bad:?}: {r:?}"
            );
            assert!(!e.dir(&models).exists());
        }
    }

    #[test]
    fn missing_required_file_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[("root/other.onnx", b"x", tar::EntryType::Regular)]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        assert!(matches!(
            install(&e, InstallSource::File(&src), &models, &mut |_, _| {}),
            Err(ModelError::MissingFile(_))
        ));
        assert!(!e.dir(&models).exists());
    }

    fn model_toml(overrides: &[(&str, &str)]) -> String {
        let mut fields: Vec<(&str, String)> = vec![
            ("id", "\"t\"".into()),
            ("name", "\"T\"".into()),
            ("kind", "\"vad\"".into()),
            ("url", "\"https://example.invalid/t\"".into()),
            ("sha256", format!("\"{}\"", "aB".repeat(32))),
            ("size", "1".into()),
            ("license", "\"MIT\"".into()),
            ("format", "\"tar.bz2\"".into()),
            ("archive_root", "\"root\"".into()),
            ("files", "{ model = \"sub/m.onnx\" }".into()),
        ];
        for (k, v) in overrides {
            fields.iter_mut().find(|(f, _)| f == k).unwrap().1 = v.to_string();
        }
        let mut s = String::from("[[model]]\n");
        for (k, v) in fields {
            s.push_str(&format!("{k} = {v}\n"));
        }
        s
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn serve(files: &[(&str, &[u8])]) -> String {
        use std::io::Read as _;
        let files: BTreeMap<String, Vec<u8>> = files
            .iter()
            .map(|(path, body)| (format!("/{path}"), body.to_vec()))
            .collect();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    req.push(b[0]);
                }
                let req = String::from_utf8(req).unwrap();
                let (status, body) = match req.split(' ').nth(1).and_then(|p| files.get(p)) {
                    Some(body) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b""[..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body);
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn catalog_rejects_unsafe_entries() {
        Catalog::parse(&model_toml(&[])).unwrap();
        Catalog::parse(&model_toml(&[
            ("archive_root", "\"r\""),
            ("format", "\"file\""),
        ]))
        .unwrap();
        let sha63 = format!("\"{}\"", "a".repeat(63));
        let sha_not_hex = format!("\"{}\"", "g".repeat(64));
        for (field, value) in [
            ("id", "\"\""),
            ("id", "\".\""),
            ("id", "\"..\""),
            ("id", "\"a/b\""),
            ("id", "\"a\\u0000\""),
            ("archive_root", "\"..\""),
            ("archive_root", "\"a/b\""),
            ("files", "{ model = \"/abs/m.onnx\" }"),
            ("files", "{ model = \"../x\" }"),
            ("files", "{ model = \"a/../../x\" }"),
            ("files", "{ model = \"\" }"),
            ("format", "\"zip\""),
            ("sha256", sha63.as_str()),
            ("sha256", sha_not_hex.as_str()),
        ] {
            match Catalog::parse(&model_toml(&[(field, value)])) {
                Err(ModelError::Parse(msg)) => {
                    assert!(
                        msg.contains(&format!("`{field}")),
                        "{field} = {value}: {msg}"
                    );
                    assert!(msg.contains("model 1"), "{field} = {value}: {msg}");
                }
                other => panic!("{field} = {value}: {other:?}"),
            }
        }
        let dup = format!("{}{}", model_toml(&[]), model_toml(&[]));
        match Catalog::parse(&dup) {
            Err(ModelError::Parse(msg)) => {
                assert!(msg.contains("model 2") && msg.contains("`id`"), "{msg}")
            }
            other => panic!("duplicate id: {other:?}"),
        }
    }

    #[test]
    fn download_over_catalog_size_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let body: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let size = 1000;
        let mut e = entry_for(&body[..size], "file");
        first_download(&mut e).url = format!("{}/m.onnx", serve(&[("m.onnx", &body)]));
        let models = tmp.path().join("models");
        let r = install(&e, InstallSource::Url, &models, &mut |_, _| {});
        match r {
            Err(ModelError::Download(msg)) => {
                assert!(msg.contains("larger than the catalog size"), "{msg}")
            }
            other => panic!("{other:?}"),
        }
        assert!(names_in(&models).is_empty(), "{:?}", names_in(&models));
    }

    #[test]
    fn installs_from_url() {
        let tmp = tempfile::tempdir().unwrap();
        let body = b"model-bytes".to_vec();
        let mut e = entry_for(&body, "file");
        first_download(&mut e).url = format!("{}/m.onnx", serve(&[("m.onnx", &body)]));
        let models = tmp.path().join("models");
        let mut last = (0, 0);
        let dir = install(&e, InstallSource::Url, &models, &mut |d, t| last = (d, t)).unwrap();
        assert_eq!(std::fs::read(dir.join("m.onnx")).unwrap(), body);
        assert_eq!(last, (body.len() as u64, body.len() as u64));
        assert!(e.is_installed(&models));
        assert_eq!(names_in(&models), ["t"]);
    }

    #[test]
    fn local_read_error_is_io() {
        let tmp = tempfile::tempdir().unwrap();
        let a_dir = tmp.path().join("a-dir");
        std::fs::create_dir(&a_dir).unwrap();
        let e = entry_for(b"x", "file");
        let models = tmp.path().join("models");
        for src in [a_dir, tmp.path().join("missing")] {
            let r = install(&e, InstallSource::File(&src), &models, &mut |_, _| {});
            assert!(matches!(r, Err(ModelError::Io(_))), "{src:?}: {r:?}");
            assert!(names_in(&models).is_empty(), "{:?}", names_in(&models));
        }
    }

    #[test]
    fn failed_reinstall_keeps_old_install() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[("root/m.onnx", b"onnx", tar::EntryType::Regular)]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        let mut bad = e.clone();
        first_download(&mut bad).sha256 = "0".repeat(64);
        assert!(matches!(
            install(&bad, InstallSource::File(&src), &models, &mut |_, _| {}),
            Err(ModelError::Checksum { .. })
        ));
        assert!(e.is_installed(&models));
        assert_eq!(
            std::fs::read(e.dir(&models).join("m.onnx")).unwrap(),
            b"onnx"
        );
        assert_eq!(names_in(&models), ["t"]);
    }

    #[test]
    fn reinstall_replaces_files() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[("root/m.onnx", b"onnx", tar::EntryType::Regular)]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        let dir = install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        std::fs::write(dir.join("extra.txt"), b"old").unwrap();
        install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        assert!(!dir.join("extra.txt").exists());
        assert!(e.is_installed(&models));
        assert_eq!(names_in(&models), ["t"]);
    }

    #[test]
    fn leftover_old_install_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[("root/m.onnx", b"onnx", tar::EntryType::Regular)]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        std::fs::create_dir_all(models.join(".t.old/sub")).unwrap();
        std::fs::write(models.join(".t.old/sub/m.onnx"), b"stale").unwrap();
        install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        assert_eq!(names_in(&models), ["t"]);
    }

    #[test]
    fn cleanup_after_extraction_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[
            ("root/m.onnx", b"onnx", tar::EntryType::Regular),
            ("root/sub/x.txt", b"x", tar::EntryType::Regular),
            ("root/../evil", b"x", tar::EntryType::Regular),
        ]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        assert!(matches!(
            install(&e, InstallSource::File(&src), &models, &mut |_, _| {}),
            Err(ModelError::UnsafeArchive(_))
        ));
        assert!(names_in(&models).is_empty(), "{:?}", names_in(&models));
        assert!(!tmp.path().join("evil").exists());
    }

    #[test]
    fn archive_with_directory_entries_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = bz_tar(&[
            ("root/", b"", tar::EntryType::Directory),
            ("root/sub/", b"", tar::EntryType::Directory),
            ("root/sub/empty/", b"", tar::EntryType::Directory),
            ("root/m.onnx", b"onnx", tar::EntryType::Regular),
            ("root/sub/x.txt", b"x", tar::EntryType::Regular),
        ]);
        let src = write_tmp(tmp.path(), &bytes);
        let e = entry_for(&bytes, "tar.bz2");
        let models = tmp.path().join("models");
        let dir = install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("m.onnx")).unwrap(), b"onnx");
        assert_eq!(std::fs::read(dir.join("sub/x.txt")).unwrap(), b"x");
        assert!(dir.join("sub/empty").is_dir());
        assert!(e.is_installed(&models));
    }

    #[test]
    fn installs_single_file_and_removes() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = b"vad-bytes";
        let src = tmp.path().join("silero_vad.onnx");
        std::fs::write(&src, bytes).unwrap();
        let e = entry_for(bytes, "file");
        let models = tmp.path().join("models");
        install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        assert!(e.is_installed(&models));
        remove(&e, &models).unwrap();
        assert!(!e.dir(&models).exists());
    }

    #[test]
    fn repository_catalog_pins_hugging_face_downloads_to_a_commit() {
        let c = Catalog::load(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/models.toml"
        )))
        .unwrap();
        let Package::Files { first, rest } = &c.get("cohere-transcribe-2").unwrap().package else {
            panic!("not a multi-file model");
        };
        assert!(!rest.is_empty());
        for f in std::iter::once(first).chain(rest) {
            let (_, pinned) = f.download.url.split_once("/resolve/").unwrap();
            let (commit, path) = pinned.split_once('/').unwrap();
            assert!(
                commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "{}",
                f.download.url
            );
            assert_eq!(path, f.path);
        }
    }

    #[test]
    fn catalog_rejects_incomplete_and_mixed_downloads() {
        let url = "https://example.invalid";
        let good = several_toml(&SEVERAL, url);
        assert_eq!(parse_one(&good).download_size(), 19);

        let with = |old: &str, new: &str| {
            assert!(good.contains(old), "{old}");
            good.replacen(old, new, 1)
        };
        let archive = model_toml(&[]);
        let (_, tables) = good.split_once("[[model.download]]").unwrap();
        let sha = format!("{:?}", sha256(SEVERAL[1].1));
        for (what, toml, field) in [
            ("no downloads", several_toml(&[], url), "`download`"),
            (
                "files and url",
                with("format =", "url = \"https://example.invalid/x\"\nformat ="),
                "`url`",
            ),
            (
                "files and archive_root",
                with("format =", "archive_root = \"root\"\nformat ="),
                "`archive_root`",
            ),
            (
                "files and a complete archive",
                archive.replace("\"tar.bz2\"", "\"files\""),
                "`download`",
            ),
            (
                "archive and downloads",
                format!("{archive}[[model.download]]{tables}"),
                "`download`",
            ),
            (
                "archive without a url",
                archive.replace("url = \"https://example.invalid/t\"\n", ""),
                "`url`",
            ),
            (
                "archive format with downloads only",
                with("\"files\"", "\"tar.bz2\""),
                "`url`",
            ),
            (
                "file without a model role",
                model_toml(&[
                    ("format", "\"file\""),
                    ("files", "{ tokens = \"tokens.txt\" }"),
                ]),
                "`files.model`",
            ),
            (
                "role that no download provides",
                with("encoder = \"encoder.onnx\"", "encoder = \"other.onnx\""),
                "`files.encoder`",
            ),
            (
                "path outside the model",
                with("path = \"doc/LICENSE\"", "path = \"../LICENSE\""),
                "`path`",
            ),
            (
                "absolute path",
                with("path = \"doc/LICENSE\"", "path = \"/LICENSE\""),
                "`path`",
            ),
            (
                "duplicate path",
                with("path = \"doc/LICENSE\"", "path = \"encoder.onnx\""),
                "`path`",
            ),
            ("bad checksum", with(&sha, "\"abc\""), "`sha256`"),
        ] {
            match Catalog::parse(&toml) {
                Err(ModelError::Parse(msg)) => {
                    assert!(
                        msg.contains(field) && msg.contains("model 1"),
                        "{what}: {msg}"
                    )
                }
                other => panic!("{what}: {other:?}"),
            }
        }
    }

    #[test]
    fn installs_several_files_from_a_directory_and_keeps_the_originals() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write_files(&src, &SEVERAL);
        std::fs::write(src.join("README.md"), b"not in the catalog").unwrap();
        let e = several("http://127.0.0.1:1");
        let models = tmp.path().join("models");
        let dir = install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        for (path, bytes) in SEVERAL {
            assert_eq!(std::fs::read(dir.join(path)).unwrap(), bytes, "{path}");
            assert_eq!(std::fs::read(src.join(path)).unwrap(), bytes, "{path}");
        }
        assert_eq!(names_in(&dir), ["doc", "encoder.onnx", "encoder.onnx.data"]);
        assert_eq!(names_in(&models), ["s"]);
        assert!(e.is_installed(&models));
    }

    #[test]
    fn a_missing_download_means_not_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write_files(&src, &SEVERAL);
        let e = several("http://127.0.0.1:1");
        let models = tmp.path().join("models");
        for (path, _) in SEVERAL {
            let dir = install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
            std::fs::remove_file(dir.join(path)).unwrap();
            assert!(!e.is_installed(&models), "{path}");
        }
    }

    #[test]
    fn installs_several_files_from_urls_and_reports_the_total() {
        let tmp = tempfile::tempdir().unwrap();
        let big = vec![7u8; PROGRESS_STEP as usize + 1];
        let files = [
            ("encoder.onnx", &b"graph"[..]),
            ("encoder.onnx.data", &big),
            ("doc/LICENSE", b"license"),
        ];
        let e = parse_one(&several_toml(&files, &serve(&files)));
        let models = tmp.path().join("models");
        let mut seen = Vec::new();
        let dir = install(&e, InstallSource::Url, &models, &mut |d, t| {
            seen.push((d, t))
        })
        .unwrap();
        for (path, bytes) in files {
            assert_eq!(std::fs::read(dir.join(path)).unwrap(), bytes, "{path}");
        }
        assert!(e.is_installed(&models));
        assert_eq!(names_in(&models), ["s"]);

        let total = big.len() as u64 + 12;
        assert_eq!(e.download_size(), total);
        assert!(seen.iter().all(|(_, t)| *t == total), "{seen:?}");
        assert!(seen.is_sorted(), "{seen:?}");
        assert_eq!(seen.iter().filter(|(d, _)| *d == total).count(), 1);
        assert_eq!(seen.last(), Some(&(total, total)));
    }

    #[test]
    fn one_bad_file_of_several_keeps_the_old_install() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write_files(&src, &SEVERAL);
        let models = tmp.path().join("models");
        let e = several(&serve(&[
            SEVERAL[0],
            ("encoder.onnx.data", b"WEIGHTS"),
            SEVERAL[2],
        ]));

        let fails = |source: InstallSource| {
            let err = install(&e, source, &models, &mut |_, _| {}).unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("encoder.onnx.data"), "{msg}");
            err
        };
        assert!(matches!(
            fails(InstallSource::Url),
            ModelError::Checksum { .. }
        ));
        assert!(names_in(&models).is_empty(), "{:?}", names_in(&models));

        let dir = install(&e, InstallSource::File(&src), &models, &mut |_, _| {}).unwrap();
        let bad = tmp.path().join("bad");
        write_files(&bad, &SEVERAL);
        let data = bad.join("encoder.onnx.data");
        std::fs::write(&data, b"WEIGHTS").unwrap();
        assert!(matches!(
            fails(InstallSource::File(&bad)),
            ModelError::Checksum { .. }
        ));
        std::fs::write(&data, b"weights and more").unwrap();
        assert!(matches!(
            fails(InstallSource::File(&bad)),
            ModelError::Io(_)
        ));
        std::fs::remove_file(&data).unwrap();
        assert!(matches!(
            fails(InstallSource::File(&bad)),
            ModelError::Io(_)
        ));

        assert_eq!(names_in(&models), ["s"]);
        assert_eq!(
            std::fs::read(dir.join("encoder.onnx.data")).unwrap(),
            b"weights"
        );
        assert!(e.is_installed(&models));
    }

    #[test]
    fn a_failed_download_names_the_url() {
        let tmp = tempfile::tempdir().unwrap();
        let base = serve(&SEVERAL[..1]);
        let models = tmp.path().join("models");
        match install(&several(&base), InstallSource::Url, &models, &mut |_, _| {}) {
            Err(ModelError::Download(msg)) => {
                assert!(msg.contains(&format!("{base}/encoder.onnx.data")), "{msg}")
            }
            other => panic!("{other:?}"),
        }
        assert!(names_in(&models).is_empty(), "{:?}", names_in(&models));
    }

    #[test]
    fn local_source_must_match_the_number_of_files() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("encoder.onnx");
        std::fs::write(&file, b"graph").unwrap();
        let models = tmp.path().join("models");
        let kind = |e: &ModelEntry, src: &Path| match install(
            e,
            InstallSource::File(src),
            &models,
            &mut |_, _| {},
        ) {
            Err(ModelError::Io(err)) => {
                assert!(err.to_string().contains(src.to_str().unwrap()), "{err}");
                err.kind()
            }
            other => panic!("{other:?}"),
        };
        let several = several("http://127.0.0.1:1");
        assert_eq!(kind(&several, &file), std::io::ErrorKind::NotADirectory);
        for format in ["file", "tar.bz2"] {
            assert_eq!(
                kind(&entry_for(b"graph", format), tmp.path()),
                std::io::ErrorKind::IsADirectory,
                "{format}"
            );
        }
        assert!(names_in(&models).is_empty(), "{:?}", names_in(&models));
    }
}
