// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! evatt/redact.py, preserving code-point masks and the two line conventions.
use crate::{
    entities::{self, Entity},
    patterns::{self, Result, Span},
    pytext,
};
use fancy_regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry};
use std::sync::LazyLock;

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
fn gap(text: &str) -> Result<Gap> {
    if text.chars().count() <= 2 && text.chars().all(|c| NUMBER_SEPARATORS.contains(c)) {
        return Ok(Gap::Token);
    }
    if text.chars().any(|c| c.is_alphanumeric() || c == '#') {
        return Ok(Gap::Break);
    }
    if !text.contains('\n') {
        return Ok(Gap::Split);
    }
    let marks: String = text
        .chars()
        .filter(|c| !('\u{2010}'..='\u{2015}').contains(c) && !['-', '\u{2212}', '\u{ad}', MARKUP_BLANK].contains(c))
        .collect();
    let one_line = marks.matches('\n').count() <= 1;
    Ok(if one_line && patterns::full("_JOIN_SPLIT", &marks)? {
        Gap::Wrap
    } else {
        Gap::Break
    })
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

fn passes_identifier_check(digits: &str) -> Result<bool> {
    Ok(checked_kind(digits)?.is_some())
}

/// The first identifier kind whose check `digits` passes, in the bare scan's order.
pub fn checked_kind(digits: &str) -> Result<Option<&'static str>> {
    for kind in ["abn", "medicare", "tfn", "acn"] {
        if patterns::valid(kind, digits)? {
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// What `decode_escapes` pads a decoded escape with, so offsets hold. A gap ignores it.
const ESCAPE_PAD: char = '\u{1}';

/// An amount: 1 to 3 digits then comma groups of exactly 3, with any decimals
/// (`5,928,990`, `1,450.00`), or digits, a point and more digits (`450.00`).
/// Group 1 or 2 is its leading digits.
static AMOUNT: LazyLock<Regex> =
    LazyLock::new(|| bounded(r"(?<![\d.])(?:(\d{1,3})(?:,\d{3})+(?:\.\d+)?|((?>\d+))\.\d+)(?!\d|\.\d)"));

/// `expression` compiled with the backtracking limit every detector pattern has,
/// as one search can cross a whole tool result.
fn bounded(expression: &str) -> Regex {
    fancy_regex::RegexBuilder::new(expression)
        .backtrack_limit(patterns::BACKTRACK_LIMIT)
        .build()
        .expect("valid sweep regex")
}

/// Digits ending in an identifier's usual grouping, then a separator: the head of
/// a TFN or ACN (3 3), an ABN (2 3 3) or a Medicare number (4 5) whose last group
/// an amount's leading digits complete, as in `123 456 782,450.00`.
static IDENTIFIER_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    let gap = r"[\t \-\u{a0}\u{2000}-\u{200a}\u{202f}\u{2010}-\u{2015}\u{2212}]";
    bounded(&format!(
        r"(?<!\d)(\d{{3}}{gap}\d{{3}}|\d{{2}}{gap}\d{{3}}{gap}\d{{3}}|\d{{4}}{gap}\d{{5}}){gap}$"
    ))
});

/// `text` with each JSON escape for a character that is not a letter or a digit
/// (`\n`, `\r`, `\t`, `\u00a0`) written as that character and padded with
/// `ESCAPE_PAD`, so offsets hold and a number escaped across a line break joins.
fn decode_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let decoded = match tail.as_bytes().get(1) {
            Some(b'n') => Some(('\n', 2)),
            Some(b'r') => Some(('\r', 2)),
            Some(b't') => Some(('\t', 2)),
            Some(b'u') => tail
                .get(2..6)
                .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|hex| char::from_u32(u32::from_str_radix(hex, 16).ok()?))
                .filter(|c| !c.is_alphanumeric())
                .map(|c| (c, 6)),
            _ => None,
        };
        let (ch, length) = decoded.unwrap_or(('\\', 1));
        out.push(ch);
        out.extend(std::iter::repeat_n(ESCAPE_PAD, length - ch.len_utf8()));
        rest = &tail[length..];
    }
    out.push_str(rest);
    out
}

