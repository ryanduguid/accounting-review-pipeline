// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! evatt/redact.py, preserving code-point masks and the two line conventions.
use crate::{
    entities::{self, Entity},
    patterns::{self, Result, Span},
    pytext,
};
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::Entry};

pub type Counts = Vec<(String, usize)>;

fn count(counts: &mut Counts, kind: &str) {
    if let Some((_, n)) = counts.iter_mut().find(|(k, _)| k == kind) {
        *n += 1;
    } else {
        counts.push((kind.into(), 1));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unknown {
    pub kind: String,
    pub value: String,
    pub line: usize,
    pub context: std::sync::Arc<str>,
    /// Every place the sweep saw this value, as byte ranges of `Redaction::source`.
    /// `residual` alone gives ranges of the text it swept.
    pub spans: Vec<(usize, usize)>,
}

pub struct Lines {
    pub lines: Vec<std::sync::Arc<str>>,
    pub starts: Vec<usize>,
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let mut lines = Vec::new();
        let mut starts = Vec::new();
        let mut start = 0;
        let mut chars = text.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if !pytext::is_line_break(ch as u32) {
                continue;
            }
            let mut end = i + ch.len_utf8();
            if ch == '\r' && chars.peek().is_some_and(|&(_, c)| c == '\n') {
                end = chars.next().unwrap().0 + 1;
            }
            starts.push(start);
            lines.push(pytext::strip(&text[start..end]).into());
            start = end;
        }
        if start < text.len() {
            starts.push(start);
            lines.push(pytext::strip(&text[start..]).into());
        }
        Self { lines, starts }
    }

    pub fn locate(&self, pos: usize) -> (usize, std::sync::Arc<str>) {
        let index = self.starts.partition_point(|&s| s <= pos);
        if index == 0 {
            return (1, std::sync::Arc::from(""));
        }
        (index, self.lines[index - 1].clone())
    }

    fn unknown(&self, kind: &str, value: &str, span: (usize, usize)) -> Unknown {
        let (line, context) = self.locate(span.0);
        Unknown {
            kind: kind.into(),
            value: value.into(),
            line,
            context,
            spans: vec![span],
        }
    }
}

/// One candidate for each value on a line, holding every place the sweep saw it.
fn once_a_line(found: Vec<Unknown>) -> Vec<Unknown> {
    let mut first: HashMap<_, usize> = HashMap::new();
    let mut kept: Vec<Unknown> = Vec::new();
    for u in found {
        match first.entry((u.line, u.value.clone())) {
            Entry::Occupied(at) => kept[*at.get()].spans.extend(u.spans),
            Entry::Vacant(at) => {
                at.insert(kept.len());
                kept.push(u);
            }
        }
    }
    kept
}

/// Text built from a source, with the source offset of each byte copied from it.
#[derive(Default)]
struct Traced {
    text: String,
    origin: Vec<Option<usize>>,
}

impl Traced {
    fn copy(&mut self, source: &str, start: usize, end: usize) {
        self.text.push_str(&source[start..end]);
        self.origin.extend((start..end).map(Some));
    }

    fn insert(&mut self, text: &str) {
        self.text.push_str(text);
        self.origin.resize(self.text.len(), None);
    }
}

/// Each mask writes one '#' per Python code point. `original` maps masked
/// UTF-8 byte boundaries back to the original document, composed across masks
/// in linear time. No byte-based filler changes lookbehind or word boundaries.
pub struct Mask {
    pub text: String,
    pub original: Vec<usize>,
}

impl Mask {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            original: (0..=text.len()).collect(),
        }
    }

    pub fn blank(self, name: &str) -> Result<Self> {
        let mut text = String::new();
        let mut original = Vec::new();
        let mut cursor = 0;
        for m in patterns::matches(name, &self.text)? {
            let m = m.get(0).unwrap();
            text.push_str(&self.text[cursor..m.start()]);
            original.extend_from_slice(&self.original[cursor..m.start()]);
            for (i, _) in m.as_str().char_indices() {
                text.push('#');
                original.push(self.original[m.start() + i]);
            }
            cursor = m.end();
        }
        text.push_str(&self.text[cursor..]);
        original.extend_from_slice(&self.original[cursor..]);
        Ok(Self { text, original })
    }
}

fn normalise(kind: &str, value: &str) -> String {
    if kind == "email" {
        return pytext::casefold(pytext::strip(value));
    }
    let digits = patterns::digits(value);
    if kind == "medicare" {
        digits.chars().take(10).collect()
    } else {
        digits
    }
}

