// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Frozen evatt/patterns.py at snapshot efa253847e4ecdca5ae9b4abec045c0b16b6835c. Expressions originally copied
//! from au-tax-legislation-corpus/fadden/pii_patterns.py; preserve that provenance.
//! Internal regex priority is independent of the later span arbitration.

use crate::{pytext, regexes};
use fancy_regex::{Captures, Regex};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, OnceLock};

pub type Result<T> = std::result::Result<T, String>;

/// The backtrack budget every evatt regex runs under; exhausting it refuses the run.
pub const BACKTRACK_LIMIT: usize = 100_000_000;

type PatternTable = HashMap<&'static str, (&'static str, OnceLock<Regex>)>;

static COMPILED: LazyLock<PatternTable> = LazyLock::new(|| {
    // Labelled expressions have a constant number of qualifier/whole-markup
    // parses. Mandatory tokens separate whitespace runs, and terminal pins
    // consume whole emphasis runs. At most a constant number of alternatives
    // revisit each character at a label; captures hold at most eleven digits.
    // See DECISIONS.md for the grammar argument. EMAIL is a bounded scanner.
    regexes::PATTERNS
        .iter()
        .map(|&(name, expression)| (name, (expression, OnceLock::new())))
        .collect()
});

/// The look-behind each labelled expression opens with: no letter or digit before
/// the label.
const LABEL_BOUNDARY: &str = "(?<!@C0@)";

/// The labelled expressions without `LABEL_BOUNDARY`, for the hook, so a label
/// glued to the word or number before it (`2024tfn: 12345678`) is read.
static GLUED: LazyLock<PatternTable> = LazyLock::new(|| {
    regexes::PATTERNS
        .iter()
        .filter(|(name, _)| name.ends_with("_LABELLED"))
        .map(|&(name, expression)| {
            let glued = expression
                .strip_prefix(LABEL_BOUNDARY)
                .expect("a labelled expression opens with the boundary");
            (name, (glued, OnceLock::new()))
        })
        .collect()
});

fn compile(name: &str, expression: &str) -> Regex {
    fancy_regex::RegexBuilder::new(&regexes::expand(expression))
        .backtrack_limit(BACKTRACK_LIMIT)
        .build()
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn get(table: &'static PatternTable, name: &str) -> &'static Regex {
    let (expression, slot) = &table[name];
    slot.get_or_init(|| compile(name, expression))
}

pub fn pattern(name: &str) -> &'static Regex {
    get(&COMPILED, name)
}

pub fn runtime(error: fancy_regex::Error) -> String {
    format!("detector refused input: {error}")
}

pub fn matches<'a>(name: &str, text: &'a str) -> Result<Vec<Captures<'a, str>>> {
    checked_matches(pattern(name), text)
}

fn checked_matches<'a>(regex: &Regex, text: &'a str) -> Result<Vec<Captures<'a, str>>> {
    regex.captures_iter(text).map(|item| item.map_err(runtime)).collect()
}

pub fn search<'a>(name: &str, text: &'a str, pos: usize) -> Result<Option<Captures<'a, str>>> {
    // from_pos preserves the whole haystack for every lookbehind.
    pattern(name).captures_from_pos(text, pos).map_err(runtime)
}

pub fn has(name: &str, text: &str) -> Result<bool> {
    pattern(name).is_match(text).map_err(runtime)
}

pub fn full(name: &str, text: &str) -> Result<bool> {
    Ok(search(name, text, 0)?.is_some_and(|m| {
        let whole = m.get(0).unwrap();
        whole.start() == 0 && whole.end() == text.len()
    }))
}

pub fn digits(value: &str) -> String {
    value.chars().filter(|&c| pytext::is_digit(c as u32)).collect()
}

