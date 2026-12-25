use crate::terms::{TermList, Terms, load_terms};
use regex::Regex;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static ARTEFACT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:language\s+[A-Za-z]+\s*)?</?asr_text>|<\|[^|>]*\|>").unwrap());

static POLITE_QUESTION_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:です|ます|ません|ました|でした|でしょう|ましょう)か$").unwrap()
});

static POLITE_STATEMENT_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:です|ます|ました|でした|ません|ください)$").unwrap());

const SENTENCE_END_MARKS: [char; 9] = ['。', '．', '.', '？', '?', '！', '!', '、', ','];

const FILLERS: [&str; 8] = [
    "えーっと",
    "えーと",
    "えっと",
    "あのー",
    "そのー",
    "うーん",
    "えー",
    "んー",
];

#[derive(Default)]
pub struct PostProcessor {
    dict: Vec<(String, String)>,
    terms: Terms,
}

impl PostProcessor {
    pub fn new(mut dict: Vec<(String, String)>) -> Self {
        dict.retain(|(k, _)| !k.is_empty());
        dict.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
        Self {
            dict,
            terms: Terms::default(),
        }
    }

    pub fn with_terms(self, terms: Terms) -> Self {
        Self { terms, ..self }
    }

    pub fn empty() -> Self {
        Self::default()
    }

    /// Logs what it skips. Only an unreadable dictionary is an error; term lists that cannot be
    /// read are left out.
    pub fn load(files: &RuleFiles) -> std::io::Result<Self> {
        let (dict, warnings) = read_dictionary(&files.dictionary)?;
        log_warnings(&warnings);
        let list = |path: &Path, load: Loader<TermList>| {
            let (list, warnings) = load(path).unwrap_or_else(|e| {
                (
                    TermList::default(),
                    vec![format!("{}: {e}; not using its terms", path.display())],
                )
            });
            log_warnings(&warnings);
            list
        };
        let user = list(&files.terms, read_terms);
        let builtin = list(&files.builtin_terms, files.builtin_loader());
        Ok(Self::new(dict).with_terms(Terms::new(&user, &builtin)))
    }

    pub fn apply(&self, text: &str) -> String {
        let t = ARTEFACT.replace_all(text, "");
        let (t, replaced) = self.replace_dictionary(&t);
        let t = self.terms.apply(&t, &replaced);
        let t = remove_fillers(&t);
        let t = full_width_marks(&t);
        close_polite_endings(&remove_japanese_spaces(&t))
    }