fn structured(text: &str) -> Result<(Traced, Counts)> {
    let mut assigned = HashMap::new();
    let mut ordinals = HashMap::new();
    let mut counts = Vec::new();
    let mut out = Traced::default();
    let mut cursor = 0;
    for span in patterns::structured_spans(text)? {
        let key = (span.kind.clone(), normalise(&span.kind, &span.value));
        let placeholder = assigned.entry(key).or_insert_with(|| {
            let ordinal = ordinals.entry(span.kind.clone()).or_insert(0);
            *ordinal += 1;
            format!("{}_{:02}", span.kind.to_ascii_uppercase(), ordinal)
        });
        count(&mut counts, &span.kind);
        out.copy(text, cursor, span.start);
        if span.start > 0
            && !pytext::is_space(text[..span.start].chars().next_back().unwrap() as u32)
            && !pytext::is_word(text[span.start..].chars().next().unwrap() as u32)
        {
            out.insert(" ");
        }
        out.insert(placeholder);
        cursor = span.end;
    }
    out.copy(text, cursor, text.len());
    Ok((out, counts))
}

pub const NUMBER_SEPARATORS: &str = " \t-/.,\u{2010}\u{2011}\u{2012}\u{2013}\u{2014}\u{2015}\u{2212}";

fn decimal_int(text: &str) -> u32 {
    text.chars()
        .fold(0, |n, c| n * 10 + pytext::decimal_value(c as u32).unwrap())
}

fn date_end(text: &str) -> Result<usize> {
    let Some(m) = patterns::search("_DATE_LEAD", text, 0)? else {
        return Ok(0);
    };
    if m.get(0).unwrap().start() != 0 {
        return Ok(0);
    }
    let (y, mo, d) = if m.get(1).is_some() { (1, 2, 3) } else { (6, 5, 4) };
    let get = |i| decimal_int(m.get(i).unwrap().as_str());
    if entities::date_valid(get(y), get(mo), get(d)) {
        Ok(m.get(0).unwrap().end())
    } else {
        Ok(0)
    }
}

fn token_end(chars: &[(usize, char)], mut cursor: usize, stats: &mut ScanStats) -> usize {
    while cursor + 1 < chars.len() {
        stats.examined();
        if pytext::is_decimal(chars[cursor].1 as u32) {
            cursor += 1;
            continue;
        }
        let mut following = cursor;
        while following + 1 < chars.len() && following - cursor < 2 && NUMBER_SEPARATORS.contains(chars[following].1) {
            stats.examined();
            following += 1;
        }
        if following == cursor || following + 1 == chars.len() || !pytext::is_decimal(chars[following].1 as u32) {
            break;
        }
        cursor = following + 1;
    }
    cursor
}

/// Maximal numeric tokens: the cursor always advances. Each gap inspects at
/// most two separators plus its next digit. Date/amount checks run once per
/// complete token, never over suffixes. Total scanned characters are bounded.
#[derive(Default, Debug, Clone)]
pub struct ScanStats {
    pub candidate_starts: usize,
    pub characters_examined: usize,
}

impl ScanStats {
    #[inline]
    fn examined(&mut self) {
        #[cfg(any(test, feature = "probe"))]
        {
            self.characters_examined += 1;
        }
    }
    #[inline]
    fn candidate(&mut self) {
        #[cfg(any(test, feature = "probe"))]
        {
            self.candidate_starts += 1;
        }
    }
}

pub fn numbers(text: &str) -> Result<Vec<Span>> {
    numbers_counted(text).map(|(spans, _)| spans)
}

/// Words that say a figure beside them is an identifier, whatever it looks like.
const IDENTIFIER_LABELS: [&str; 7] = [
    "tfn",
    "abn",
    "acn",
    "medicare",
    "tax file",
    "business number",
    "company number",
];
/// What the hook reads glued after a label (`TFNs`, `tfnNumber`, `abnNo`); the
/// first, empty, is all `redact` reads.
const LABEL_SUFFIXES: [&str; 7] = ["", "s", "no", "nos", "num", "number", "numbers"];
/// Words that say the figure straight after them is a bank account number.
const ACCOUNT_LABELS: [&str; 4] = ["account", "acct", "acc", "a/c"];
/// Words that may stand between an account label and its number.
const ACCOUNT_QUALIFIERS: [&str; 3] = ["number", "num", "no"];
/// How far along a line a label counts as near, in bytes.
const LABEL_REACH: usize = 40;
/// What `without_markup` writes over a tag or a character reference.
const MARKUP_BLANK: char = '\0';