pub fn valid(kind: &str, digits: &str) -> Result<bool> {
    let expected = match kind {
        "abn" => 11,
        "medicare" => 10,
        "bsb" => 6,
        _ => 9,
    };
    if digits.is_ascii() {
        let bytes = digits.as_bytes();
        if bytes.len() != expected || !bytes.iter().all(u8::is_ascii_digit) {
            return Ok(false);
        }
        if kind == "bsb" {
            return Ok(true);
        }
        let mut values = [0i32; 11];
        for (slot, &b) in values.iter_mut().zip(bytes) {
            *slot = i32::from(b - b'0');
        }
        return Ok(check_digits(kind, &values[..expected]));
    }
    if digits.chars().count() != expected || !digits.chars().all(|c| pytext::is_digit(c as u32)) {
        return Ok(false);
    }
    if kind == "bsb" {
        return Ok(true);
    }
    let values: Vec<i32> = digits
        .chars()
        .map(|c| {
            pytext::decimal_value(c as u32)
                .map(|n| n as i32)
                .ok_or_else(|| "invalid literal for int() in identifier checksum".to_string())
        })
        .collect::<Result<_>>()?;
    Ok(check_digits(kind, &values))
}

fn check_digits(kind: &str, values: &[i32]) -> bool {
    // A card number starts 2 to 6, in any script's digits.
    if kind == "medicare" && !(2..=6).contains(&values[0]) {
        return false;
    }
    type Check = fn(i32, &[i32]) -> bool;
    let (weights, check): (&[i32], Check) = match kind {
        "tfn" => (&[1, 4, 3, 7, 5, 8, 6, 9, 10], |sum, _| sum % 11 == 0),
        "abn" => (&[10, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19], |sum, _| (sum - 10) % 89 == 0),
        "acn" => (&[8, 7, 6, 5, 4, 3, 2, 1], |sum, values| {
            (10 - sum % 10) % 10 == values[8]
        }),
        "medicare" => (&[1, 3, 7, 9, 1, 3, 7, 9], |sum, values| sum % 10 == values[8]),
        _ => return true,
    };
    let sum: i32 = values.iter().zip(weights).map(|(v, w)| v * w).sum();
    check(sum, values)
}

pub const STRUCTURED: &[(&str, &str)] = &[
    ("abn", "ABN_LABELLED"),
    ("medicare", "MEDICARE_LABELLED"),
    ("tfn", "TFN_LABELLED"),
    ("acn", "ACN_LABELLED"),
    ("bsb", "BSB_LABELLED"),
    ("abn", "ABN"),
    ("medicare", "MEDICARE"),
    ("tfn", "TFN_BARE"),
    ("acn", "ACN"),
    ("bsb", "BSB"),
    ("email", "EMAIL"),
    ("phone", "PHONE"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ambiguous {
    pub start: usize,
    pub digit_start: usize,
    pub end: usize,
    pub value: String,
}

const PROBE_NAMES: [&str; 8] = [
    "PROBE_0", "PROBE_1", "PROBE_2", "PROBE_3", "PROBE_4", "PROBE_5", "PROBE_6", "PROBE_7",
];
const PROBE_KINDS: [&str; 8] = ["abn", "medicare", "tfn", "acn", "abn", "medicare", "tfn", "acn"];
const PROBE_WINDOW_BUDGET: usize = 4096;
const LOOKBEHIND_PAD: usize = 4;

fn is_d_gap(ch: char) -> bool {
    matches!(ch, ',' | '-' | '.' | '\u{2010}'..='\u{2015}' | '\u{2212}') || pytext::is_space(ch as u32)
}

fn is_label_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic() || matches!(ch, '\u{0130}' | '\u{0131}' | '\u{017F}')
}

fn is_probe_label_prefix(ch: char) -> bool {
    is_label_letter(ch)
        || matches!(
            ch,
            '*' | '_' | '`' | '#' | '(' | ')' | ',' | '-' | '.' | '/' | ':' | ';' | '=' | '|' | '\u{2010}'
                ..='\u{2015}' | '\u{2212}'
        )
        || pytext::is_space(ch as u32)
}

fn is_probe_bare_char(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '-' | '/') || pytext::is_space(ch as u32) || pytext::is_decimal(ch as u32)
}