    /// The new text and the byte ranges in it that the dictionary wrote.
    fn replace_dictionary(&self, text: &str) -> (String, Vec<Range<usize>>) {
        let mut replaced = Vec::new();
        if self.dict.is_empty() {
            return (text.to_string(), replaced);
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'outer: while !rest.is_empty() {
            for (k, v) in &self.dict {
                if rest.starts_with(k.as_str()) {
                    replaced.push(out.len()..out.len() + v.len());
                    out.push_str(v);
                    rest = &rest[k.len()..];
                    continue 'outer;
                }
            }
            let c = rest.chars().next().unwrap();
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        (out, replaced)
    }
}

fn remove_fillers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        for f in FILLERS {
            if let Some(after) = rest.strip_prefix(f) {
                rest = after
                    .strip_prefix('、')
                    .or_else(|| after.strip_prefix(','))
                    .or_else(|| after.strip_prefix(' '))
                    .unwrap_or(after);
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

pub(crate) fn is_japanese(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x303F | 0x3040..=0x309F | 0x30A0..=0x30FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

pub(crate) fn is_space(c: char) -> bool {
    c == ' ' || c == '\u{3000}'
}

// A space is dropped only when the nearest non-space characters on both sides are Japanese,
// so "git worktree を" keeps both of its spaces.
fn remove_japanese_spaces(text: &str) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if is_space(c) {
            let prev = chars[..i].iter().rev().find(|c| !is_space(**c));
            let next = chars[i + 1..].iter().find(|c| !is_space(**c));
            if let (Some(p), Some(n)) = (prev, next)
                && is_japanese(*p)
                && is_japanese(*n)
            {
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn full_width_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let after_japanese = || {
            out.chars()
                .rev()
                .find(|c| !is_space(*c))
                .is_some_and(is_japanese)
        };
        let mapped = match c {
            '?' if after_japanese() => '？',
            '!' if after_japanese() => '！',
            _ => c,
        };
        out.push(mapped);
    }
    out
}

/// `すみません、` opens a sentence, so its `、` is a real comma.
fn is_apology_opener(text: &str) -> bool {
    text.ends_with("すみません") || text.ends_with("すいません")
}

fn close_polite_endings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let mark = match c {
            '。' | '、' if POLITE_QUESTION_END.is_match(&out) => '？',
            '、' if POLITE_STATEMENT_END.is_match(&out) && !is_apology_opener(&out) => '。',
            _ => c,
        };
        out.push(mark);
    }
    out
}

/// Closes a chunk of the final text with `？` after a polite question ending and `。` otherwise,
/// unless it already ends in punctuation.
pub fn end_sentence(text: &str) -> String {
    let Some(last) = text.chars().last() else {
        return String::new();
    };
    if SENTENCE_END_MARKS.contains(&last) {
        return text.to_string();
    }
    let mark = if POLITE_QUESTION_END.is_match(text) {
        '？'
    } else {
        '。'
    };
    format!("{text}{mark}")
}

pub fn join_segments(parts: &[String]) -> String {
    let mut out = String::new();
    for p in parts.iter().filter(|p| !p.is_empty()) {
        if let (Some(l), Some(r)) = (out.chars().last(), p.chars().next())
            && l.is_ascii_alphanumeric()
            && r.is_ascii_alphanumeric()
        {
            out.push(' ');
        }
        out.push_str(p);
    }
    out
}

pub struct DictionaryLoad {
    pub pairs: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

/// The lines of a rule file that hold an entry, numbered from 1, without BOM and line ending.
pub(crate) fn entry_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim_end_matches('\r')))
        .filter(|(_, line)| !line.trim().is_empty() && !line.starts_with('#'))
}

pub fn load_dictionary(path: &Path) -> std::io::Result<DictionaryLoad> {
    let mut pairs = Vec::new();
    let mut warnings = Vec::new();
    for (number, line) in entry_lines(&read_or_empty(path)?) {
        match line.split_once('\t') {
            Some((k, v)) if !k.is_empty() => pairs.push((k.to_string(), v.to_string())),
            _ => warnings.push(format!(
                "{}: line {number}: expected \"wrong<TAB>right\"",
                path.display()
            )),
        }
    }
    Ok(DictionaryLoad { pairs, warnings })
}

#[derive(Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    Replaced,
}

#[derive(Debug, thiserror::Error)]
pub enum DictionaryError {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub(crate) fn check_form(label: &str, form: &str) -> Result<(), DictionaryError> {
    if form.is_empty() {
        return Err(DictionaryError::Invalid(format!("{label} is empty")));
    }
    if form.contains(['\t', '\n', '\r']) {
        return Err(DictionaryError::Invalid(format!(
            "{label} contains a tab or a line break"
        )));
    }
    Ok(())
}

pub(crate) fn read_or_empty(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// The key of an entry line, `None` for comments, blank lines and malformed lines.
fn entry_key(line: &str, first: bool) -> Option<&str> {
    let line = if first {
        line.strip_prefix('\u{feff}').unwrap_or(line)
    } else {
        line
    };
    let line = line.trim_end_matches(['\r', '\n']);
    if line.trim().is_empty() || line.starts_with('#') {
        return None;
    }
    line.split_once('\t')
        .map(|(k, _)| k)
        .filter(|k| !k.is_empty())
}

fn line_ending(line: &str) -> &str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

pub fn add_entry(path: &Path, wrong: &str, right: &str) -> Result<AddOutcome, DictionaryError> {
    check_form("the wrong form", wrong)?;
    check_form("the right form", right)?;
    if wrong.starts_with('#') {
        return Err(DictionaryError::Invalid(
            "the wrong form starts with #, which marks a comment".into(),
        ));
    }
    set_entry(path, wrong, right)
}

/// Sets the rest of the line that starts with `key`, replacing the first such line in place and
/// appending otherwise. Comments, blank lines, order, the BOM and the line endings stay as they are.
pub(crate) fn set_entry(path: &Path, key: &str, rest: &str) -> Result<AddOutcome, DictionaryError> {
    let text = read_or_empty(path)?;
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + key.len() + rest.len() + 2);
    let mut replaced = false;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if entry_key(line, i == 0) == Some(key) {
            if replaced {
                continue;
            }
            replaced = true;
            if i == 0 && line.starts_with('\u{feff}') {
                out.push('\u{feff}');
            }
            out.push_str(&format!("{key}\t{rest}"));
            out.push_str(if line_ending(line).is_empty() {
                eol
            } else {
                line_ending(line)
            });
        } else {
            out.push_str(line);
        }
    }
    if !replaced {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&format!("{key}\t{rest}{eol}"));
    }
    crate::config::write_atomic(path, &out)?;
    Ok(if replaced {
        AddOutcome::Replaced
    } else {
        AddOutcome::Added
    })
}