/// Reads the amounts and dates in `view`, which no identifier window may cut or
/// join, and writes `#` over each. An identifier found on the way is pushed: an
/// amount whose ungrouped whole part passes a check (`123456782.15`) whole, and an
/// identifier in its usual grouping that an amount's leading digits complete.
fn blank_amounts_and_dates(view: &mut String, found: &mut Vec<(usize, usize, &'static str)>) -> Result<()> {
    let mut blank = Vec::new();
    for m in AMOUNT.captures_iter(view) {
        let m = m.map_err(patterns::runtime)?;
        let whole = m.get(0).unwrap();
        let lead = m.get(1).or_else(|| m.get(2)).unwrap();
        if let Some(whole_part) = m.get(2)
            && let Some(kind) = checked_kind(whole_part.as_str())?
        {
            found.push((whole.start(), whole.end(), kind));
        }
        let from = view.floor_char_boundary(whole.start().saturating_sub(40));
        let head = IDENTIFIER_HEAD
            .captures(&view[from..whole.start()])
            .map_err(patterns::runtime)?
            .map(|h| h.get(1).unwrap())
            .filter(|h| {
                // The head starts the identifier: no digit before it, past spaces
                // or one point or comma.
                let before = view[..from + h.start()].trim_end();
                let before = before.strip_suffix(['.', ',']).unwrap_or(before);
                !before.chars().next_back().is_some_and(|c| pytext::is_decimal(c as u32))
            });
        let mut start = whole.start();
        if let Some(head) = head {
            let joined = patterns::digits(head.as_str()) + lead.as_str();
            let widths = (joined.chars().count(), lead.as_str().chars().count());
            let shaped = matches!(widths, (9 | 11, 3) | (10, 1));
            if shaped && let Some(kind) = checked_kind(&joined)? {
                found.push((from + head.start(), lead.end(), kind));
                start = lead.end();
            }
        }
        blank.push((start, whole.end()));
    }
    for m in patterns::matches("_DATE_LEAD", view)? {
        let whole = m.get(0).unwrap();
        let (y, mo, d) = if m.get(1).is_some() { (1, 2, 3) } else { (6, 5, 4) };
        let get = |i| decimal_int(m.get(i).unwrap().as_str());
        let after_digit = view[..whole.start()]
            .chars()
            .next_back()
            .is_some_and(|c| pytext::is_decimal(c as u32));
        if !after_digit && entities::date_valid(get(y), get(mo), get(d)) {
            blank.push((whole.start(), whole.end()));
        }
    }
    let mut bytes = std::mem::take(view).into_bytes();
    for (start, end) in blank {
        bytes[start..end].fill(b'#');
    }
    *view = String::from_utf8(bytes).expect("whole characters were blanked");
    Ok(())
}

/// Whether a 9-digit window of `digits` that starts or ends inside a group passes
/// the TFN check, or such an 11-digit window the ABN check: a number holding one,
/// such as an ATO payment reference number, which embeds the file number.
fn embeds_identifier(digits: &[char], bounds: &BTreeSet<usize>) -> Result<bool> {
    for (width, kind) in [(9, "tfn"), (11, "abn")] {
        for (start, window) in digits.windows(width).enumerate() {
            let whole = bounds.contains(&start) && bounds.contains(&(start + width));
            if !whole && patterns::valid(kind, &window.iter().collect::<String>())? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The identifiers the hook's sweep finds, as byte spans with their kind. Amounts
/// and dates are read first and never cut or joined. Of the digit groups left:
/// each run of whole groups that a gap without a letter or a digit joins and that
/// passes a check; each number (groups joined by up to 2 spaces, hyphens, dashes,
/// dots or slashes) of 8 or more digits beside an identifier's label, whole; and
/// each number of 10 or more digits holding a TFN or ABN that starts or ends
/// inside a group, whole, as `number`.
pub fn identifiers_in_numbers(text: &str) -> Result<Vec<(usize, usize, &'static str)>> {
    let mut found = Vec::new();
    let mut view = decode_escapes(&without_markup(text, &mut ScanStats::default()));
    blank_amounts_and_dates(&mut view, &mut found)?;
    let groups = digit_runs(&view);
    let gaps = groups
        .windows(2)
        .map(|pair| {
            let between = view[pair[0].1..pair[1].0].replace(ESCAPE_PAD, "");
            Ok((gap(&between)?, between.contains(',')))
        })
        .collect::<Result<Vec<_>>>()?;
    for first in 0..groups.len() {
        let mut digits = String::new();
        for last in first..groups.len() {
            if last > first && gaps[last - 1].0 == Gap::Break {
                break;
            }
            digits.push_str(&view[groups[last].0..groups[last].1]);
            if digits.chars().count() > 11 {
                break;
            }
            if let Some(kind) = checked_kind(&digits)? {
                found.push((groups[first].0, groups[last].1, kind));
            }
        }
    }
    let mut first = 0;
    while first < groups.len() {
        let mut last = first;
        while last < gaps.len() && gaps[last] == (Gap::Token, false) {
            last += 1;
        }
        let span = (groups[first].0, groups[last].1);
        let mut digits = Vec::new();
        let mut bounds = BTreeSet::from([0]);
        for group in &groups[first..=last] {
            digits.extend(view[group.0..group.1].chars());
            bounds.insert(digits.len());
        }
        let value: String = digits.iter().collect();
        if digits.len() >= 8 && near_label(&view, span) {
            found.push((span.0, span.1, checked_kind(&value)?.unwrap_or("number")));
        } else if digits.len() >= 10 && embeds_identifier(&digits, &bounds)? {
            found.push((span.0, span.1, "number"));
        }
        first = last + 1;
    }
    Ok(found)
}

/// Whether `text` holds an identifier's label as whole words, in any case.
fn names_identifier(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    IDENTIFIER_LABELS.iter().any(|label| {
        text.match_indices(label).any(|(at, _)| {
            !text[..at].chars().next_back().is_some_and(char::is_alphanumeric)
                && !text[at + label.len()..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
        })
    })
}

/// Whether a label sits near `span` on its own line.
fn near_label(text: &str, span: (usize, usize)) -> bool {
    let from = text.floor_char_boundary(span.0.saturating_sub(LABEL_REACH));
    let to = text.ceil_char_boundary(span.1 + LABEL_REACH);
    let before = text[from..span.0].rsplit('\n').next().unwrap_or_default();
    let after = text[span.1..to].split('\n').next().unwrap_or_default();
    // Markup can sit between a label's words or inside a word: `T<b>F</b>N`.
    [before, after].iter().any(|side| {
        let spaced = side.replace(MARKUP_BLANK, " ");
        let words: Vec<_> = spaced.split_whitespace().collect();
        names_identifier(&words.join(" ")) || names_identifier(&side.replace(MARKUP_BLANK, ""))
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
                if passes_identifier_check(&joined)? && (!crossed.contains(&Gap::Money) || near_label(text, span)) {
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
            let plain = gap(between)?;
            Ok(if (money[0] || money[1]) && !inside && plain != Gap::Break {
                Gap::Money
            } else {
                plain
            })
        })
        .collect::<Result<Vec<_>>>()?;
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
        if patterns::full("_AMOUNT", value)? && !passes_identifier_check(&digits)? {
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

fn entity_matches(text: &str, entries: &[Entity]) -> Result<Vec<EntityMatch>> {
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
        for m in entities::matcher(entity)?.captures_iter(text) {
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

fn replace_entities(text: &str, entries: &[Entity]) -> Result<(Traced, Counts)> {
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
    for m in entity_matches(text, entries)? {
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
        let holds_identifier = patterns::intersects(&windows, s.start, s.end) || passes_identifier_check(&digits)?;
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
    for s in patterns::person_names(&masked.text)? {
        if !patterns::has("PLACEHOLDER", &s.value)? {
            names.push(lines.unknown("name", &s.value, (masked.original[s.start], masked.original[s.end])));
        }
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
    let text = pytext::nfc(&text.replace("\r\n", "\n"));
    let (first, mut counts) = structured(&text)?;
    let (second, entities) = replace_entities(&first.text, entries)?;
    let origin: Vec<_> = second
        .origin
        .iter()
        .map(|at| at.and_then(|at| first.origin[at]))
        .collect();
    let mut kept = vec![false; text.len()];
    for at in origin.iter().flatten() {
        kept[*at] = true;
    }
    let redacted = second.text;
    let lines = Lines::new(&redacted);
    let mut unknowns = input_placeholders(&text, &redacted, &lines)?;
    unknowns.extend(residual_with_lines(&redacted, &lines)?);
    for u in &mut unknowns {
        u.spans = u.spans.iter().filter_map(|s| source_span(&origin, s.0, s.1)).collect();
    }
    unknowns.extend(cut_numbers(&text, &lines, &kept)?);
    for (kind, n) in entities {
        let at = counts.iter().position(|(k, _)| k == &kind).unwrap_or(counts.len());
        if at == counts.len() {
            counts.push((kind, 0));
        }
        counts[at].1 += n;
    }
    Ok(Redaction {
        source: text,
        text: redacted,
        counts,
        unknowns,
        kept,
    })
}