fn back_chars(text: &str, mut pos: usize, mut count: usize) -> usize {
    while count > 0 && pos > 0 {
        pos -= text[..pos].chars().next_back().unwrap().len_utf8();
        count -= 1;
    }
    pos
}

fn forward_chars(text: &str, mut pos: usize, mut count: usize) -> usize {
    while count > 0 && pos < text.len() {
        pos += text[pos..].chars().next().unwrap().len_utf8();
        count -= 1;
    }
    pos
}

fn expand_label_back(text: &str, marker: usize) -> Option<usize> {
    let mut pos = marker;
    let mut digits_left = 32usize;
    while pos > 0 && digits_left > 0 {
        let ch = text[..pos].chars().next_back().unwrap();
        if !is_d_gap(ch) && !pytext::is_decimal(ch as u32) {
            break;
        }
        pos -= ch.len_utf8();
        digits_left -= 1;
    }
    let (mut words, mut in_word) = (0usize, false);
    while pos > 0 {
        if marker - pos > PROBE_WINDOW_BUDGET {
            return None;
        }
        let ch = text[..pos].chars().next_back().unwrap();
        if !is_probe_label_prefix(ch) {
            break;
        }
        let letter = is_label_letter(ch);
        if letter && !in_word {
            words += 1;
            if words > 10 {
                break;
            }
        }
        in_word = letter;
        pos -= ch.len_utf8();
    }
    Some(pos)
}

fn expand_bare_back(text: &str, marker: usize) -> Option<usize> {
    let mut pos = marker;
    while pos > 0 {
        if marker - pos > PROBE_WINDOW_BUDGET {
            return None;
        }
        let ch = text[..pos].chars().next_back().unwrap();
        if !is_probe_bare_char(ch) {
            break;
        }
        pos -= ch.len_utf8();
    }
    Some(pos)
}

fn probe_windows(text: &str, markers: &[usize], labelled: bool) -> Option<Vec<(usize, usize)>> {
    let forward = if labelled { 32 } else { 21 };
    let mut windows = Vec::with_capacity(markers.len());
    for &marker in markers {
        let start = if labelled {
            expand_label_back(text, marker)?
        } else {
            expand_bare_back(text, marker)?
        };
        windows.push((start, forward_chars(text, marker, forward)));
    }
    Some(merge(windows))
}

fn scan_probe_window(
    regex: &Regex,
    text: &str,
    start: usize,
    end: usize,
    markers: &[usize],
    check_kind: Option<&str>,
    found: &mut BTreeMap<(usize, usize, usize), Ambiguous>,
) -> Result<()> {
    let slice_start = back_chars(text, start, LOOKBEHIND_PAD);
    let slice = &text[slice_start..end];
    let mut pos = start - slice_start;
    while let Some(m) = regex.captures_from_pos(slice, pos).map_err(runtime)? {
        let whole = m.get(0).unwrap();
        let d = m.get(1).unwrap();
        let (w_start, d_start, d_end) = (
            slice_start + whole.start(),
            slice_start + d.start(),
            slice_start + d.end(),
        );
        let nearest = markers.partition_point(|&s| s < d_start);
        if markers.get(nearest).is_some_and(|&s| s < d_end) {
            if let Some(kind) = check_kind
                && !valid(kind, &digits(d.as_str()))?
            {
                pos = whole.end();
                continue;
            }
            let key = (w_start, d_start, d_end);
            found.insert(
                key,
                Ambiguous {
                    start: key.0,
                    digit_start: key.1,
                    end: key.2,
                    value: d.as_str().into(),
                },
            );
        }
        pos = whole.end();
    }
    Ok(())
}