#[derive(Clone, Copy, PartialEq)]
enum Gap {
    /// Crossed by the token scan.
    Token,
    /// Too wide for a token, or holding marks a token stops at, yet still inside
    /// one printed number as far as anyone can tell.
    Split,
    /// A line break in a wrap's shape. It joins whole groups only.
    Wrap,
    /// Beside money. It joins only near an identifier's label.
    Money,
    Break,
}

/// What lies between 2 digit runs. A letter or a digit ends a number, and so does
/// `#`, which is what a mask writes over a date, an address or a placeholder. Any
/// other same-line gap is a possible number; a line break needs a wrap's shape.
fn gap(text: &str) -> Gap {
    if text.chars().count() <= 2 && text.chars().all(|c| NUMBER_SEPARATORS.contains(c)) {
        return Gap::Token;
    }
    if text.chars().any(|c| c.is_alphanumeric() || c == '#') {
        return Gap::Break;
    }
    if !text.contains('\n') {
        return Gap::Split;
    }
    let marks: String = text
        .chars()
        .filter(|c| !('\u{2010}'..='\u{2015}').contains(c) && !['-', '\u{2212}', '\u{ad}', MARKUP_BLANK].contains(c))
        .collect();
    let one_line = marks.matches('\n').count() <= 1;
    // _JOIN_SPLIT has no lookaround or backreference, so fancy_regex hands it
    // whole to the regex crate, whose matching cannot fail.
    if one_line && patterns::full("_JOIN_SPLIT", &marks).expect("_JOIN_SPLIT cannot fail to match") {
        Gap::Wrap
    } else {
        Gap::Break
    }
}

/// `text` with its tags and character references blanked byte for byte, so
/// offsets still hold. A tag keeps its digits: a number can sit in an attribute.
/// The blank is `MARKUP_BLANK`, so a label can be read with its markup gone.
fn without_markup(text: &str, stats: &mut ScanStats) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut cursor = 0;
    // No `<` before this offset can close, so each line is searched once.
    let mut unclosed_until = 0;
    while cursor < bytes.len() {
        let rest = &text.as_bytes()[cursor..];
        let length = match rest[0] {
            b'<' if cursor >= unclosed_until && rest.get(1).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/') => {
                let end = rest.iter().position(|b| {
                    stats.examined();
                    matches!(b, b'>' | b'\n')
                });
                let closed = end.filter(|end| rest[*end] == b'>');
                if closed.is_none() {
                    unclosed_until = cursor + end.unwrap_or(rest.len());
                }
                closed.map(|end| (end + 1, true))
            }
            b'&' => rest
                .iter()
                .take(12)
                .skip(1)
                .position(|b| !(b.is_ascii_alphanumeric() || *b == b'#'))
                .filter(|end| *end > 0 && rest[end + 1] == b';')
                .filter(|_| rest[1].is_ascii_alphabetic() || rest[1] == b'#')
                .map(|end| (end + 2, false)),
            _ => None,
        };
        let Some((length, keep_digits)) = length else {
            cursor += 1;
            continue;
        };
        for byte in &mut bytes[cursor..cursor + length] {
            if !(keep_digits && byte.is_ascii_digit()) {
                *byte = MARKUP_BLANK as u8;
            }
        }
        cursor += length;
    }
    String::from_utf8(bytes).expect("only whole characters between ASCII marks were blanked")
}

/// Each run of decimal digits, as byte offsets.
fn digit_runs(text: &str) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (start, ch) in text.char_indices() {
        if !pytext::is_decimal(ch as u32) {
            continue;
        }
        match runs.last_mut() {
            Some(last) if last.1 == start => last.1 += ch.len_utf8(),
            _ => runs.push((start, start + ch.len_utf8())),
        }
    }
    runs
}