/// Removes every entry for `wrong`; returns whether there was one. The file is untouched on a miss.
pub fn remove_entry(path: &Path, wrong: &str) -> Result<bool, DictionaryError> {
    let text = read_or_empty(path)?;
    let mut removed = false;
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if entry_key(line, i == 0) == Some(wrong) {
            removed = true;
            if i == 0 && line.starts_with('\u{feff}') {
                out.push('\u{feff}');
            }
        } else {
            out.push_str(line);
        }
    }
    if removed {
        crate::config::write_atomic(path, &out)?;
    }
    Ok(removed)
}

type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The reload runs under the daemon's lock at Start, so a file beyond this size is not read there.
const MAX_RELOAD_BYTES: u64 = 1 << 20;

/// The content of a rule file and the warnings about its lines.
type Loaded<T> = std::io::Result<(T, Vec<String>)>;
type Loader<T> = fn(&Path) -> Loaded<T>;

fn read_dictionary(path: &Path) -> Loaded<Vec<(String, String)>> {
    load_dictionary(path).map(|d| (d.pairs, d.warnings))
}

fn read_terms(path: &Path) -> Loaded<TermList> {
    load_terms(path).map(|t| (t.list, t.warnings))
}

fn read_builtin_terms(path: &Path) -> Loaded<TermList> {
    std::fs::metadata(path)?;
    read_terms(path)
}

/// The groups of the built-in list are kept, since the user's terms may refer to them.
fn read_builtin_groups(path: &Path) -> Loaded<TermList> {
    read_terms(path).map(|(list, warnings)| (list.without_terms(), warnings))
}

fn log_warnings(warnings: &[String]) {
    for w in warnings {
        tracing::warn!("{w}");
    }
}

/// The files that a [`PostProcessor`] is made from.
#[derive(Debug, Clone)]
pub struct RuleFiles {
    pub dictionary: PathBuf,
    pub terms: PathBuf,
    pub builtin_terms: PathBuf,
    pub use_builtin_terms: bool,
}

impl RuleFiles {
    fn builtin_loader(&self) -> Loader<TermList> {
        if self.use_builtin_terms {
            read_builtin_terms
        } else {
            read_builtin_groups
        }
    }
}

/// One rule file with its last good content.
struct Watched<T> {
    path: PathBuf,
    load: Loader<T>,
    value: T,
    seen: Stamp,
    /// The stamp of an oversized file already warned about.
    rejected: Stamp,
}

impl<T: Default> Watched<T> {
    fn new(path: PathBuf, load: Loader<T>) -> Self {
        // Stamped before the load, so a change during it is not missed.
        let seen = stamp(&path);
        let value = load(&path).map(|(value, _)| value).unwrap_or_default();
        Self {
            path,
            load,
            value,
            seen,
            rejected: None,
        }
    }