pub fn ambiguous(text: &str) -> Result<Vec<Ambiguous>> {
    // The complete marker index is built once, then queried by binary search.
    // Each identifier capture has <=11 digits and <=2 characters per gap.
    let markers: Vec<_> = matches("_LINE_LIST_MARKER", text)?
        .iter()
        .map(|m| m.get(0).unwrap().start())
        .collect();
    if markers.is_empty() {
        return Ok(Vec::new());
    }
    let label_windows = probe_windows(text, &markers, true);
    let bare_windows = probe_windows(text, &markers, false);
    let whole = [(0, text.len())];
    let mut found = BTreeMap::new();
    for (i, (name, kind)) in PROBE_NAMES.iter().zip(PROBE_KINDS).enumerate() {
        let regex = pattern(name);
        let windows = if i < 4 {
            label_windows.as_deref().unwrap_or(&whole)
        } else {
            bare_windows.as_deref().unwrap_or(&whole)
        };
        let check_kind = (i >= 4).then_some(kind);
        for &(start, end) in windows {
            scan_probe_window(regex, text, start, end, &markers, check_kind, &mut found)?;
        }
    }
    let mut values: Vec<_> = found.into_values().collect();
    values.sort_by_key(|a| (a.start, a.end));
    Ok(values)
}

pub fn merge(mut intervals: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    intervals.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

pub fn intersects(intervals: &[(usize, usize)], start: usize, end: usize) -> bool {
    let index = intervals.partition_point(|&(s, _)| s < end);
    index > 0 && intervals[index - 1].1 > start
}

pub fn structured_spans(text: &str) -> Result<Vec<Span>> {
    structured_and_ambiguous(text).map(|(spans, _)| spans)
}

/// The labelled spans of `kinds` alone, so a longer span of another kind, such as
/// an email address around a TFN, cannot hide one of them, with the wrapped identifiers.
/// A label glued to the word or number before it counts.
pub fn labelled_and_ambiguous_of(text: &str, kinds: &[&str]) -> Result<(Vec<Span>, Vec<Ambiguous>)> {
    scan(text, &GLUED, |kind, name| {
        kinds.contains(&kind) && name.ends_with("_LABELLED")
    })
}

/// Return the structured and wrapped identifiers from the same scan.
pub fn structured_and_ambiguous(text: &str) -> Result<(Vec<Span>, Vec<Ambiguous>)> {
    scan(text, &COMPILED, |_, _| true)
}

fn scan(
    text: &str,
    compiled: &'static PatternTable,
    keep: impl Fn(&str, &str) -> bool,
) -> Result<(Vec<Span>, Vec<Ambiguous>)> {
    let ambiguous = ambiguous(text)?;
    let protected = merge(ambiguous.iter().map(|a| (a.start, a.end)).collect());
    let mut found = Vec::new();
    for (priority, &(kind, name)) in STRUCTURED.iter().enumerate() {
        if !keep(kind, name) {
            continue;
        }
        if kind == "email" {
            for span in crate::email::spans(text) {
                if !intersects(&protected, span.start, span.end) {
                    found.push((span.start, span.end, kind, priority));
                }
            }
            continue;
        }
        for m in checked_matches(get(compiled, name), text)? {
            let group = usize::from(m.len() > 1);
            let d = m.get(group).unwrap();
            if (5..10).contains(&priority) && !valid(kind, &digits(d.as_str()))? {
                continue;
            }
            let end = if kind == "medicare" {
                m.name("reference").map_or(d.end(), |r| r.end())
            } else {
                d.end()
            };
            if intersects(&protected, d.start(), end) {
                continue;
            }
            found.push((d.start(), end, kind, priority));
        }
    }
    found.sort_by_key(|&(s, e, _, p)| (s, std::cmp::Reverse(e - s), p));
    let mut taken = Vec::new();
    let mut consumed = 0;
    for (start, end, kind, _) in found {
        if end <= consumed {
            continue;
        }
        let start = start.max(consumed);
        taken.push(Span {
            start,
            end,
            kind: kind.into(),
            value: text[start..end].into(),
        });
        consumed = end;
    }
    Ok((taken, ambiguous))
}

pub fn statutory(value: &str) -> Result<bool> {
    if has("STATUTORY", value)? {
        return Ok(true);
    }
    let uppercase = |t: &str| t.len() > 1 && t.chars().all(|c| pytext::is_upper(c as u32));
    let mut all_caps = false;
    let mut cursor = 0;
    for m in matches("_STATUTORY_SPLIT", value)? {
        let m = m.get(0).unwrap();
        all_caps |= uppercase(&value[cursor..m.start()]);
        cursor = m.end();
    }
    all_caps |= uppercase(&value[cursor..]);
    Ok(all_caps && has("_STATUTORY_CI", value)?)
}

/// Searches retain lookbehind context; rejected windows resume at token two.
/// Tokens have fixed maximum length; the number of windows per start is <=2.
/// Whitespace can be revisited by only a bounded number of adjacent tokens.
pub fn person_names(text: &str) -> Result<Vec<Span>> {
    scan_names(text, |_, _, _, _| {})
}

#[cfg(feature = "probe")]
pub fn name_attempts(text: &str) -> Result<Vec<(usize, usize, bool, usize)>> {
    let mut attempts = Vec::new();
    scan_names(text, |start, end, rejected, next| {
        attempts.push((start, end, rejected, next))
    })?;
    Ok(attempts)
}

fn scan_names(text: &str, mut visit: impl FnMut(usize, usize, bool, usize)) -> Result<Vec<Span>> {
    let mut found = Vec::new();
    let mut pos = 0;
    while let Some(m) = search("NAME", text, pos)? {
        let whole = m.get(0).unwrap();
        let candidate = whole.as_str();
        if !statutory(candidate)? {
            found.push(Span {
                start: whole.start(),
                end: whole.end(),
                kind: "name".into(),
                value: candidate.into(),
            });
            pos = whole.end();
            visit(whole.start(), whole.end(), false, pos);
            continue;
        }
        let tokens: Vec<_> = matches("_NAME_TOKEN", candidate)?
            .iter()
            .map(|m| {
                let t = m.get(0).unwrap();
                (t.start(), t.end())
            })
            .collect();
        let mut kept = false;
        if tokens.len() == 3 {
            for pair in tokens.windows(2) {
                let (start, end) = (pair[0].0, pair[1].1);
                if !statutory(&candidate[start..end])? {
                    found.push(Span {
                        start: whole.start() + start,
                        end: whole.start() + end,
                        kind: "name".into(),
                        value: candidate[start..end].into(),
                    });
                    kept = true;
                }
            }
        }
        pos = if kept { whole.end() } else { whole.start() + tokens[1].0 };
        visit(whole.start(), whole.end(), true, pos);
    }
    Ok(found)
}

pub fn value_parts(value: &str) -> Result<Vec<String>> {
    let value = pytext::nfc(value);
    let mut parts = Vec::new();
    let mut cursor = 0;
    for m in matches("_JOIN_SPLIT", &value)? {
        let m = m.get(0).unwrap();
        if m.start() > cursor {
            parts.push(value[cursor..m.start()].into());
        }
        cursor = m.end();
    }
    if cursor < value.len() {
        parts.push(value[cursor..].into());
    }
    Ok(parts)
}

fn literal(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            let members = pytext::ignorecase(ch as u32);
            if members.is_empty() {
                format!("\\x{{{:X}}}", ch as u32)
            } else {
                format!(
                    "[{}]",
                    members.iter().map(|cp| format!("\\x{{{cp:X}}}")).collect::<String>()
                )
            }
        })
        .collect()
}

