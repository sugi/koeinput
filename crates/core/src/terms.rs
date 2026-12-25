//! Terms matched by how they sound, for technical words that recognizers write in katakana.

use crate::postprocess::{
    AddOutcome, DictionaryError, check_form, entry_lines, is_japanese, is_space, read_or_empty,
    set_entry,
};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;

/// Group of katakana words that may stand next to a term inside one katakana run.
const COMPOUND: &str = "@compound";
/// Context that holds when a digit stands directly before the reading.
const NUMBER: &str = "@number";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub written: String,
    /// Empty for an entry that turns the built-in term off.
    pub readings: Vec<String>,
    /// Words or `@group` names, one of which must be in the text; empty for no condition.
    pub context: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TermList {
    pub terms: Vec<Term>,
    groups: Vec<(String, Vec<String>)>,
}

pub struct TermsLoad {
    pub list: TermList,
    pub warnings: Vec<String>,
}

/// A missing file gives an empty list.
pub fn load_terms(path: &Path) -> std::io::Result<TermsLoad> {
    Ok(parse_terms(&read_or_empty(path)?, path))
}

/// Splits a column at `,` or `、`.
pub fn split_list(column: &str) -> Vec<String> {
    column
        .split([',', '、'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn parse_terms(text: &str, path: &Path) -> TermsLoad {
    let mut list = TermList::default();
    let mut warnings = Vec::new();
    for (number, line) in entry_lines(text) {
        let mut columns = line.splitn(3, '\t');
        let written = columns.next().unwrap_or_default();
        match columns.next().map(split_list) {
            Some(words) if written.starts_with('@') => list.groups.push((written.into(), words)),
            Some(readings) if !written.is_empty() => list.terms.push(Term {
                written: written.into(),
                readings,
                context: columns.next().map(split_list).unwrap_or_default(),
            }),
            _ => warnings.push(format!(
                "{}: line {number}: expected \"term<TAB>readings<TAB>context\"",
                path.display()
            )),
        }
    }
    TermsLoad { list, warnings }
}

fn check_words(label: &str, words: &[String]) -> Result<(), DictionaryError> {
    for w in words {
        check_form(label, w)?;
        let is_group = label == "a context word" && w.starts_with('@');
        if w.contains([',', '、']) || (!is_group && spell(w).is_empty()) {
            return Err(DictionaryError::Invalid(format!(
                "{label} is not a word: {w}"
            )));
        }
    }
    Ok(())
}

fn check_written(written: &str) -> Result<(), DictionaryError> {
    check_form("the term", written)?;
    if written.starts_with(['#', '@']) {
        return Err(DictionaryError::Invalid(
            "the term starts with # or @, which mark a comment and a group".into(),
        ));
    }
    Ok(())
}

/// Sets the entry of a term in the user's file, replacing its earlier entries.
pub fn add_term(path: &Path, term: &Term) -> Result<AddOutcome, DictionaryError> {
    check_written(&term.written)?;
    if term.readings.is_empty() {
        return Err(DictionaryError::Invalid("the reading is empty".into()));
    }
    check_words("the reading", &term.readings)?;
    check_words("a context word", &term.context)?;
    let mut rest = term.readings.join(",");
    if !term.context.is_empty() {
        rest = format!("{rest}\t{}", term.context.join(","));
    }
    set_entry(path, &term.written, &rest)
}

/// Turns a built-in term off with an entry that has no reading.
pub fn disable_term(path: &Path, written: &str) -> Result<AddOutcome, DictionaryError> {
    check_written(written)?;
    set_entry(path, written, "")
}

impl TermList {
    /// The groups alone, which change no text by themselves.
    pub fn without_terms(self) -> Self {
        Self {
            terms: Vec::new(),
            ..self
        }
    }
}

/// The terms in effect: the user's own, then the built-in ones that the user's file does not name.
pub fn effective<'a>(user: &'a TermList, builtin: &'a TermList) -> impl Iterator<Item = &'a Term> {
    let builtin = builtin
        .terms
        .iter()
        .filter(|b| !user.terms.iter().any(|u| u.written == b.written));
    user.terms
        .iter()
        .chain(builtin)
        .filter(|t| !t.readings.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Hiragana,
    Katakana,
    Latin,
    Other,
}

/// One folded character and the bytes of the text it stands for.
#[derive(Debug, Clone, Copy)]
struct Sound {
    c: char,
    script: Script,
    start: usize,
    end: usize,
}

const LONG: char = 'ー';

const HALF_WIDTH_KATAKANA: &str = "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";

fn is_ignored(c: char) -> bool {
    is_space(c) || matches!(c, '・' | '･')
}

fn voiced(c: char, mark: char) -> Option<char> {
    let row_h = "ハヒフヘホ".contains(c);
    match mark {
        'ﾞ' if c == 'ウ' => Some('ヴ'),
        'ﾞ' if row_h || "カキクケコサシスセソタチツテト".contains(c) => {
            char::from_u32(c as u32 + 1)
        }
        'ﾟ' if row_h => char::from_u32(c as u32 + 2),
        _ => None,
    }
}

/// Folds width, script and case, and writes a lengthening イ or ウ as ー.
/// Spaces and middle dots are left out; they show as a gap between two sounds.
fn spell(text: &str) -> Vec<Sound> {
    let mut out: Vec<Sound> = Vec::with_capacity(text.len() / 3 + 1);
    let mut chars = text.char_indices().peekable();
    while let Some((start, raw)) = chars.next() {
        if is_ignored(raw) {
            continue;
        }
        let mut end = start + raw.len_utf8();
        let (mut c, mut script) = match raw {
            'ぁ'..='ゖ' => (
                char::from_u32(raw as u32 + 0x60).unwrap_or(raw),
                Script::Hiragana,
            ),
            'ァ'..='ヶ' => (raw, Script::Katakana),
            'ｦ'..='ﾝ' => (
                HALF_WIDTH_KATAKANA
                    .chars()
                    .nth(raw as usize - 'ｦ' as usize)
                    .unwrap_or(raw),
                Script::Katakana,
            ),
            '！'..='～' => (
                char::from_u32(raw as u32 - 0xFEE0).unwrap_or(raw),
                Script::Other,
            ),
            _ => (raw, Script::Other),
        };
        if c.is_ascii_alphanumeric() {
            (c, script) = (c.to_ascii_lowercase(), Script::Latin);
        }
        if let Some((at, mark)) = chars.peek().copied()
            && let Some(v) = voiced(c, mark)
        {
            c = v;
            end = at + mark.len_utf8();
            chars.next();
        }
        let before = out.last().filter(|p| p.end == start);
        if c == LONG {
            script = before.map_or(Script::Other, |p| p.script);
        } else if let Some(p) = before.filter(|p| p.script == script) {
            let next = chars.peek().map_or(' ', |(_, n)| *n);
            let lengthens = match c {
                'イ' => "エケセテネヘメレゲゼデベペェ".contains(p.c) && !"ェぇ".contains(next),
                'ウ' => {
                    "オコソトノホモヨロゴゾドボポォョ".contains(p.c)
                        && !"ァィェォぁぃぇぉ".contains(next)
                }
                _ => false,
            };
            if lengthens {
                c = LONG;
            }
        }
        out.push(Sound {
            c,
            script,
            start,
            end,
        });
    }
    out
}

/// Folds the spellings of one sound (ヴ and ブ, ティ and チ, small vowels) and joins ー to the
/// sound before it.
fn sounds(spelled: &[Sound]) -> Vec<Sound> {
    let mut out: Vec<Sound> = Vec::with_capacity(spelled.len());
    let mut i = 0;
    while let Some(&s) = spelled.get(i) {
        let next = |k: usize| {
            spelled
                .get(i + k)
                .filter(|n| n.script == s.script && spelled[i + k - 1].end == n.start)
                .map_or(' ', |n| n.c)
        };
        let before = out.last_mut().filter(|p| p.end == s.start);
        let (taken, c) = match (s.c, next(1)) {
            (LONG, _) => match before {
                Some(p) => {
                    p.end = s.end;
                    i += 1;
                    continue;
                }
                None => (1, LONG),
            },
            ('エ', 'ッ') if next(2) == 'チ' => (2, 'エ'),
            ('ヴ', 'ァ') => (2, 'バ'),
            ('ヴ', 'ィ') => (2, 'ビ'),
            ('ヴ', 'ェ') => (2, 'ベ'),
            ('ヴ', 'ォ') => (2, 'ボ'),
            ('ヴ', 'ュ') => (1, 'ビ'),
            ('ヴ', _) => (1, 'ブ'),
            ('テ', 'ィ') => (2, 'チ'),
            ('デ', 'ィ') => (2, 'デ'),
            ('ト', 'ゥ') => (2, 'ツ'),
            ('ド', 'ゥ') => (2, 'ド'),
            ('ス', 'ィ') => (2, 'シ'),
            ('ズ', 'ィ') => (2, 'ジ'),
            ('テ', 'ュ') => (1, 'チ'),
            ('デ', 'ュ') => (1, 'ジ'),
            ('ヤ', _) if before.as_ref().is_some_and(|p| p.c == 'イ') => (1, 'ア'),
            ('ァ', _) => (1, 'ア'),
            ('ィ', _) => (1, 'イ'),
            ('ゥ', _) => (1, 'ウ'),
            ('ェ', _) => (1, 'エ'),
            ('ォ', _) => (1, 'オ'),
            ('ヮ', _) => (1, 'ワ'),
            ('ヂ', _) => (1, 'ジ'),
            ('ヅ', _) => (1, 'ズ'),
            ('ヲ', _) => (1, 'オ'),
            (c, _) => (1, c),
        };
        out.push(Sound {
            c,
            end: spelled[i + taken - 1].end,
            ..s
        });
        i += taken;
    }
    out
}

fn spelling(text: &str) -> String {
    spell(text).iter().map(|s| s.c).collect()
}

/// Whether two short spellings agree in vowel length. Only a trailing ー after three or more
/// kana is optional: サーバ is サーバー, but ビル is not ビール.
fn same_length(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    a == b || (short.chars().count() >= 3 && long.strip_suffix(LONG) == Some(short))
}

/// The words of a written form: `GitHub Actions` gives Git, Hub and Actions.
fn pieces(written: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in written.split_whitespace() {
        let mut previous = ' ';
        for c in word.chars() {
            if previous == ' ' || (previous.is_ascii_lowercase() && c.is_ascii_uppercase()) {
                out.push(String::new());
            }
            if let Some(last) = out.last_mut() {
                last.push(c);
            }
            previous = c;
        }
    }
    out
}

/// The reading, and when its words pair up with those of the written form, every mix of the two:
/// ギット ワークツリー, git ワークツリー, ギット worktree.
fn mixes(reading: &str, pieces: &[String]) -> Vec<String> {
    let words: Vec<&str> = reading.split_whitespace().collect();
    if words.len() != pieces.len() || !(2..=4).contains(&words.len()) {
        return vec![reading.to_string()];
    }
    (0..1usize << words.len())
        .map(|latin| {
            let mix: Vec<&str> = (0..words.len())
                .map(|i| {
                    if latin >> i & 1 == 1 {
                        pieces[i].as_str()
                    } else {
                        words[i]
                    }
                })
                .collect();
            mix.join(" ")
        })
        .collect()
}

/// A sound sequence that means something: a reading, a context word or a part of a compound.
struct Word {
    spelling: String,
    /// Too few sounds to ignore vowel length.
    short: bool,
    /// Offsets where a space between Latin letters is part of the word.
    seams: Vec<usize>,
    rules: Vec<usize>,
    is_context: bool,
    /// The written forms of the terms that this word means in every text.
    means: Vec<usize>,
    /// Whether it belongs to the words that may stand next to a term.
    is_compound_part: bool,
}

struct Context {
    after_number: bool,
    words: Vec<usize>,
}

struct Rule {
    written: String,
    context: Option<Context>,
}

/// An occurrence of a word in the text, in sound offsets.
#[derive(Clone, Copy)]
struct Hit {
    start: usize,
    end: usize,
    word: usize,
}

#[derive(Default)]
pub struct Terms {
    rules: Vec<Rule>,
    words: Vec<Word>,
    /// A trie over sounds: the child of a node, and the words that end at a node.
    edges: HashMap<(usize, char), usize>,
    ends: Vec<Vec<usize>>,
}

impl Terms {
    pub fn new(user: &TermList, builtin: &TermList) -> Self {
        let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (name, words) in user.groups.iter().chain(&builtin.groups) {
            groups
                .entry(name)
                .or_default()
                .extend(words.iter().map(String::as_str));
        }
        let mut terms = Self::default();
        for term in effective(user, builtin) {
            terms.add(term, &groups);
        }
        if !terms.rules.is_empty() {
            for word in groups.get(COMPOUND).into_iter().flatten() {
                if let Some(id) = terms.word(word) {
                    terms.words[id].is_compound_part = true;
                }
            }
        }
        terms
    }

    fn add(&mut self, term: &Term, groups: &BTreeMap<&str, Vec<&str>>) {
        let mut context = Context {
            after_number: false,
            words: Vec::new(),
        };
        for name in &term.context {
            let words = match name.strip_prefix('@') {
                None => vec![name.as_str()],
                Some(_) if name == NUMBER => {
                    context.after_number = true;
                    continue;
                }
                Some(_) => groups.get(name.as_str()).cloned().unwrap_or_else(|| {
                    tracing::warn!("{}: unknown context group {name}", term.written);
                    Vec::new()
                }),
            };
            for w in words {
                if let Some(id) = self.word(w) {
                    self.words[id].is_context = true;
                    context.words.push(id);
                }
            }
        }
        let rule = self.rules.len();
        self.rules.push(Rule {
            written: term.written.clone(),
            context: (!term.context.is_empty()).then_some(context),
        });
        let pieces = pieces(&term.written);
        let written = self
            .word(&pieces.join(" "))
            .filter(|_| term.context.is_empty());
        let readings = term.readings.iter().flat_map(|r| mixes(r, &pieces));
        for reading in readings.chain([pieces.join(" ")]) {
            // Joined words can sound different: the イ of コエ インプット lengthens the エ in コエインプット.
            for form in [reading.replace(' ', ""), reading] {
                let Some(id) = self.word(&form) else { continue };
                let word = &mut self.words[id];
                if !word.rules.contains(&rule) {
                    word.rules.push(rule);
                    word.means.extend(written);
                }
            }
        }
    }

    fn word(&mut self, text: &str) -> Option<usize> {
        let sounds = sounds(&spell(text));
        let spelling = spelling(text);
        if sounds.is_empty() {
            return None;
        }
        if self.ends.is_empty() {
            self.ends.push(Vec::new());
        }
        let mut node = 0;
        for s in &sounds {
            node = *self.edges.entry((node, s.c)).or_insert_with(|| {
                self.ends.push(Vec::new());
                self.ends.len() - 1
            });
        }
        let seams = (1..sounds.len()).filter(|&i| sounds[i - 1].end < sounds[i].start);
        let known = self.ends[node]
            .iter()
            .copied()
            .find(|&w| self.words[w].spelling == spelling);
        if let Some(id) = known {
            self.words[id].seams.extend(seams);
            return Some(id);
        }
        self.words.push(Word {
            spelling,
            short: sounds.len() <= 3,
            seams: seams.collect(),
            rules: Vec::new(),
            is_context: false,
            means: Vec::new(),
            is_compound_part: false,
        });
        self.ends[node].push(self.words.len() - 1);
        Some(self.words.len() - 1)
    }

    /// Replaces terms in one pass, longest match first. Text in the `locked` byte ranges can serve
    /// as context but is not changed.
    pub fn apply(&self, text: &str, locked: &[Range<usize>]) -> String {
        if self.rules.is_empty() {
            return text.to_string();
        }
        let line = Line::new(self, text);
        let mut out = String::with_capacity(text.len());
        let (mut copied, mut next) = (0, 0);
        for from in line.hits.chunk_by(|a, b| a.start == b.start) {
            if from[0].start < next {
                continue;
            }
            let Some((end, written)) = line.choose(from, locked) else {
                continue;
            };
            next = end;
            let Some(written) = written else { continue };
            let span = line.span(from[0].start, end);
            push_apart(&mut out, &text[copied..span.start]);
            if text[span.clone()].starts_with(is_japanese)
                && text[..span.start]
                    .trim_end_matches(is_space)
                    .ends_with(is_japanese)
            {
                out.truncate(out.trim_end_matches(is_space).len());
            }
            push_apart(&mut out, written);
            copied = span.end;
            let rest = text[span.end..].trim_start_matches(is_space);
            if text[span].ends_with(is_japanese) && rest.starts_with(is_japanese) {
                copied = text.len() - rest.len();
            }
        }
        push_apart(&mut out, &text[copied..]);
        out
    }
}

/// Appends `s`, with a space where two Latin words would run together. A number does not count
/// as a word, so 16 and GB stay joined.
fn push_apart(out: &mut String, s: &str) {
    let word_before = out
        .chars()
        .rev()
        .take_while(char::is_ascii_alphanumeric)
        .any(|c| c.is_ascii_alphabetic());
    if word_before && s.starts_with(|c: char| c.is_ascii_alphabetic()) {
        out.push(' ');
    }
    out.push_str(s);
}

/// Words that can follow a hiragana match, whose end is otherwise unknown.
const AFTER_HIRAGANA: &str =
    "を に で の は が と も へ や か な だ って まで より する して した さん さま くん ちゃん";

/// Whether ASCII text goes on across the edge of a match, as in github.com, ~/.github, api_key and
/// --api. `neighbour` is the character next to the match on that side and `beyond` the one after it.
fn latin_goes_on(neighbour: Option<char>, beyond: Option<char>, before: bool) -> bool {
    match neighbour {
        Some(c) if c.is_ascii_alphanumeric() => true,
        Some('_' | '#' | '+') => true,
        Some('.' | '/' | '-' | '@' | '\\' | '~' | '$' | '=' | '&' | '%') if before => true,
        Some('.' | '/' | '-' | '@' | '\\' | '=' | '&' | '%' | ':') => {
            beyond.is_some_and(|c| c.is_ascii_graphic())
        }
        _ => false,
    }
}

/// A text with every word found in it.
struct Line<'a> {
    terms: &'a Terms,
    text: &'a str,
    sounds: Vec<Sound>,
    /// Sorted by start, then by end.
    hits: Vec<Hit>,
    /// Whether a word may start or end at each sound offset: everywhere outside a katakana run, and
    /// inside a run where the rest of it, to the left or to the right, is made of known words.
    starts: Vec<bool>,
    ends: Vec<bool>,
    context: Vec<Hit>,
}

impl<'a> Line<'a> {
    fn new(terms: &'a Terms, text: &'a str) -> Self {
        let sounds = sounds(&spell(text));
        let mut line = Self {
            terms,
            text,
            hits: Vec::new(),
            starts: Vec::new(),
            ends: Vec::new(),
            context: Vec::new(),
            sounds,
        };
        for start in 0..line.sounds.len() {
            let mut node = 0;
            for end in start + 1..=line.sounds.len() {
                match terms.edges.get(&(node, line.sounds[end - 1].c)) {
                    Some(n) => node = *n,
                    None => break,
                }
                for &word in &terms.ends[node] {
                    if line.sounds_like(start, end, &terms.words[word]) {
                        line.hits.push(Hit { start, end, word });
                    }
                }
            }
        }
        line.starts = (0..=line.sounds.len())
            .map(|i| !line.joined(i, Script::Katakana))
            .collect();
        line.ends = line.starts.clone();
        for h in &line.hits {
            line.starts[h.end] |= line.starts[h.start];
        }
        for h in line.hits.iter().rev() {
            line.ends[h.start] |= line.ends[h.end];
        }
        line.context = line
            .hits
            .iter()
            .copied()
            .filter(|h| {
                let word = &terms.words[h.word];
                (word.is_context || !word.means.is_empty()) && line.stands_alone(h.start, h.end)
            })
            .collect();
        line
    }

    fn span(&self, start: usize, end: usize) -> Range<usize> {
        self.sounds[start].start..self.sounds[end - 1].end
    }

    /// Whether a run of one script goes on across the offset `at`.
    fn joined(&self, at: usize, script: Script) -> bool {
        at > 0
            && at < self.sounds.len()
            && self.sounds[at - 1].end == self.sounds[at].start
            && self.sounds[at - 1].script == script
            && self.sounds[at].script == script
    }

    fn sounds_like(&self, start: usize, end: usize, word: &Word) -> bool {
        let sounds = &self.sounds[start..end];
        let spelling = spelling(&self.text[self.span(start, end)]);
        if sounds.iter().any(|s| s.script == Script::Hiragana) {
            if spelling.chars().count() < 4 || spelling != word.spelling {
                return false;
            }
        } else if word.short && !same_length(&spelling, &word.spelling) {
            return false;
        }
        // システムディスク is not システムディー and スク.
        if self.joined(end, Script::Katakana)
            && word.spelling.ends_with(LONG)
            && !spelling.ends_with(LONG)
        {
            return false;
        }
        let latin = |i: &usize| {
            sounds[*i - 1].script == Script::Latin && sounds[*i].script == Script::Latin
        };
        let gap = |i: &usize| sounds[*i - 1].end < sounds[*i].start;
        let mut pairs = (1..sounds.len()).filter(latin);
        pairs.clone().all(|i| gap(&i)) || pairs.all(|i| !gap(&i) || word.seams.contains(&i))
    }

    fn stands_alone(&self, start: usize, end: usize) -> bool {
        if !self.starts[start] || !self.ends[end] || self.joined(start, Script::Hiragana) {
            return false;
        }
        let span = self.span(start, end);
        let (before, after) = (&self.text[..span.start], &self.text[span.end..]);
        if self.joined(end, Script::Hiragana)
            && !AFTER_HIRAGANA.split(' ').any(|w| after.starts_with(w))
        {
            return false;
        }
        let matched = &self.text[span];
        let (mut left, mut right) = (before.chars().rev(), after.chars());
        let goes_on_left = matched.starts_with(|c: char| c.is_ascii())
            && latin_goes_on(left.next(), left.next(), true);
        let goes_on_right = matched.ends_with(|c: char| c.is_ascii())
            && latin_goes_on(right.next(), right.next(), false);
        !goes_on_left && !goes_on_right
    }

    /// The end of the longest match among the hits that start at one place, and the text to write
    /// there. `None` for the text means that the match stays as it is.
    fn choose(&self, from: &[Hit], locked: &[Range<usize>]) -> Option<(usize, Option<&str>)> {
        let start = from[0].start;
        for same in from.chunk_by(|a, b| a.end == b.end).rev() {
            let end = same[0].end;
            let span = self.span(start, end);
            let rules = || {
                same.iter()
                    .flat_map(|h| self.terms.words[h.word].rules.iter().copied())
            };
            if rules().any(|r| self.terms.rules[r].written == self.text[span.clone()]) {
                return Some((end, None));
            }
            if locked
                .iter()
                .any(|l| l.start < span.end && span.start < l.end)
                || !self.stands_alone(start, end)
            {
                continue;
            }
            if let Some(r) = rules().find(|&r| self.holds(r, start, end)) {
                return Some((end, Some(&self.terms.rules[r].written)));
            }
            // A longer word in its ordinary sense is not a shorter term and a rest.
            if same.iter().any(|h| {
                let word = &self.terms.words[h.word];
                word.is_compound_part || !word.rules.is_empty()
            }) {
                return Some((end, None));
            }
        }
        None
    }

    fn holds(&self, rule: usize, start: usize, end: usize) -> bool {
        let Some(context) = &self.terms.rules[rule].context else {
            return true;
        };
        let span = self.span(start, end);
        if context.after_number
            && self.text[..span.start]
                .trim_end_matches(is_space)
                .ends_with(|c: char| c.is_ascii_digit() || ('０'..='９').contains(&c))
        {
            return true;
        }
        // ラスト1周 and ラスト一周 count something, whatever the context.
        let counts = self.text[span.end..].starts_with(|c: char| {
            c.is_ascii_digit()
                || ('０'..='９').contains(&c)
                || "一二三四五六七八九十百千数".contains(c)
        });
        let hiragana = self.sounds[start..end]
            .iter()
            .any(|s| s.script == Script::Hiragana);
        let words = &self.terms.words;
        // ルート権限 supports the ルート in it, but not a ルート elsewhere.
        let holds_the_reading = |c: &Hit| {
            self.hits.iter().any(|h| {
                c.start <= h.start
                    && h.end <= c.end
                    && words[h.word].rules.contains(&rule)
                    && self.sounds[h.start].script != Script::Latin
                    && self.stands_alone(h.start, h.end)
            })
        };
        let supports = |c: &Hit| {
            let covers = c.start <= start && end <= c.end;
            let inside = start <= c.start && c.end <= end;
            let means = |m: &usize| context.words.contains(m);
            !inside
                && (words[c.word].means.iter().any(means)
                    || (means(&c.word) && (covers || !holds_the_reading(c))))
        };
        !counts && !hiragana && self.context.iter().any(supports)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postprocess::PostProcessor;

    const BUILTIN: &str = "\
@compound\tバインディング,コマンド,リポジトリ,サーバー,ローカル,パスワード
@rust\tcargo,cargo test,クレート,rustup,ラスト製
cargo test\tカーゴ テスト
Rust\tラスト\t@rust
rustup\tラストアップ
GitHub\tギット ハブ
git worktree\tギット ワークツリー
Git\tギット
git\tgit
API\tエーピーアイ
AI\tエーアイ
CI\tシーアイ
HTTP\tエイチティーティーピー
VS Code\tブイエス コード
systemd\tシステムディー,システムd
Slack\tスラック
PATH\tパス\t環境変数,パス変数
Word\tワード\t環境変数
Go\tゴー\tgolang,ゴールーチン
Go言語\tゴー言語
Linux\tリナックス
Python\tパイソン
README\tリードミー
C++\tシープラスプラス
GB\tギガバイト\t@number
";

    fn list(text: &str) -> TermList {
        let loaded = parse_terms(text, Path::new("test.tsv"));
        assert_eq!(loaded.warnings, Vec::<String>::new());
        loaded.list
    }

    fn post(user: &str) -> PostProcessor {
        PostProcessor::empty().with_terms(Terms::new(&list(user), &list(BUILTIN)))
    }

    fn check(p: &PostProcessor, cases: &[(&str, &str)]) {
        let wrong: Vec<_> = cases
            .iter()
            .map(|(from, to)| (*from, *to, p.apply(from)))
            .filter(|(_, to, got)| to != got)
            .collect();
        assert!(wrong.is_empty(), "(text, expected, got): {wrong:#?}");
    }

    fn unchanged(p: &PostProcessor, texts: &[&str]) {
        check(p, &texts.iter().map(|t| (*t, *t)).collect::<Vec<_>>());
    }

    #[test]
    fn a_reading_becomes_the_written_form() {
        check(
            &post(""),
            &[
                ("カーゴテストを実行します。", "cargo testを実行します。"),
                ("ギットハブのAPI", "GitHubのAPI"),
                ("ゴー言語で書く", "Go言語で書く"),
                (
                    "ギットワークツリーとギットハブとギット",
                    "git worktreeとGitHubとGit",
                ),
            ],
        );
    }

    #[test]
    fn spelling_variants_of_one_sound_match() {
        check(
            &post(""),
            &[
                ("カゴテスト", "cargo test"),
                ("カーゴ・テスト", "cargo test"),
                ("カーゴ　テスト", "cargo test"),
                ("ｶｰｺﾞﾃｽﾄ", "cargo test"),
                ("エイチチーチーピー", "HTTP"),
                ("エーチティティピー", "HTTP"),
                ("エッチティーティーピー", "HTTP"),
                ("ヴイエスコード", "VS Code"),
                ("ブイエスコウド", "VS Code"),
                ("エイピーアイ", "API"),
                ("エーピーアイー", "API"),
            ],
        );
    }

    #[test]
    fn latin_letters_get_the_case_of_the_term() {
        check(
            &post(""),
            &[
                ("githubのapi", "GitHubのAPI"),
                ("GITHUB と Api。", "GitHub と API。"),
                ("ＡＰＩを呼ぶ", "APIを呼ぶ"),
                ("git hubのA P I", "GitHubのAPI"),
                ("vscodeを開く", "VS Codeを開く"),
                ("c++で書く", "C++で書く"),
            ],
        );
        unchanged(&post(""), &["gitとGit", "read me the text", "a pi"]);
    }

    #[test]
    fn mixed_scripts_and_letter_names_match() {
        check(
            &post(""),
            &[
                ("Gitワークツリーを切る", "git worktreeを切る"),
                ("ギットworktree", "git worktree"),
                ("Gitハブ", "GitHub"),
                ("VSコード", "VS Code"),
                ("システムディー", "systemd"),
                ("システムdのユニット", "systemdのユニット"),
                ("システム D を使う", "systemd を使う"),
            ],
        );
    }

    #[test]
    fn a_match_does_not_start_or_end_inside_a_longer_word() {
        unchanged(
            &post(""),
            &[
                "cargoを使うブラストとラストスパート",
                "cargoのトラスト",
                "スラックスを買う",
                "システムディスクの空き",
                "システムデータベース",
                "カーゴテストパンツ",
                "github.com/foo を開く",
                "~/.github/workflows",
                "api_keyとapiaryとmy-api",
                "src/api/mod.rs",
                "--api",
                "http://example.com",
                "api2",
                "10GBのメモリ",
            ],
        );
    }

    #[test]
    fn known_words_may_join_a_term_in_a_katakana_run() {
        check(
            &post(""),
            &[
                (
                    "cargoでラストバインディングを作る",
                    "cargoでRustバインディングを作る",
                ),
                ("ローカルギットリポジトリ", "ローカルGitリポジトリ"),
                ("リナックスギットサーバー", "Linux Gitサーバー"),
                ("ラストアップ", "rustup"),
            ],
        );
    }

    #[test]
    fn an_ordinary_word_needs_its_context() {
        check(
            &post(""),
            &[
                ("cargoでラストを書く", "cargoでRustを書く"),
                ("カーゴテストはラストの機能", "cargo testはRustの機能"),
                ("ラスト製のツール", "Rust製のツール"),
                ("ゴールーチンはゴーの機能", "ゴールーチンはGoの機能"),
                ("環境変数のパス", "環境変数のPATH"),
                (
                    "ゴールーチンはラストアップとラスト",
                    "ゴールーチンはrustupとRust",
                ),
                (
                    "パス変数を見る。近いパスを探す。",
                    "PATH変数を見る。近いパスを探す。",
                ),
            ],
        );
        unchanged(
            &post(""),
            &[
                "ラストの一枚",
                "ラストオーダーです。",
                "パスを通す",
                "環境変数のパスワード",
                "ゴーサインが出た",
                "cargoのビルドはラスト1回",
                "cargoのビルドはラスト一回",
                "コンクレートとラスト",
                "cargoはらすとです。",
            ],
        );
    }

    #[test]
    fn hiragana_needs_a_whole_long_word() {
        check(
            &post(""),
            &[
                ("ぎっとはぶを開く", "GitHubを開く"),
                ("えーぴーあい", "API"),
            ],
        );
        unchanged(
            &post(""),
            &[
                "すらっと立つ",
                "ぎっとする",
                "かごてすと",
                "しあいに勝つ",
                "はぎっとはぶを",
                "ぎっとはぶん",
                "ごーと鳴る",
                "そのぱいそん",
            ],
        );
    }

    #[test]
    fn a_unit_needs_a_number_before_it() {
        check(
            &post(""),
            &[
                ("16ギガバイトのメモリ", "16GBのメモリ"),
                ("16 ギガバイト", "16 GB"),
            ],
        );
        unchanged(&post(""), &["ギガバイト単位"]);
    }

    #[test]
    fn short_readings_keep_their_vowel_length() {
        let p = post("Bill\tビル\nDBMS\tサーバー\n");
        check(&p, &[("ビル", "Bill"), ("サーバ", "DBMS")]);
        unchanged(&p, &["ビール", "ゴ"]);
    }

    #[test]
    fn a_longer_word_without_its_context_does_not_give_way_to_a_shorter_term() {
        let p = post("Foo\tフー\nBar\tバー\nFoobar\tフーバー\tクックス\n");
        check(&p, &[("クックスとフーバー", "クックスとFoobar")]);
        unchanged(&p, &["フーバー"]);
    }

    #[test]
    fn output_is_not_replaced_again() {
        let p = post("Rust\tラスト\nX\trust\n");
        check(&p, &[("ラスト", "Rust")]);
    }

    #[test]
    fn spaces_follow_the_surrounding_text() {
        check(
            &post(""),
            &[
                ("今日は ギット で 管理", "今日はGitで管理"),
                ("ギット ハブ と ギット", "GitHubとGit"),
                ("ギット リナックス", "Git Linux"),
                ("ギットrebase", "Git rebase"),
                ("パイソン3で書く", "Python3で書く"),
                ("use ギット now", "use Git now"),
                ("github を使う", "GitHub を使う"),
            ],
        );
    }

    #[test]
    fn the_dictionary_runs_first_and_its_text_stays() {
        let dict = |pairs: &[(&str, &str)]| {
            let pairs = pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
            PostProcessor::new(pairs).with_terms(Terms::new(&TermList::default(), &list(BUILTIN)))
        };
        check(
            &dict(&[("ギットハブ", "github"), ("カーゴ", "Cargo")]),
            &[
                ("ギットハブのエーピーアイ", "githubのAPI"),
                ("カーゴとラスト", "CargoとRust"),
                ("カーゴテスト", "Cargoテスト"),
            ],
        );
        check(
            &dict(&[("ギット", "ギット")]),
            &[("ギットとリナックス", "ギットとLinux")],
        );
    }

    #[test]
    fn the_users_terms_win_over_the_built_in_ones() {
        let p = post(
            "KoeInput\tコエ インプット\n\
             github\tギットハブ\n\
             Slack\t\n\
             lasto\tラスト\n",
        );
        check(
            &p,
            &[
                ("コエインプット", "KoeInput"),
                ("Koeインプット", "KoeInput"),
                ("ギットハブ", "github"),
                ("スラックとslack", "スラックとslack"),
                ("cargoとラスト", "cargoとlasto"),
            ],
        );
        let p = post("Rust\tラスタ\n");
        check(
            &p,
            &[("ラスタ", "Rust"), ("cargoとラスト", "cargoとラスト")],
        );
    }

    #[test]
    fn the_users_groups_add_to_the_built_in_ones() {
        let p = post("@compound\tブリッジ\n@rust\tボローチェッカー\n");
        check(
            &p,
            &[
                ("リナックスブリッジ", "Linuxブリッジ"),
                ("ラストのボローチェッカー", "Rustのボローチェッカー"),
                ("cargoとラスト", "cargoとRust"),
            ],
        );
    }

    #[test]
    fn an_unknown_group_never_removes_the_condition() {
        unchanged(&post("Rust\tラスト\t@nope\n"), &["ラストの一枚"]);
    }

    #[test]
    fn added_terms_can_be_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("terms.tsv");
        std::fs::write(&path, "# mine\nRust\tx\nRust\ty\n").unwrap();
        let rust = Term {
            written: "Rust".into(),
            readings: vec!["ラスト".into(), "ルスト".into()],
            context: vec!["@rust".into(), "クレート".into()],
        };
        let foo = Term {
            written: "foo bar".into(),
            readings: vec!["フー バー".into()],
            context: vec![],
        };
        assert_eq!(add_term(&path, &rust).unwrap(), AddOutcome::Replaced);
        assert_eq!(add_term(&path, &foo).unwrap(), AddOutcome::Added);
        assert_eq!(disable_term(&path, "Slack").unwrap(), AddOutcome::Added);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# mine\nRust\tラスト,ルスト\t@rust,クレート\nfoo bar\tフー バー\nSlack\t\n"
        );
        let loaded = load_terms(&path).unwrap();
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.list.terms[..2], [rust, foo]);
    }

    #[test]
    fn terms_that_cannot_be_read_back_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("terms.tsv");
        for (written, readings, context) in [
            ("", vec!["ア"], vec![]),
            ("#x", vec!["ア"], vec![]),
            ("@x", vec!["ア"], vec![]),
            ("a\tb", vec!["ア"], vec![]),
            ("x", vec![], vec![]),
            ("x", vec![""], vec![]),
            ("x", vec!["・"], vec![]),
            ("x", vec!["ア,イ"], vec![]),
            ("x", vec!["ア\tイ"], vec![]),
            ("x", vec!["ア"], vec![""]),
            ("x", vec!["ア"], vec!["イ、ウ"]),
        ] {
            let term = Term {
                written: written.into(),
                readings: readings.iter().map(|s| s.to_string()).collect(),
                context: context.iter().map(|s: &&str| s.to_string()).collect(),
            };
            assert!(add_term(&path, &term).is_err(), "{term:?}");
        }
        assert!(!path.exists());
    }

    #[test]
    fn malformed_lines_give_warnings() {
        let loaded = parse_terms(
            "\u{feff}# note\r\nRust\tラスト、らすと\tcargo, クレート\r\nno tab\r\n\tx\r\nGo\t\r\n",
            Path::new("t.tsv"),
        );
        assert_eq!(
            loaded.list.terms,
            vec![
                Term {
                    written: "Rust".into(),
                    readings: vec!["ラスト".into(), "らすと".into()],
                    context: vec!["cargo".into(), "クレート".into()],
                },
                Term {
                    written: "Go".into(),
                    readings: vec![],
                    context: vec![],
                },
            ]
        );
        assert_eq!(loaded.warnings.len(), 2, "{:?}", loaded.warnings);
        assert!(loaded.warnings[0].contains("t.tsv: line 3"));
        assert!(loaded.warnings[1].contains("line 4"));
    }

    fn builtin() -> TermList {
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/terms.tsv"));
        let loaded = load_terms(path).unwrap();
        assert_eq!(loaded.warnings, Vec::<String>::new());
        loaded.list
    }

    fn shipped() -> PostProcessor {
        PostProcessor::empty().with_terms(Terms::new(&TermList::default(), &builtin()))
    }

    #[test]
    fn every_built_in_reading_gives_its_term_where_its_context_allows() {
        let p = shipped();
        let list = builtin();
        let mut wrong = Vec::new();
        let mut expect = |text: String, want: String| {
            let got = p.apply(&text);
            if !got.ends_with(&want) {
                wrong.push((text, want, got));
            }
        };
        for term in &list.terms {
            assert!(!term.readings.is_empty(), "{} has no reading", term.written);
            let mut settings = Vec::new();
            for name in &term.context {
                match list.groups.iter().find(|(g, _)| g == name) {
                    _ if name == NUMBER => settings.push("16".to_string()),
                    Some((_, words)) => settings.extend(words.iter().map(|w| format!("{w}、"))),
                    None if name.starts_with('@') => panic!("{}: no group {name}", term.written),
                    None => settings.push(format!("{name}、")),
                }
            }
            for reading in term.readings.iter().map(|r| r.replace(' ', "")) {
                if settings.is_empty() {
                    expect(reading, term.written.clone());
                    continue;
                }
                expect(reading.clone(), reading.clone());
                for s in &settings {
                    let phrase = s.replace(&reading, &term.written);
                    if *s != phrase && p.apply(s) == phrase {
                        continue;
                    }
                    expect(format!("{s}{reading}。"), format!("{}。", term.written));
                }
            }
        }
        assert!(wrong.is_empty(), "(text, expected, got): {wrong:#?}");
    }

    #[test]
    fn the_built_in_terms_leave_ordinary_text_alone() {
        unchanged(
            &shipped(),
            &[
                "ラスト一周、頑張ってください。",
                "映画のラストシーンで泣きました。",
                "ラストオーダーは二十二時です。",
                "コンパイルはこれでラストです。",
                "Pythonの研修はこれがラスト",
                "cargoの設定を直したラストコミット",
                "ラストスパートでビルドを直す。",
                "ブラストとトラストとコントラスト",
                "パスを通してからパスワードを入れます。",
                "コンパスとバイパスとパスポート",
                "ゴールデンウィークにゴールしました。",
                "プロジェクトにゴーサインが出ました。",
                "サーバーのログを見て、サーバーを再起動します。",
                "サーバーレスのコンテナをクラスターにデプロイする。",
                "データベースのテーブルとクエリ",
                "ブランチを切ってコミットし、プルリクエストを出します。",
                "メールのアドレスとドメインを確認します。",
                "ルビーの指輪とパールのネックレス",
                "ジュリアとジェイソンが来ました。",
                "カールした髪とメイクが似合う。",
                "ダートのコースを走るスイフト",
                "アーチをくぐってアルパインの山へ",
                "ノームの置物とナットとボルト",
                "カーゴパンツとスラックス",
                "カーゴの荷物を積む。",
                "ローラとバートとクロードが話す。",
                "クロード・モネの絵とAIの絵",
                "モズクとキバナとカフカを読む。",
                "ジェミニとプロメテウスの神話",
                "ナイフのエッジを研ぐ。",
                "ウェブのエッジケースを考える。",
                "ズームレンズで撮る。",
                "マックでハンバーガーを食べる。",
                "ワードローブを片付ける。",
                "アップルパイとラズベリーパイ",
                "アンドロイドは電気羊の夢を見るか。",
                "スパークリングワインを開ける。",
                "リアクトルの出力",
                "ジャバラのホース",
                "クイックスタートの手順",
                "サファリパークのキリン",
                "サンバを踊る。",
                "通信のラグが気になる。",
                "LLMの応答のラグが気になる。",
                "ラマとアルパカ",
                "バベルの塔とオラクルのカード",
                "グラブとバットとボール",
                "コーデックスの写本",
                "ブレンダーでスムージーを作る。",
                "オニキスの指輪",
                "キュートなキャラクター",
                "パイソン柄の靴",
                "リアクトするだけでいいです。",
                "ビールとビルとビデオ",
                "シートとシードとシーズン",
                "カードとコードとコート",
                "エスカレーターとエレベーター",
                "デスクとディスクとディナー",
                "システムデザインとシステムデータとシステムディスク",
                "システムデーモンを止める。",
                "スクールとツールとプール",
                "ガイドとサイドとワイド",
                "アイデアとアイドルとアイロン",
                "アイチとサイタマ",
                "エイトとナイトとライト",
                "レストランとレストハウス",
                "ビートを刻む。",
                "ゼットンとウルトラマン",
                "メモリーカードのギガバイト数",
                "しあいのけっかをおしえてください。",
                "あいであがうかんだので、のーとにかいた。",
                "そのらすとがよかった。",
                "かーてんとてーぶるをかう。",
                "きゅうけいしつでやすむ。",
                "ごーごーとおとがする。",
                "らっぱをふいて、らいねんもがんばる。",
                "これはなのかまでにおねがいします。",
                "佐藤さんと鈴木さんがサトウを買う。",
                "ジェンキンスさんのホームブリューのビール",
                "カーゴドックにカーゴロックを付ける。",
                "オープンシフト制のアルバイト",
                "スタンダードインに泊まる。",
                "建設業のビムを学ぶ。",
                "お疲れさまです。明日の会議の資料を送ります。",
                "それでは、よろしくお願いいたします。",
            ],
        );
    }

    #[test]
    fn the_built_in_terms_do_not_touch_common_katakana_words() {
        let words = "アート アイス アイテム アイドル アクセス アクセル アジア アナウンス アニメ アパート アルバム アルバイト \
            アンケート アンテナ イギリス イコール イタリア イメージ イヤホン インク インド ウイルス ウール エアコン \
            エース エコ エッセイ エネルギー エプロン エレガント エンド オイル オーダー オーナー オープン オイスター \
            オフィス オペラ オレンジ ガーデン カーテン カード カーブ ガイド カウンター カカオ ガス カップ カバー カフェ \
            カメラ カラー ガラス カレー カレンダー カロリー ギター キッチン キャンセル キャンプ キロ クーラー クッキー \
            クラス グラス クラブ グラフ クリーム クリスマス グループ ケーキ ケース ゲート ゲーム コース コート コード \
            コーヒー コーラ コップ コピー コンサート コンビニ サービス サイズ サイン サウンド サッカー サラダ サンダル \
            サンドイッチ シーズン シーツ シート シール シェフ シチュー シャツ シャワー ジュース ショップ シリーズ スイッチ \
            スーツ スーパー スープ スカート スキー スキル スケート スケジュール スタート スタイル スタッフ ステーキ ステージ \
            ストーリー ストップ スピード スプーン スペース スポーツ スマホ スライド セール セーター セット センター ソース \
            ソファ ダイエット タイトル タイプ タイム タイヤ タオル タクシー タワー ダンス チーズ チーム チェック チケット \
            チャンス ツアー データ デート テーブル テープ テーマ デザート デザイン デスク テスト テニス デパート テレビ \
            テント ドア トイレ ドーナツ トップ ドライブ ドラマ トラック トランプ ドレス トンネル ナイフ ニュース ネクタイ \
            ノート ノック バイク バイト ハイキング バス バター バッグ バッテリー パーティー ハート ハードル パターン パーク \
            バランス バレー パン ハンカチ バンド ハンドル パンツ ビール ピアノ ビザ ピザ ビジネス ビデオ ビル ピンク ファン \
            フィルム プール フェンス フォーク ブラウス ブラシ プラス プラン プリント ブレーキ プレゼント プロ フロア ペア \
            ページ ペット ベッド ベル ベルト ペン ベンチ ボート ボーナス ホーム ボール ポスト ポケット ホテル ポイント マーク \
            マイク マイナス マスク マスター マッチ マナー マンション ミルク ミス ムード メートル メール メニュー メモ メンバー \
            モーター モデル ユーモア ヨーグルト ライオン ライト ライバル ラジオ ラスト ランチ リーダー リサイクル リズム \
            リボン リモコン ルール ルビー レコード レシート レシピ レストラン レベル レモン レンズ ローン ロケット ロビー \
            ロボット ワイン ワイシャツ ワード ワンピース";
        let p = shipped();
        for w in words.split_whitespace() {
            for text in [
                format!("{w}を使います。"),
                format!("新しい{w}とLinuxのコマンド"),
            ] {
                assert_eq!(p.apply(&text), text);
            }
        }
    }

    #[test]
    fn the_built_in_terms_fix_technical_sentences() {
        check(
            &shipped(),
            &[
                (
                    "カーゴテストとカーゴクリッピーを実行して、ラストのコードを直します。",
                    "cargo testとcargo clippyを実行して、Rustのコードを直します。",
                ),
                (
                    "ギットハブのアクションズでドッカーコンテナをビルドする。",
                    "GitHubのアクションズでDockerコンテナをビルドする。",
                ),
                (
                    "ジェイソンのレスポンスをエーピーアイで返す。",
                    "JSONのレスポンスをAPIで返す。",
                ),
                (
                    "デビアンのシステムdとディーバスとパイプワイヤーの設定",
                    "DebianのsystemdとD-BusとPipeWireの設定",
                ),
                (
                    "クバネティスのヘルムチャートをテラフォームで管理",
                    "KubernetesのHelmチャートをTerraformで管理",
                ),
                (
                    "クロードコードでエムシーピーサーバーを作る。",
                    "Claude CodeでMCPサーバーを作る。",
                ),
                (
                    "メモリは32ギガバイトで、シーピーユーは4.5ギガヘルツです。",
                    "メモリは32GBで、CPUは4.5GHzです。",
                ),
                (
                    "コエインプットはファイティクスファイブとモズクで動きます。",
                    "KoeInputはfcitx5とMozcで動きます。",
                ),
                (
                    "ネオビムの設定をルアで書く。ブイエスコードも使う。",
                    "Neovimの設定をLuaで書く。VS Codeも使う。",
                ),
                ("dockerとgitとLinuxのarch", "dockerとgitとLinuxのarch"),
            ],
        );
    }

    /// `cargo test --release -p koeinput-core matching_time -- --ignored --nocapture`
    #[test]
    #[ignore = "prints timings; run it in a release build"]
    fn matching_time() {
        use std::time::Instant;
        let list = builtin();
        let quantiles = |mut times: Vec<f64>| {
            times.sort_by(f64::total_cmp);
            let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
            format!(
                "p50 {:.1} us, p99 {:.1} us, max {:.1} us",
                at(0.5),
                at(0.99),
                at(1.0)
            )
        };
        let measure = |runs: usize, f: &dyn Fn()| {
            (0..runs)
                .map(|_| {
                    let start = Instant::now();
                    f();
                    start.elapsed().as_secs_f64() * 1e6
                })
                .collect::<Vec<_>>()
        };
        let build = measure(50, &|| {
            std::hint::black_box(Terms::new(&TermList::default(), &list));
        });
        eprintln!("build, {} terms: {}", list.terms.len(), quantiles(build));

        let sentence = "カーゴテストを実行して、ラストのコードをギットハブのプルリクエストに出します。\
            サーバーのログとデータベースのクエリを確認して、明日の会議までに資料をまとめてください。";
        let (plain, with_terms) = (PostProcessor::empty(), shipped());
        for repeat in [1, 4, 12] {
            let text = sentence.repeat(repeat);
            assert_ne!(plain.apply(&text), with_terms.apply(&text));
            for (name, p) in [("without terms", &plain), ("with terms", &with_terms)] {
                let times = measure(5000, &|| {
                    std::hint::black_box(p.apply(std::hint::black_box(&text)));
                });
                eprintln!(
                    "{} characters, {name}: {}",
                    text.chars().count(),
                    quantiles(times)
                );
            }
        }
    }
}