    /// Warns once per file stamp; returns whether it warned.
    fn warn_oversized(&mut self, now: Stamp) -> bool {
        if self.rejected == now {
            return false;
        }
        self.rejected = now;
        tracing::warn!(
            "{} is larger than 1 MiB; keeping its previous entries",
            self.path.display()
        );
        true
    }

    /// Reads the file if it differs from the last one seen; returns whether there is a new value.
    /// A file that cannot be read keeps the old value and is tried again next time.
    fn refresh(&mut self) -> bool {
        let now = stamp(&self.path);
        if now == self.seen {
            return false;
        }
        if let Some((_, len)) = now
            && len > MAX_RELOAD_BYTES
        {
            self.warn_oversized(now);
            return false;
        }
        match (self.load)(&self.path) {
            Ok((value, warnings)) => {
                log_warnings(&warnings);
                self.value = value;
                self.seen = now;
                tracing::info!("{} reloaded", self.path.display());
                true
            }
            Err(e) => {
                tracing::warn!("{}: {e}; keeping its previous entries", self.path.display());
                false
            }
        }
    }
}

/// Notices changes to the dictionary and the term lists by modification time and length.
pub struct DictionaryWatch {
    dictionary: Watched<Vec<(String, String)>>,
    terms: Watched<TermList>,
    builtin_terms: Watched<TermList>,
}

impl DictionaryWatch {
    /// Call before the first load, so a change during that load is not missed.
    pub fn new(files: RuleFiles) -> Self {
        let builtin = files.builtin_loader();
        Self {
            dictionary: Watched::new(files.dictionary, read_dictionary),
            terms: Watched::new(files.terms, read_terms),
            builtin_terms: Watched::new(files.builtin_terms, builtin),
        }
    }