pub fn value_pattern(value: &str) -> Result<Regex> {
    static CACHE: LazyLock<std::sync::Mutex<HashMap<String, Regex>>> =
        LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
    let mut cache = CACHE.lock().map_err(|_| "detector cache is unavailable".to_string())?;
    if let Some(regex) = cache.get(value) {
        return Ok(regex.clone());
    }
    let regex = compile_value(value)?;
    cache.insert(value.into(), regex.clone());
    Ok(regex)
}

fn compile_value(value: &str) -> Result<Regex> {
    let parts = value_parts(value)?;
    if parts.is_empty() {
        return Err("entity value has no token to match".into());
    }
    let mut body = literal(&parts[0]);
    for (i, part) in parts[1..].iter().enumerate() {
        // Atomic join: a token beginning '<br' cannot backtrack into a joiner.
        // Alternatives own different first characters; newline/BR owns its
        // following spaces. Runs are consumed whole, once per token boundary.
        body.push_str(&format!("(?P<j{i}>(?>{}+)){}", regexes::JOIN_ATOM, literal(part)));
    }
    let word = regexes::WORD;
    fancy_regex::RegexBuilder::new(&format!(
        "(?P<open>(?<![{word}*])[*_]*|(?<=\\*)_*){body}(?P<close>[*_]*)(?!{word})"
    ))
    .backtrack_limit(BACKTRACK_LIMIT)
    .build()
    .map_err(runtime)
}