/// The first identifier kind whose check `digits` passes.
pub fn checked_kind(digits: &str) -> Result<Option<&'static str>> {
    for kind in ["abn", "medicare", "tfn", "acn"] {
        if patterns::valid(kind, digits)? {
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// Whether an identifier's label sits on `span`'s line within `LABEL_REACH`
/// bytes of it, read with markup blanked. For the hook, a label glued to the word
/// or number before it counts (`2024tfn`, `clientTfn`), as does one with a plural
/// or number word glued after it (`TFNs`, `tfnNumber`).
pub(crate) fn label_near(text: &str, span: (usize, usize)) -> bool {
    let from = text.floor_char_boundary(span.0.saturating_sub(LABEL_REACH));
    let to = text.ceil_char_boundary(span.1 + LABEL_REACH);
    let view = without_markup(&text[from..to], &mut ScanStats::default());
    near_label(&view, (span.0 - from, span.1 - from), true)
}

/// Whether `text` holds an identifier's label, in any case, with no letter or digit
/// after it and, unless `glued`, none before it. When `glued`, a plural or a
/// number word may join the label first (`TFNs`, `tfnNumber`).
fn names_identifier(text: &str, glued: bool) -> bool {
    let text = text.to_ascii_lowercase();
    let suffixes = if glued {
        &LABEL_SUFFIXES[..]
    } else {
        &LABEL_SUFFIXES[..1]
    };
    IDENTIFIER_LABELS.iter().any(|label| {
        text.match_indices(label).any(|(at, _)| {
            let rest = &text[at + label.len()..];
            (glued || !text[..at].chars().next_back().is_some_and(char::is_alphanumeric))
                && suffixes.iter().any(|suffix| {
                    rest.strip_prefix(suffix)
                        .is_some_and(|rest| !rest.chars().next().is_some_and(char::is_alphanumeric))
                })
        })
    })
}

/// Whether a label sits near `span` on its own line.
fn near_label(text: &str, span: (usize, usize), glued: bool) -> bool {
    let from = text.floor_char_boundary(span.0.saturating_sub(LABEL_REACH));
    let to = text.ceil_char_boundary(span.1 + LABEL_REACH);
    let before = text[from..span.0].rsplit('\n').next().unwrap_or_default();
    let after = text[span.1..to].split('\n').next().unwrap_or_default();
    // Markup can sit between a label's words or inside a word: `T<b>F</b>N`.
    [before, after].iter().any(|side| {
        let spaced = side.replace(MARKUP_BLANK, " ");
        let words: Vec<_> = spaced.split_whitespace().collect();
        names_identifier(&words.join(" "), glued) || names_identifier(&side.replace(MARKUP_BLANK, ""), glued)
    })
}

/// `text` without a trailing `word`, if `word` ends it as a whole word.
fn strip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.strip_suffix(word)?;
    (!head.chars().next_back().is_some_and(char::is_alphanumeric)).then_some(head)
}

/// Whether an account label, in any case, ends the line before `start`, past
/// punctuation, markup and a qualifier such as `number` or `no.`, as in
/// `Account number: 123456`, `A/C 1234567` and `<td>Account</td><td>123456`. The
/// look-back is `LABEL_REACH` bytes, so a line of many numbers is read in linear
/// time. A tag the look-back cuts or one closing after `start` stays as text.
fn account_labelled(text: &str, start: usize, stats: &mut ScanStats) -> bool {
    let from = text.floor_char_boundary(start.saturating_sub(LABEL_REACH));
    let before = without_markup(&text[from..start], stats)
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let trim = |s: &str| {
        s.trim_end_matches(|c: char| c.is_whitespace() || c == MARKUP_BLANK || ":#.,-=*_`(|".contains(c))
            .len()
    };
    let mut rest = &before[..trim(&before)];
    if let Some(head) = ACCOUNT_QUALIFIERS.iter().find_map(|word| strip_word(rest, word)) {
        rest = &head[..trim(head)];
    }
    ACCOUNT_LABELS.iter().any(|label| strip_word(rest, label).is_some())
}

/// Each 9, 10 and 11 digit window of one chain of runs that crosses a split gap
/// and passes a check, as the byte span of the runs it touches. A digit touching
/// the number stays in the span, and a window can start or end inside a run,
/// unless it crosses a wrap: an invalid number wrapped across lines must not halt
/// on some part of it.
fn chain_identifiers(
    text: &str,
    runs: &[(usize, usize)],
    gaps: &[Gap],
    kept: Option<&[bool]>,
    stats: &mut ScanStats,
) -> Result<Vec<(usize, usize)>> {
    let mut found = Vec::new();
    if kept.is_none() && gaps.iter().all(|gap| *gap == Gap::Token) {
        return Ok(found);
    }
    let digits: Vec<(char, usize, usize)> = runs
        .iter()
        .enumerate()
        .flat_map(|(index, run)| {
            text[run.0..run.1]
                .char_indices()
                .map(move |(offset, c)| (c, index, run.0 + offset))
        })
        .collect();
    for width in 9..=11 {
        for window in digits.windows(width) {
            stats.candidate();
            let (first, last) = (window[0], window[width - 1]);
            let (head, tail) = (first.1, last.1);
            let crossed = &gaps[head..tail];
            let whole_runs = first.2 == runs[head].0 && last.2 + last.0.len_utf8() == runs[tail].1;
            let wanted = kept.map_or(crossed.iter().any(|gap| *gap != Gap::Token), |kept| {
                window.iter().any(|digit| kept[digit.2]) && window.iter().any(|digit| !kept[digit.2])
            });
            if wanted && (whole_runs || !crossed.contains(&Gap::Wrap)) {
                let joined: String = window.iter().map(|digit| digit.0).collect();
                let span = (runs[head].0, runs[tail].1);
                if checked_kind(&joined)?.is_some() && (!crossed.contains(&Gap::Money) || near_label(text, span, false))
                {
                    found.push(span);
                }
            }
        }
    }
    Ok(found)
}

/// Which runs are written as money, as in `1,234.56`: digits, a point and 2 more,
/// with any comma groups before them.
fn money_runs(text: &str, runs: &[(usize, usize)]) -> Vec<bool> {
    let between = |index: usize| &text[runs[index].1..runs[index + 1].0];
    let width = |index: usize| runs[index].1 - runs[index].0;
    let mut money = vec![false; runs.len()];
    for last in 1..runs.len() {
        if between(last - 1) == "." && width(last) == 2 {
            let mut first = last - 1;
            while first > 0 && between(first - 1) == "," && width(first) == 3 {
                first -= 1;
            }
            money[first..=last].fill(true);
        }
    }
    money
}

/// Digit runs no token joins that together pass a TFN, ACN, Medicare or ABN
/// check, as byte offsets. A check digit passes about 1 time in 10, and every
/// window is a fresh try, so a chain of ordinary numbers would nearly always
/// halt. Money therefore joins only near an identifier's label; other numbers
/// that share a line or wrap across lines can halt, as the columnar rows of the
/// README's benchmark show. Each chain is walked once, so the work grows with the
/// digits in the text.
fn split_identifiers(text: &str, kept: Option<&[bool]>, stats: &mut ScanStats) -> Result<Vec<(usize, usize)>> {
    let text = without_markup(text, stats);
    let runs = digit_runs(&text);
    let money = money_runs(&text, &runs);
    let gaps = runs
        .windows(2)
        .zip(money.windows(2))
        .map(|(pair, money)| {
            let between = &text[pair[0].1..pair[1].0];
            let inside = money[0] && money[1] && matches!(between, "." | ",");
            let plain = gap(between);
            if (money[0] || money[1]) && !inside && plain != Gap::Break {
                Gap::Money
            } else {
                plain
            }
        })
        .collect::<Vec<_>>();
    let mut found = Vec::new();
    let mut first = 0;
    while first < runs.len() {
        let mut last = first;
        while last < gaps.len() && gaps[last] != Gap::Break {
            last += 1;
        }
        let chain = chain_identifiers(&text, &runs[first..=last], &gaps[first..last], kept, stats)?;
        found.extend(chain);
        first = last + 1;
    }
    Ok(found)
}

/// Whether `tokens` already name every digit of `span`, so that a halt quotes
/// them apart and each stays one value in triage.
fn named_by_tokens(text: &str, tokens: &[(usize, usize)], span: (usize, usize)) -> bool {
    text[span.0..span.1]
        .char_indices()
        .filter(|(_, c)| pytext::is_decimal(*c as u32))
        .all(|(offset, _)| {
            let at = span.0 + offset;
            let next = tokens.partition_point(|&(_, end)| end <= at);
            tokens.get(next).is_some_and(|&(start, _)| start <= at)
        })
}

pub fn numbers_counted(text: &str) -> Result<(Vec<Span>, ScanStats)> {
    let mut stats = ScanStats::default();
    let mut chars: Vec<_> = text.char_indices().collect();
    chars.push((text.len(), '\0'));
    let mut cursor = 0;
    let mut found = Vec::new();
    while cursor + 1 < chars.len() {
        stats.examined();
        if !pytext::is_decimal(chars[cursor].1 as u32) {
            cursor += 1;
            continue;
        }
        stats.candidate();
        let mut start = chars[cursor].0;
        cursor += 1;
        cursor = token_end(&chars, cursor, &mut stats);
        let end = chars[cursor].0;
        let value = &text[start..end];
        let date = date_end(value)?;
        if date > 0 {
            let remainder = value[date..].trim_start_matches(|c| NUMBER_SEPARATORS.contains(c));
            start += value.len() - remainder.len();
        }
        let value = &text[start..end];
        let digits: String = value.chars().filter(|c| pytext::is_decimal(*c as u32)).collect();
        // A labelled bank account number has 6 or 7 digits too.
        let count = digits.chars().count();
        if count < 8 && !((6..=7).contains(&count) && account_labelled(text, start, &mut stats)) {
            continue;
        }
        if patterns::full("_AMOUNT", value)? && checked_kind(&digits)?.is_none() {
            continue;
        }
        found.push((start, end));
    }
    let split = split_identifiers(text, None, &mut stats)?;
    let split: Vec<_> = split
        .into_iter()
        .filter(|span| !named_by_tokens(text, &found, *span))
        .collect();
    found.extend(split);
    let spans = patterns::merge(found)
        .into_iter()
        .map(|(start, end)| Span {
            start,
            end,
            kind: "number".into(),
            value: text[start..end].into(),
        })
        .collect();
    Ok((spans, stats))
}

fn mapped_numbers(mask: &Mask) -> Result<Vec<(usize, usize)>> {
    Ok(numbers(&mask.text)?
        .iter()
        .map(|s| (mask.original[s.start], mask.original[s.end]))
        .collect())
}

struct EntityMatch {
    start: usize,
    end: usize,
    priority: usize,
    open: String,
    close: String,
}

fn entity_matches(
    text: &str,
    entries: &[Entity],
    matchers: Option<&[Option<fancy_regex::Regex>]>,
) -> Result<Vec<EntityMatch>> {
    let mut found = Vec::new();
    for (priority, entity) in entries.iter().enumerate() {
        let value = entity.value.os_text();
        if pytext::strip(&value).is_empty() || patterns::has("PLACEHOLDER_CI", &value)? {
            continue;
        }
        if !patterns::full("PLACEHOLDER", &entity.placeholder)?
            || entity.placeholder.rsplit_once('_').map(|p| p.0) != entities::prefix(&entity.kind)
        {
            continue;
        }
        if patterns::value_parts(&value)?.is_empty() {
            continue;
        }
        let compiled;
        let matcher = match matchers.and_then(|all| all.get(priority)).and_then(Option::as_ref) {
            Some(existing) => existing,
            None => {
                compiled = entities::matcher(entity)?;
                &compiled
            }
        };
        for m in matcher.captures_iter(text) {
            let m = m.map_err(patterns::runtime)?;
            let whole = m.get(0).unwrap();
            found.push(EntityMatch {
                start: whole.start(),
                end: whole.end(),
                priority,
                open: m.name("open").unwrap().as_str().into(),
                close: m.name("close").unwrap().as_str().into(),
            });
        }
    }
    found.sort_by_key(|m| (m.start, std::cmp::Reverse(m.end - m.start), m.priority));
    Ok(found)
}

fn partial_number(numbers: &[(usize, usize)], start: usize, end: usize) -> bool {
    let first = numbers.partition_point(|&(_, e)| e <= start);
    let next = numbers.partition_point(|&(s, _)| s < end);
    first < next && (start > numbers[first].0 || end < numbers[next - 1].1)
}

fn replace_entities(
    text: &str,
    entries: &[Entity],
    matchers: Option<&[Option<fancy_regex::Regex>]>,
) -> Result<(Traced, Counts)> {
    let protected: Vec<_> = patterns::matches("CARRIED_PLACEHOLDER", text)?
        .iter()
        .map(|m| {
            let t = m.name("token").unwrap();
            (t.start(), t.end())
        })
        .collect();
    let numeric = Mask::new(text)
        .blank("ADDRESS")?
        .blank("DOB")?
        .blank("CARRIED_PLACEHOLDER")?;
    let numbers = mapped_numbers(&numeric)?;
    let ambiguous = patterns::merge(patterns::ambiguous(text)?.iter().map(|a| (a.start, a.end)).collect());
    let mut counts = Vec::new();
    let mut out = Traced::default();
    let mut cursor = 0;
    let mut previous_close = String::new();
    let mut accepted = false;
    for m in entity_matches(text, entries, matchers)? {
        if m.start < cursor
            || patterns::intersects(&protected, m.start, m.end)
            || patterns::intersects(&ambiguous, m.start, m.end)
            || partial_number(&numbers, m.start, m.end)
        {
            continue;
        }
        let entity = &entries[m.priority];
        count(&mut counts, &entity.kind);
        if accepted && m.start == cursor && previous_close.is_empty() && m.open.is_empty() {
            out.insert(" ");
        }
        out.copy(text, cursor, m.start);
        out.insert(&m.open.replace('_', "*"));
        out.insert(&entity.placeholder);
        out.insert(&m.close.replace('_', "*"));
        previous_close = m.close;
        cursor = m.end;
        accepted = true;
    }
    out.copy(text, cursor, text.len());
    Ok((out, counts))
}

fn number_unknowns(numeric: &Mask, ambiguous: &Mask, lines: &Lines) -> Result<Vec<Unknown>> {
    let ambiguous = patterns::ambiguous(&ambiguous.text)?
        .iter()
        .map(|a| patterns::Ambiguous {
            start: ambiguous.original[a.start],
            digit_start: ambiguous.original[a.digit_start],
            end: ambiguous.original[a.end],
            value: a.value.clone(),
        })
        .collect::<Vec<_>>();
    let protected = patterns::merge(ambiguous.iter().map(|a| (a.digit_start, a.end)).collect());
    let windows = if protected.is_empty() {
        Vec::new()
    } else {
        patterns::merge(split_identifiers(&numeric.text, None, &mut ScanStats::default())?)
    };
    let mut found = Vec::new();
    for a in ambiguous {
        found.push(lines.unknown("number", &a.value, (a.digit_start, a.end)));
    }
    for s in numbers(&numeric.text)? {
        let (start, end) = (numeric.original[s.start], numeric.original[s.end]);
        // An ambiguous group can sit inside a valid number, or a window of one.
        let digits: String = s.value.chars().filter(|c| pytext::is_decimal(*c as u32)).collect();
        let holds_identifier = patterns::intersects(&windows, s.start, s.end) || checked_kind(&digits)?.is_some();
        if patterns::intersects(&protected, start, end) && !holds_identifier {
            continue;
        }
        found.push(lines.unknown("number", &s.value, (start, end)));
    }
    Ok(once_a_line(found))
}

/// A number whose last group starts an address: the address mask hides that group
/// from the sweep, so the halt would name the address and not the number.
fn numbers_into_addresses(text: &str, lines: &Lines) -> Result<Vec<Unknown>> {
    let addresses: Vec<_> = patterns::matches("ADDRESS", text)?
        .iter()
        .map(|m| m.get(0).unwrap().start())
        .collect();
    let mut found = Vec::new();
    if addresses.is_empty() {
        return Ok(found);
    }
    let numeric = Mask::new(text).blank("DOB")?.blank("CARRIED_PLACEHOLDER")?;
    for s in numbers(&numeric.text)? {
        let (start, end) = (numeric.original[s.start], numeric.original[s.end]);
        let next = addresses.partition_point(|&address| address <= start);
        if addresses.get(next).is_some_and(|&address| address < end) {
            found.push(lines.unknown("number", &s.value, (start, end)));
        }
    }
    Ok(found)
}

pub fn residual(text: &str) -> Result<Vec<Unknown>> {
    residual_with_lines(text, &Lines::new(text))
}

fn residual_with_lines(text: &str, lines: &Lines) -> Result<Vec<Unknown>> {
    let mut found = Vec::new();
    for (kind, name) in [("address", "ADDRESS"), ("date", "DOB")] {
        for m in patterns::matches(name, text)? {
            let m = m.get(0).unwrap();
            found.push(lines.unknown(kind, m.as_str(), (m.start(), m.end())));
        }
    }
    let masked = Mask::new(text).blank("ADDRESS")?.blank("DOB")?;
    let mut names = Vec::new();
    // A name holds only letters, apostrophes, hyphens, commas and spaces, never a
    // placeholder's underscore and digits, so every name found is a candidate.
    for s in patterns::person_names(&masked.text)? {
        names.push(lines.unknown("name", &s.value, (masked.original[s.start], masked.original[s.end])));
    }
    names.sort_by(|a, b| (a.line, &a.value).cmp(&(b.line, &b.value)));
    let numeric = masked.blank("CARRIED_PLACEHOLDER")?;
    let ambiguous = Mask::new(text).blank("CARRIED_PLACEHOLDER")?;
    found.extend(number_unknowns(&numeric, &ambiguous, lines)?);
    found.extend(numbers_into_addresses(text, lines)?);
    found.extend(once_a_line(names));
    Ok(found)
}

fn input_placeholders(text: &str, redacted: &str, lines: &Lines) -> Result<Vec<Unknown>> {
    let input = patterns::matches("CARRIED_PLACEHOLDER", text)?;
    let carried: HashSet<_> = input.iter().map(|m| m.name("token").unwrap().as_str()).collect();
    if carried.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = BTreeMap::new();
    for m in patterns::matches("CARRIED_PLACEHOLDER", redacted)? {
        let t = m.name("token").unwrap();
        if !carried.contains(t.as_str()) {
            continue;
        }
        let u = lines.unknown("placeholder", t.as_str(), (t.start(), t.end()));
        found
            .entry((u.line, u.value.clone()))
            .and_modify(|first: &mut Unknown| first.spans.extend(u.spans.clone()))
            .or_insert(u);
    }
    let survived: HashSet<_> = found.keys().map(|(_, v)| v.clone()).collect();
    if survived.len() < carried.len() {
        let input_lines = Lines::new(text);
        for m in input {
            let t = m.name("token").unwrap();
            if survived.contains(t.as_str()) {
                continue;
            }
            let (line, _) = input_lines.locate(t.start());
            let context = lines.lines.get(line - 1).cloned().unwrap_or_default();
            let u = Unknown {
                kind: "placeholder".into(),
                value: t.as_str().into(),
                line,
                context,
                spans: Vec::new(),
            };
            found.entry((line, u.value.clone())).or_insert(u);
        }
    }
    Ok(found.into_values().collect())
}

/// Digits that pass an identifier check together, of which only some reached the
/// output: a match can be valid by chance across a wrap. The digits left are too few
/// for the sweep over `redacted` to read as a number, so the source must name them.
/// Money spellings count here as they do in the sweep. `kept` holds, for each byte of
/// `text`, whether it reached the output.
fn cut_numbers(text: &str, lines: &Lines, kept: &[bool]) -> Result<Vec<Unknown>> {
    if kept.iter().all(|byte| *byte) {
        return Ok(Vec::new());
    }
    let cut = split_identifiers(text, Some(kept), &mut ScanStats::default())?;
    if cut.is_empty() {
        return Ok(Vec::new());
    }
    let input_lines = Lines::new(text);
    Ok(patterns::merge(cut)
        .into_iter()
        .map(|(start, end)| {
            let (line, _) = input_lines.locate(start);
            Unknown {
                kind: "number".into(),
                value: text[start..end].into(),
                line,
                context: lines.lines.get(line - 1).cloned().unwrap_or_default(),
                spans: vec![(start, end)],
            }
        })
        .collect())
}

/// The source range that `start..end` of the output came from.
fn source_span(origin: &[Option<usize>], start: usize, end: usize) -> Option<(usize, usize)> {
    let mut bytes = origin[start..end].iter().flatten();
    let first = *bytes.next()?;
    Some((first, bytes.last().unwrap_or(&first) + 1))
}

pub struct Redaction {
    /// The input as redacted: CRLF line ends folded and NFC applied.
    pub source: String,
    pub text: String,
    pub counts: Counts,
    pub unknowns: Vec<Unknown>,
    pub(crate) residual_range: std::ops::Range<usize>,
    kept: Vec<bool>,
}

impl Redaction {
    /// Whether a byte of `start..end` of `source` reached the output outside every
    /// candidate. This is the coverage rule: replaced, or named where it stands.
    pub fn exposed(&self, start: usize, end: usize) -> bool {
        (start..end).any(|at| {
            self.kept[at]
                && !self
                    .unknowns
                    .iter()
                    .flat_map(|u| &u.spans)
                    .any(|span| span.0 <= at && at < span.1)
        })
    }
}

pub fn redact(text: &str, entries: &[Entity]) -> Result<Redaction> {
    redact_with_matchers(text, entries, None)
}

pub(crate) fn redact_with_matchers(
    text: &str,
    entries: &[Entity],
    matchers: Option<&[Option<fancy_regex::Regex>]>,
) -> Result<Redaction> {
    let text = pytext::nfc(&text.replace("\r\n", "\n"));
    crate::credentials::begin();
    let cred = crate::credentials::credentials_traced(&text);
    let cred_count = crate::credentials::take();
    let (first, mut counts) = structured(&cred.text)?;
    let (second, entities) = replace_entities(&first.text, entries, matchers)?;
    let origin: Vec<_> = second
        .origin
        .iter()
        .map(|at| at.and_then(|at| first.origin[at]).and_then(|at| cred.origin[at]))
        .collect();
    let mut kept = vec![false; text.len()];
    for at in origin.iter().flatten() {
        kept[*at] = true;
    }
    let redacted = second.text;
    let lines = Lines::new(&redacted);
    let mut unknowns = input_placeholders(&text, &redacted, &lines)?;
    let residual_start = unknowns.len();
    unknowns.extend(residual_with_lines(&redacted, &lines)?);
    let residual_end = unknowns.len();
    for u in &mut unknowns {
        u.spans = u.spans.iter().filter_map(|s| source_span(&origin, s.0, s.1)).collect();
    }
    unknowns.extend(cut_numbers(&text, &lines, &kept)?);
    // Entity kinds (client, person, staff, entity) are already one row each
    // and never among the scan's structured kinds.
    counts.extend(entities);
    if cred_count > 0 {
        counts.push(("credential".into(), cred_count));
    }
    Ok(Redaction {
        source: text,
        text: redacted,
        counts,
        unknowns,
        residual_range: residual_start..residual_end,
        kept,
    })
}