    /// A new post-processor when one of the files changed; a missing file counts as empty.
    pub fn reload(&mut self) -> Option<PostProcessor> {
        let changed = [
            self.dictionary.refresh(),
            self.terms.refresh(),
            self.builtin_terms.refresh(),
        ];
        changed.contains(&true).then(|| {
            PostProcessor::new(self.dictionary.value.clone())
                .with_terms(Terms::new(&self.terms.value, &self.builtin_terms.value))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pp(pairs: &[(&str, &str)]) -> PostProcessor {
        PostProcessor::new(
            pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        )
    }

    #[test]
    fn strips_qwen_and_sensevoice_artefacts() {
        let p = PostProcessor::empty();
        assert_eq!(
            p.apply("language Japanese<asr_text>こんにちは"),
            "こんにちは"
        );
        assert_eq!(
            p.apply("前の文。language Japanese<asr_text>次の文"),
            "前の文。次の文"
        );
        assert_eq!(p.apply("<|ja|><|NEUTRAL|>テスト"), "テスト");
    }

    #[test]
    fn dictionary_longest_match_single_pass() {
        let p = pp(&[
            ("ラスト", "Rust"),
            ("ラストアップ", "rustup"),
            ("Rust", "X"),
        ]);
        assert_eq!(p.apply("ラストアップとラスト"), "rustupとRust");
    }

    #[test]
    fn removes_unambiguous_fillers_only() {
        let p = PostProcessor::empty();
        assert_eq!(p.apply("えーと、明日はえー晴れ"), "明日は晴れ");
        assert_eq!(p.apply("うーん、そうですね"), "そうですね");
        assert_eq!(p.apply("あの人はまあまあです"), "あの人はまあまあです");
    }

    #[test]
    fn removes_spaces_between_japanese_only() {
        let p = PostProcessor::empty();
        assert_eq!(
            p.apply(" 今日 は 雨 が 降り ます。 "),
            "今日は雨が降ります。"
        );
        assert_eq!(p.apply("git worktree を 使う"), "git worktree を使う");
        assert_eq!(p.apply("これは　全角"), "これは全角");
    }

    #[test]
    fn order_dictionary_before_fillers() {
        let p = pp(&[("えーと", "ETO")]);
        assert_eq!(p.apply("えーと"), "ETO");
    }

    #[test]
    fn full_width_question_and_exclamation_after_japanese() {
        let p = PostProcessor::empty();
        assert_eq!(p.apply("本当?"), "本当？");
        assert_eq!(p.apply("すごい!"), "すごい！");
        assert_eq!(p.apply("本当 ?"), "本当？");
        assert_eq!(p.apply("ますか ?"), "ますか？");
        assert_eq!(p.apply("ますか 。"), "ますか？");
        assert_eq!(p.apply("Is it OK ?"), "Is it OK ?");
        assert_eq!(p.apply("Is it OK?"), "Is it OK?");
        assert_eq!(p.apply("Wow!"), "Wow!");
    }

    #[test]
    fn polite_question_ending_takes_a_question_mark_instead_of_a_period() {
        let p = PostProcessor::empty();
        assert_eq!(p.apply("これでいいですか。"), "これでいいですか？");
        assert_eq!(
            p.apply("行きましょうか。次です。"),
            "行きましょうか？次です。"
        );
        assert_eq!(p.apply("ますか?"), "ますか？");
        assert_eq!(p.apply("そうですかね。"), "そうですかね。");
        assert_eq!(p.apply("そうか。"), "そうか。");
    }

    #[test]
    fn comma_after_a_polite_ending_becomes_a_sentence_end() {
        let p = PostProcessor::empty();
        assert_eq!(p.apply("行きます、明日も"), "行きます。明日も");
        assert_eq!(p.apply("お願いします、"), "お願いします。");
        assert_eq!(p.apply("してください、"), "してください。");
        for (from, to) in [
            ("です、", "です。"),
            ("ました、", "ました。"),
            ("でした、", "でした。"),
            ("ません、", "ません。"),
        ] {
            assert_eq!(p.apply(from), to);
        }
        assert_eq!(p.apply("わかりません、次"), "わかりません。次");
        assert_eq!(p.apply("すみません、ちょっと"), "すみません、ちょっと");
        assert_eq!(p.apply("すいません、"), "すいません、");
        assert_eq!(p.apply("ますか、"), "ますか？");
        assert_eq!(p.apply("でしょうか、次"), "でしょうか？次");
        assert_eq!(p.apply("ませんか、"), "ませんか？");
        assert_eq!(p.apply("します 、次"), "します。次");
        for kept in [
            "ますが、",
            "ですね、",
            "そうか、",
            "ましょう、",
            "だ、",
            "です,",
        ] {
            assert_eq!(p.apply(kept), kept);
        }
        assert_eq!(end_sentence(&p.apply("してください、")), "してください。");
    }

    #[test]
    fn end_sentence_adds_the_mark_a_chunk_lacks() {
        assert_eq!(end_sentence(""), "");
        assert_eq!(end_sentence("そうか"), "そうか。");
        assert_eq!(end_sentence("git worktree"), "git worktree。");
        assert_eq!(end_sentence("version 2"), "version 2。");
        assert_eq!(end_sentence("ですかね"), "ですかね。");
        for q in [
            "です",
            "ます",
            "ません",
            "ました",
            "でした",
            "でしょう",
            "ましょう",
        ] {
            assert_eq!(end_sentence(&format!("{q}か")), format!("{q}か？"));
        }
    }

    #[test]
    fn end_sentence_keeps_a_text_that_ends_in_punctuation() {
        for t in [
            "終わり。",
            "終わり．",
            "end.",
            "本当？",
            "really?",
            "すごい！",
            "wow!",
            "ええと、",
            "so,",
        ] {
            assert_eq!(end_sentence(t), t);
        }
    }

    #[test]
    fn join_inserts_space_only_between_latin() {
        let parts = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(join_segments(&parts(&["Rust", "cargo"])), "Rust cargo");
        assert_eq!(join_segments(&parts(&["日本語", "テスト"])), "日本語テスト");
        assert_eq!(join_segments(&parts(&["Rust", "で書く"])), "Rustで書く");
        assert_eq!(join_segments(&parts(&["", "あ", ""])), "あ");
    }

    #[test]
    fn dictionary_tolerates_bom_crlf_comments_and_bad_lines() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("d.tsv");
        std::fs::write(
            &p,
            "\u{feff}# comment\r\nラスト\tRust\r\n\r\nno tab here\r\n\tempty key\r\nギット\tgit\n",
        )
        .unwrap();
        let d = load_dictionary(&p).unwrap();
        assert_eq!(
            d.pairs,
            vec![
                ("ラスト".into(), "Rust".into()),
                ("ギット".into(), "git".into())
            ]
        );
        assert_eq!(d.warnings.len(), 2);
        assert!(d.warnings[0].contains("line 4"), "{:?}", d.warnings);
        assert!(
            load_dictionary(&dir.path().join("missing.tsv"))
                .unwrap()
                .pairs
                .is_empty()
        );
    }

    fn watch(dictionary: &Path) -> DictionaryWatch {
        DictionaryWatch::new(RuleFiles {
            dictionary: dictionary.into(),
            terms: dictionary.with_file_name("terms.tsv"),
            builtin_terms: dictionary.with_file_name("builtin.tsv"),
            use_builtin_terms: true,
        })
    }

    fn dict_file(content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("dictionary.tsv");
        std::fs::write(&p, content).unwrap();
        (dir, p)
    }

    #[test]
    fn add_entry_appends_and_replaces_in_place() {
        let (_d, p) = dict_file("# my words\nあ\tい\n\nう\tえ\n");
        assert_eq!(add_entry(&p, "お", "か").unwrap(), AddOutcome::Added);
        assert_eq!(add_entry(&p, "あ", "き").unwrap(), AddOutcome::Replaced);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "# my words\nあ\tき\n\nう\tえ\nお\tか\n"
        );
    }

    #[test]
    fn add_entry_creates_the_file_and_terminates_the_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/dictionary.tsv");
        add_entry(&p, "a", "b").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\tb\n");
        std::fs::write(&p, "a\tb").unwrap();
        add_entry(&p, "c", "d").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\tb\nc\td\n");
    }