pub fn fold(value: &str) -> Result<String> {
    let text = value_parts(value)?.join(" ").replace(['İ', 'ı'], "i");
    Ok(pytext::casefold(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separator_only_values_cannot_compile_into_entity_matchers() {
        for value in ["", " \t\r\n", "<br>", " \n<br/>\t"] {
            assert_eq!(value_pattern(value).unwrap_err(), "entity value has no token to match");
        }
    }

    #[test]
    fn backtrack_exhaustion_propagates_instead_of_becoming_no_match() {
        let regex = fancy_regex::RegexBuilder::new(r"(?=a)(a+)+$")
            .backtrack_limit(10)
            .build()
            .unwrap();
        let result = checked_matches(&regex, "aaaaaaaaaaaaaaaaaaaaX");
        let error = result.unwrap_err();
        assert!(error.starts_with("detector refused input:"));
        assert!(error.contains("backtrack"));
    }

    #[test]
    fn a_medicare_number_starts_2_to_6_in_any_script() {
        let full_width = "\u{ff12}\u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff10}\u{ff11}";
        assert!(valid("medicare", full_width).unwrap());
        assert!(!valid("medicare", "1123456701").unwrap());
    }

    #[test]
    fn a_digit_with_no_decimal_value_fails_the_check_as_int_does() {
        // '²' is a digit to str.isdigit, but int() refuses it.
        assert_eq!(
            valid("tfn", "12345678\u{b2}").unwrap_err(),
            "invalid literal for int() in identifier checksum"
        );
    }

    #[test]
    #[should_panic(expected = "synthetic: ")]
    fn a_pattern_that_does_not_compile_names_itself() {
        let _ = compile("synthetic", "(");
    }

    #[test]
    fn an_email_crossing_a_wrapped_identifier_is_left_to_the_identifier() {
        let text = "x@y.TFN: 12345678\n1. Next item";
        assert!(!ambiguous(text).unwrap().is_empty());
        assert!(structured_spans(text).unwrap().iter().all(|s| s.kind != "email"));
    }

    #[test]
    fn kinds_without_a_checksum_accept_any_digits_of_the_default_length() {
        assert_eq!(valid("passport", "000000000"), Ok(true));
        assert_eq!(valid("passport", "00000000"), Ok(false));
    }

    #[test]
    fn expand_matches_sequential_fold_for_all_patterns_and_edge_cases() {
        let fold_expand = |expr: &str| {
            regexes::CLASSES
                .iter()
                .fold(expr.to_string(), |text, &(key, class)| text.replace(key, class))
        };
        for &(name, expr) in regexes::PATTERNS {
            assert_eq!(regexes::expand(expr), fold_expand(expr), "{name}");
        }
        for edge in [
            "plain",
            "@C0@",
            "@C65@",
            "@C66@",
            "@C00@",
            "@C0@C1@",
            "@Cx",
            "@C9999999999999999999999999@",
        ] {
            assert_eq!(regexes::expand(edge), fold_expand(edge), "{edge}");
        }
    }

    #[test]
    fn valid_ascii_fast_path_covers_all_kinds_and_rejections() {
        let bsb = ["062", "000"].concat();
        let tfn_ok = ["12345", "6782"].concat();
        let tfn_bad = ["12345", "6789"].concat();
        let abn_ok = ["51824", "753556"].concat();
        let abn_bad = ["51824", "753557"].concat();
        assert_eq!(valid("bsb", &bsb), Ok(true));
        assert_eq!(valid("bsb", &["062", "00a"].concat()), Ok(false));
        assert_eq!(valid("bsb", &["062", "00"].concat()), Ok(false));
        assert_eq!(valid("tfn", &tfn_ok), Ok(true));
        assert_eq!(valid("tfn", &tfn_bad), Ok(false));
        assert_eq!(valid("abn", &abn_ok), Ok(true));
        assert_eq!(valid("abn", &abn_bad), Ok(false));
        assert_eq!(valid("acn", "004085616"), Ok(true));
        assert_eq!(valid("acn", "004085617"), Ok(false));
        assert_eq!(valid("medicare", &["21234", "56701"].concat()), Ok(true));
        assert_eq!(valid("medicare", &["11234", "56701"].concat()), Ok(false));
        assert_eq!(valid("medicare", &["21234", "56711"].concat()), Ok(false));
        assert_eq!(
            valid("bsb", "\u{ff10}\u{ff16}\u{ff12}\u{ff10}\u{ff10}\u{ff10}"),
            Ok(true)
        );
    }

    fn reference_ambiguous(text: &str) -> Result<Vec<Ambiguous>> {
        let markers: Vec<_> = matches("_LINE_LIST_MARKER", text)?
            .iter()
            .map(|m| m.get(0).unwrap().start())
            .collect();
        if markers.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = BTreeMap::new();
        for (i, (name, kind)) in PROBE_NAMES.iter().zip(PROBE_KINDS).enumerate() {
            for m in matches(name, text)? {
                let d = m.get(1).unwrap();
                let nearest = markers.partition_point(|&s| s < d.start());
                if markers.get(nearest).is_none_or(|&s| s >= d.end()) {
                    continue;
                }
                if i >= 4 && !valid(kind, &digits(d.as_str()))? {
                    continue;
                }
                let key = (m.get(0).unwrap().start(), d.start(), d.end());
                found.insert(
                    key,
                    Ambiguous {
                        start: key.0,
                        digit_start: key.1,
                        end: key.2,
                        value: d.as_str().into(),
                    },
                );
            }
        }
        let mut values: Vec<_> = found.into_values().collect();
        values.sort_by_key(|a| (a.start, a.end));
        Ok(values)
    }

    #[test]
    fn ambiguous_windowed_matches_full_doc_scan() {
        let lbl = "TFN";
        let t9 = ["12345", "6782"].concat();
        let t8 = ["1234", "5678"].concat();
        let t8b = ["12345", "6789"].concat();
        let long_spaces = " ".repeat(PROBE_WINDOW_BUDGET + 16);
        let long_prose = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu ";
        let long_bare_chain = "11 222 333 444 ".repeat(4) + "51 824 753 55\n6. Item";
        let cases = [
            format!("No markers here {lbl}: {t9}"),
            format!("{long_prose}{lbl}: {t8}\n1. Next"),
            format!("{lbl}:{long_spaces}{t8}\n1. Next"),
            format!("x9{lbl}: {t8}\n1. Next"),
            "ABN: 1122233344\n1. Next\nMedicare: 212345670\n1 1\n2. End".to_string(),
            "ACN number: 00408561\n6. Next".to_string(),
            format!("{t8}\n2. Next\n99999999\n1. Ignored"),
            format!("{}{t8}\n2. Next", " ".repeat(PROBE_WINDOW_BUDGET + 16)),
            long_bare_chain,
            "Medicare: 212345670\n1. Next".to_string(),
            "Note 123 456 78\n2. Item and 51 824 753 55\n6. Done".to_string(),
            format!("11111111\n1. Item\n{t8}\n9. Item"),
            format!("{lbl}: {t8} {t8b}\n1. Next"),
        ];
        for case in &cases {
            assert_eq!(ambiguous(case), reference_ambiguous(case), "{case:?}");
        }
        // Check lookbehind boundary on bare probe right after a non-matching char.
        assert_eq!(
            ambiguous("1,123 456 78\n2. Next"),
            reference_ambiguous("1,123 456 78\n2. Next")
        );
    }
}