    #[test]
    fn add_entry_keeps_bom_and_crlf() {
        let (_d, p) = dict_file("\u{feff}a\tb\r\n# c\r\n");
        add_entry(&p, "a", "x").unwrap();
        add_entry(&p, "n", "m").unwrap();
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "\u{feff}a\tx\r\n# c\r\nn\tm\r\n"
        );
    }

    #[test]
    fn add_entry_refuses_forms_that_cannot_round_trip() {
        let (_d, p) = dict_file("");
        for (w, r) in [
            ("", "b"),
            ("a", ""),
            ("a\tb", "c"),
            ("a", "b\nc"),
            ("a\r", "b"),
            ("#a", "b"),
        ] {
            assert!(add_entry(&p, w, r).is_err(), "{w:?} {r:?}");
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "");
    }

    #[test]
    fn remove_entry_drops_every_match_and_reports_a_miss() {
        let (_d, p) = dict_file("# c\na\tb\nx\ty\na\tz\n");
        assert!(remove_entry(&p, "a").unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "# c\nx\ty\n");
        assert!(!remove_entry(&p, "a").unwrap());
        let missing = p.with_file_name("none.tsv");
        assert!(!remove_entry(&missing, "a").unwrap());
        assert!(!missing.exists());
    }

    #[test]
    fn add_entry_drops_later_duplicates_of_the_same_wrong_form() {
        let (_d, p) = dict_file("a\tb\n# c\nx\ty\na\tz\na\tw\n");
        assert_eq!(add_entry(&p, "a", "q").unwrap(), AddOutcome::Replaced);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\tq\n# c\nx\ty\n");
    }

    #[test]
    fn add_entry_keeps_a_symlinked_dictionary() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.tsv");
        let link = dir.path().join("dictionary.tsv");
        std::fs::write(&real, "a\tb\n").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        add_entry(&link, "c", "d").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "a\tb\nc\td\n");
    }

    #[test]
    fn watch_reloads_only_when_the_file_changed() {
        let (_d, p) = dict_file("a\tb\n");
        let mut w = watch(&p);
        assert!(w.reload().is_none());
        std::fs::write(&p, "a\tbb\n").unwrap();
        let pp = w.reload().expect("changed length");
        assert_eq!(pp.apply("a"), "bb");
        assert!(w.reload().is_none());
        std::fs::remove_file(&p).unwrap();
        assert_eq!(w.reload().expect("removed").apply("a"), "a");
        assert!(w.reload().is_none());
        std::fs::write(&p, "a\tc\n").unwrap();
        assert_eq!(w.reload().expect("created").apply("a"), "c");
    }

    #[test]
    fn watch_reloads_the_term_lists_too() {
        let (_d, p) = dict_file("あ\tい\n");
        let terms = p.with_file_name("terms.tsv");
        let builtin = p.with_file_name("builtin.tsv");
        let mut w = watch(&p);
        std::fs::write(&terms, "GitHub\tギットハブ\n").unwrap();
        let pp = w.reload().expect("terms created");
        assert_eq!(pp.apply("あギットハブ"), "いGitHub");
        std::fs::write(&builtin, "GitHub\tギッハブ\nAPI\tエーピーアイ\n").unwrap();
        let pp = w.reload().expect("built-in terms created");
        assert_eq!(
            pp.apply("ギットハブとギッハブとエーピーアイ"),
            "GitHubとギッハブとAPI"
        );
        assert!(w.reload().is_none());

        std::fs::write(&terms, "#".repeat((MAX_RELOAD_BYTES as usize) + 1)).unwrap();
        assert!(w.reload().is_none());
        std::fs::write(&p, "あ\tうう\n").unwrap();
        let pp = w
            .reload()
            .expect("the dictionary changed next to an oversized term list");
        assert_eq!(pp.apply("あギットハブ"), "ううGitHub");
    }

    #[test]
    fn load_works_without_any_file_and_without_the_built_in_terms() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = RuleFiles {
            dictionary: dir.path().join("dictionary.tsv"),
            terms: dir.path().join("terms.tsv"),
            builtin_terms: dir.path().join("builtin.tsv"),
            use_builtin_terms: true,
        };
        let apply = |files: &RuleFiles, text: &str| PostProcessor::load(files).unwrap().apply(text);
        assert_eq!(apply(&files, "ギット"), "ギット");
        std::fs::write(
            &files.builtin_terms,
            "@git\tコミット\nGit\tギット\nRust\tラスト\n",
        )
        .unwrap();
        assert_eq!(apply(&files, "ギット"), "Git");
        std::fs::write(&files.terms, "Gitea\tギッティ\t@git\n").unwrap();
        files.use_builtin_terms = false;
        assert_eq!(
            apply(&files, "ギットとギッティにコミット"),
            "ギットとGiteaにコミット"
        );
        std::fs::write(&files.terms, b"\xff\xfe").unwrap();
        assert_eq!(apply(&files, "ギット"), "ギット");
        std::fs::write(&files.dictionary, b"\xff\xfe").unwrap();
        assert!(PostProcessor::load(&files).is_err());
    }

    #[test]
    fn watch_skips_a_file_over_one_mib_and_checks_again_after_the_next_change() {
        let (_d, p) = dict_file("a\tb\n");
        let mut w = watch(&p);
        let mut big = String::from("a\tbig\n");
        big.push_str(&"#".repeat((MAX_RELOAD_BYTES as usize) + 1));
        std::fs::write(&p, &big).unwrap();
        assert!(w.reload().is_none());
        assert!(w.reload().is_none());
        std::fs::write(&p, "a\tsmall\n").unwrap();
        assert_eq!(w.reload().expect("shrunk").apply("a"), "small");
    }

    #[test]
    fn watch_warns_about_a_large_file_once_per_stamp() {
        let (_d, p) = dict_file("a\tb\n");
        let mut w = watch(&p);
        let mut big = String::from("a\tbig\n");
        big.push_str(&"#".repeat((MAX_RELOAD_BYTES as usize) + 1));
        std::fs::write(&p, &big).unwrap();
        let now = stamp(&p);
        assert!(w.dictionary.warn_oversized(now));
        assert!(!w.dictionary.warn_oversized(now));
        big.push('#');
        std::fs::write(&p, &big).unwrap();
        assert!(w.dictionary.warn_oversized(stamp(&p)));
    }
}
