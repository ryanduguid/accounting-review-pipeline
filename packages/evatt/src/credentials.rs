// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! One-way credential-shaped value redaction for `evatt`, separate from its
//! reversible PII pseudonymisation and entity/session maps.
//!
//! Replaced values become `[REDACTED credential 1]`, `[REDACTED credential 2]`,
//! and so on, and are never stored in any entity map, restoration manifest or
//! `hook::SessionMap`. Detection is pattern-based for recognised
//! credential-shaped values, not a universal secret detector.
//!
//! Replaced: the value after a secret's key name and `=` or `:` (quoted, or up
//! to the next key, `;`, `,`, `&` or the line's end), the word after its name
//! and a space, `is`, `was` or a dash when typed as one, a word after `Bearer`, a
//! URL's password, an AWS access key id, a JWT, a provider-prefixed token, 32
//! or more hexadecimal digits that mix digits and letters, and 32 or more
//! letters and digits that switch case or between letter and digit often
//! enough to be random. A word is tested piece by piece between `/`, `=` and
//! `.`, so a path or a link keeps its readable parts; a base64 word with a `/`
//! is also tested whole. GUIDs, invoice numbers,
//! BSBs, ABNs, account numbers and hyphenated references stay as written.
//!
//! Key names are matched after percent-decoding, by the words in
//! [`SECRET_WORDS`]. Quotes and `://` may be backslash-escaped, any Unicode
//! space may stand for a space, and a value may follow on the next line after
//! `\`, a YAML `|` or `>`, or `Authorization: Bearer` or `Basic`.
//!
//! Each scan moves forward, and a value after `pass` that an earlier scan
//! found digit-free is not scanned again, so the cost is linear in the text.
//!
//! Each distinct value gets its own numbered marker, `[REDACTED credential 1]`
//! onwards, so 2 different identifiers never merge into one. Marker text that
//! the input already holds is marked as quoted, so it never equals one.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

/// The start of every marker; the value's number and `]` follow.
pub const MARKER: &str = "[REDACTED credential ";

thread_local! {
    static REDACTED: Cell<usize> = const { Cell::new(0) };
    static NUMBERS: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

#[cfg(test)]
thread_local! {
    static SCANNED: Cell<usize> = const { Cell::new(0) };
}

/// Counts the bytes a value scan reads, so a test can hold the cost linear.
#[cfg(test)]
fn scanned(bytes: usize) {
    SCANNED.with(|count| count.set(count.get() + bytes));
}

#[cfg(not(test))]
const fn scanned(_: usize) {}

/// Replacements made on this thread since the last call; resets the count. A
/// value read twice is counted twice.
pub fn take() -> usize {
    REDACTED.with(|count| count.replace(0))
}

/// Starts a run: resets the count and numbers the next value 1.
pub fn begin() {
    take();
    NUMBERS.with(|numbers| numbers.borrow_mut().clear());
}

/// Whether `text` is exactly one marker.
pub fn is_marker(text: &str) -> bool {
    text.strip_prefix(MARKER)
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// The marker for `secret`, numbered by its first appearance in the run.
fn marker(secret: &str) -> String {
    REDACTED.with(|count| count.set(count.get() + 1));
    NUMBERS.with(|numbers| {
        let mut numbers = numbers.borrow_mut();
        let next = numbers.len() + 1;
        let number = *numbers.entry(secret.to_owned()).or_insert(next);
        format!("{MARKER}{number}]")
    })
}

/// Words that make a key name a secret's, compared without case, `_` or `-`,
/// with or without a plural `s`. A name matches when it ends in one
/// (`PGPASSWORD`, `secretAccessKey`), or its last 3 words do with the single
/// spaces between them removed (`Xero API key`), or it holds one as a part
/// between `_`, `-` and camel-case changes (`DBPassword`, `aws_secret_key_id`).
const SECRET_WORDS: [&str; 21] = [
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "passcode",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "accountkey",
    "credential",
    "auth",
    "authorization",
    "signature",
    "sig",
    "cookie",
    "session",
    "sessionid",
    "csrf",
];

/// Words that make a key name a secret's only as its whole last part, as
/// they also end ordinary words (`spin`, `bypass`, `GoogleAccessId`):
/// `card PIN`, `ATO portal PW`, `pass`, `sid`.
const SHORT_WORDS: [&str; 4] = ["pw", "pin", "pass", "sid"];

/// Prefixes that providers put on their tokens.
const PREFIXES: [&str; 16] = [
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "xapp-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "sk_live_",
    "rk_live_",
    "AIza",
];

/// What marker text already in the input becomes, so it never equals a marker
/// this run issues.
const QUOTED: &str = "[quoted REDACTED credential ";

/// Text built from a source, with the source byte offset of each copied byte.
#[derive(Default)]
pub(crate) struct Traced {
    pub(crate) text: String,
    pub(crate) origin: Vec<Option<usize>>,
}

impl Traced {
    fn with_capacity(bytes: usize) -> Self {
        Self {
            text: String::with_capacity(bytes),
            origin: Vec::with_capacity(bytes),
        }
    }

    fn copy(&mut self, source: &str, start: usize, end: usize) {
        self.text.push_str(&source[start..end]);
        self.origin.extend((start..end).map(Some));
    }

    fn insert(&mut self, text: &str) {
        self.text.push_str(text);
        self.origin.resize(self.text.len(), None);
    }
}

fn compose(first: &[Option<usize>], mut second: Traced) -> Traced {
    for at in &mut second.origin {
        *at = at.and_then(|pos| first[pos]);
    }
    second
}

fn quote_markers(text: &str) -> Traced {
    let mut out = Traced::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find(MARKER) {
        let at = cursor + offset;
        out.copy(text, cursor, at);
        out.insert(QUOTED);
        cursor = at + MARKER.len();
    }
    out.copy(text, cursor, text.len());
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntropyMode {
    All,
    ExplicitOnly,
    SkipPathSegments,
}

impl EntropyMode {
    fn include_entropy(self, gap: &str, core: &str, after: &str) -> bool {
        match self {
            Self::All => true,
            Self::ExplicitOnly => false,
            Self::SkipPathSegments => !is_fs_path_word(gap, core, after),
        }
    }
}

fn credentials_traced_mode(text: &str, mode: EntropyMode) -> Traced {
    let s0 = quote_markers(text);
    let s1 = compose(&s0.origin, pem_keys(&s0.text));
    let s2 = compose(&s1.origin, url_passwords(&s1.text));
    let s3 = compose(&s2.origin, keyed(&s2.text));
    compose(&s3.origin, words(&s3.text, mode))
}

/// `text` with each URL password, keyed secret and credential-shaped word
/// replaced by its marker, preserving original byte offsets for unmodified text.
pub(crate) fn credentials_traced(text: &str) -> Traced {
    credentials_traced_mode(text, EntropyMode::All)
}

/// `text` with each URL password, keyed secret and credential-shaped word
/// replaced by its marker, and marker text it already held marked as quoted.
pub fn credentials(text: &str) -> String {
    credentials_traced(text).text
}

/// Redacts explicit credentials from a file path without treating random
/// hexadecimal temp-directory names as secrets.
pub fn path_text(text: &str) -> String {
    credentials_traced_mode(text, EntropyMode::ExplicitOnly).text
}

/// Redacts credential-shaped substrings from a diagnostic or error message
/// whilst preserving any `[REDACTED credential N]` markers already issued and
/// avoiding false positives on random hexadecimal filesystem path components.
pub fn diagnostic(text: &str) -> String {
    let scan = |chunk: &str| credentials_traced_mode(chunk, EntropyMode::SkipPathSegments).text;
    if !text.contains(MARKER) {
        return scan(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARKER) {
        out.push_str(&scan(&rest[..at]));
        let tail = &rest[at + MARKER.len()..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && tail.as_bytes().get(digits) == Some(&b']') {
            let end = at + MARKER.len() + digits + 1;
            out.push_str(&rest[at..end]);
            rest = &rest[end..];
        } else {
            out.push_str(QUOTED);
            rest = tail;
        }
    }
    out.push_str(&scan(rest));
    out
}

/// Distinct residual credential-shaped values in `text`, ignoring intentional
/// `[REDACTED credential N]` markers already issued. Does not alter thread-local
/// replacement counts or marker assignments.
pub fn find_credentials(text: &str) -> Vec<String> {
    let saved_count = REDACTED.with(Cell::get);
    let saved_numbers = NUMBERS.with(|numbers| numbers.replace(HashMap::new()));
    REDACTED.with(|count| count.set(0));
    let mut rest = text;
    while let Some(at) = rest.find(MARKER) {
        let _ = credentials_traced(&rest[..at]);
        let tail = &rest[at + MARKER.len()..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && tail.as_bytes().get(digits) == Some(&b']') {
            rest = &rest[at + MARKER.len() + digits + 1..];
        } else {
            rest = tail;
        }
    }
    let _ = credentials_traced(rest);
    let mut found: Vec<(usize, String)> = NUMBERS.with(|numbers| {
        numbers
            .replace(saved_numbers)
            .into_iter()
            .map(|(value, ordinal)| (ordinal, value))
            .collect()
    });
    REDACTED.with(|count| count.set(saved_count));
    found.sort_by_key(|(ordinal, _)| *ordinal);
    found.into_iter().map(|(_, value)| value).collect()
}

/// Replaces the body of each PEM private-key block, across lines, up to its
/// `-----END` line or the text's end.
fn pem_keys(text: &str) -> Traced {
    const BEGIN: &str = "-----BEGIN ";
    let mut out = Traced::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find(BEGIN) {
        let begin = cursor + offset;
        let after = begin + BEGIN.len();
        let header = text[after..].find("-----").map(|at| after + at + 5);
        let Some(body) = header.filter(|&end| text[after..end].contains("PRIVATE KEY")) else {
            out.copy(text, cursor, after);
            cursor = after;
            continue;
        };
        let end = text[body..].find("-----END").map_or(text.len(), |at| body + at);
        let block = &text[body..end];
        let key = block.trim();
        let start = body + block.len() - block.trim_start().len();
        out.copy(text, cursor, start);
        if !key.is_empty() {
            out.insert(&marker(key));
        }
        cursor = start + key.len();
    }
    out.copy(text, cursor, text.len());
    out
}

/// Whether `text` is an accounting system's identifier, kept as written in an
/// identifier column: a GUID, perhaps in braces, or hexadecimal digits, alone
/// or after a prefix of up to 8 letters and `_`, `-`, `.` or `:` that is not
/// a secret's key name, `key` or `bearer`.
pub fn identifier(text: &str) -> bool {
    let bare = text
        .strip_prefix('{')
        .and_then(|inner| inner.strip_suffix('}'))
        .unwrap_or(text);
    let id = |text: &str| guid(text) || (!text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit()));
    id(bare)
        || bare.split_once(['_', '-', '.', ':']).is_some_and(|(prefix, rest)| {
            prefix.len() <= 8
                && prefix.bytes().all(|b| b.is_ascii_alphabetic())
                && !secret_key(prefix)
                && !["key", "bearer"].iter().any(|word| prefix.eq_ignore_ascii_case(word))
                && id(rest)
        })
}

/// Whether a column or member named `field` joins rows within and across
/// runs: a name ending in `ID` or `_id`, or the tenant.
pub fn joins(field: &str) -> bool {
    field.ends_with("ID") || field.ends_with("_id") || field.eq_ignore_ascii_case("tenant")
}

fn guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| group.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_./+=~%".contains(c)
}

fn is_key(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Whether `name`, without case, `_`, `-`, spaces or tabs, ends in a secret's
/// word.
fn ends_secret(name: &str) -> bool {
    let lower = name.replace(['_', '-', ' ', '\t'], "").to_ascii_lowercase();
    let singular = lower.strip_suffix('s').unwrap_or(&lower);
    SECRET_WORDS
        .iter()
        .any(|word| lower.ends_with(word) || singular.ends_with(word))
}

/// The parts of a key name between `_`, `-` and camel-case changes.
fn parts(name: &str) -> Vec<&str> {
    let bytes = name.as_bytes();
    let mut found = Vec::new();
    let mut start = 0;
    for at in 1..=bytes.len() {
        let cut = at == bytes.len()
            || matches!(bytes[at], b'_' | b'-')
            || matches!(bytes[at - 1], b'_' | b'-')
            || (bytes[at].is_ascii_uppercase()
                && (!bytes[at - 1].is_ascii_uppercase() || bytes.get(at + 1).is_some_and(u8::is_ascii_lowercase)));
        if cut {
            found.push(&name[start..at]);
            start = at;
        }
    }
    found
}

fn secret_key(name: &str) -> bool {
    let whole = |part: &&str| {
        let lower = part.to_ascii_lowercase();
        let singular = lower.strip_suffix('s').unwrap_or(&lower);
        SECRET_WORDS.contains(&lower.as_str()) || SECRET_WORDS.contains(&singular)
    };
    let parts = parts(name);
    parts.iter().any(whole)
        || ends_secret(name)
        || parts
            .last()
            .is_some_and(|last| SHORT_WORDS.iter().any(|word| last.eq_ignore_ascii_case(word)))
}

fn ends_passcode(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with("passcode") || lower.ends_with("passcodes")
}

/// Where the key name ending in the word at `start` begins: up to 2 words
/// earlier, each before a single space or tab.
fn phrase_start(bytes: &[u8], mut start: usize) -> usize {
    for _ in 0..2 {
        if start < 2 || !matches!(bytes[start - 1], b' ' | b'\t') || !is_key(bytes[start - 2]) {
            break;
        }
        start -= 1;
        while start > 0 && is_key(bytes[start - 1]) {
            start -= 1;
        }
    }
    start
}

/// Dashes that link a key name to its value: hyphen-minus, the Unicode
/// hyphens and dashes from U+2010 to U+2015, the minus sign and their small
/// and full-width forms.
const DASHES: [&str; 10] = [
    "-", "\u{2010}", "\u{2011}", "\u{2012}", "\u{2013}", "\u{2014}", "\u{2015}", "\u{2212}", "\u{FE63}", "\u{FF0D}",
];

/// The length of the space other than a space or tab that `bytes` starts
/// with, such as a no-break, thin or ideographic space, or 0. Line and
/// paragraph separators are not spaces.
fn wide_space(bytes: &[u8]) -> usize {
    let len = match bytes.first().copied() {
        Some(0xC2..=0xDF) => 2,
        Some(0xE0..=0xEF) => 3,
        _ => return 0,
    };
    bytes
        .get(..len)
        .and_then(|head| std::str::from_utf8(head).ok())
        .and_then(|text| text.chars().next())
        .filter(|&c| c.is_whitespace() && !matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}'))
        .map_or(0, char::len_utf8)
}

/// Where a value starts after a key name and spaces, then `is`, `was` or a
/// dash and spaces, or spaces alone: how a person writes `PIN is 4821`.
fn loose_separator(bytes: &[u8], at: usize) -> Option<usize> {
    let start = skip_spaces(bytes, at, false);
    if start == at {
        return None;
    }
    let mut word = 0;
    while bytes
        .get(start + word)
        .is_some_and(|b| !b.is_ascii_whitespace() && wide_space(&bytes[start + word..]) == 0)
    {
        word += 1;
    }
    scanned(word);
    let after = skip_spaces(bytes, start + word, false);
    let linked = after > start + word
        && ["is", "was"]
            .iter()
            .chain(&DASHES)
            .any(|link| bytes[start..start + word].eq_ignore_ascii_case(link.as_bytes()));
    let value = if linked { after } else { start };
    bytes
        .get(value)
        .is_some_and(|b| !b.is_ascii_whitespace())
        .then_some(value)
}

/// The value at `start` up to the next white space, quote, backslash, `,`,
/// `;`, `&`, `<` or `>`, without a closing bracket or punctuation.
/// Byte length of an unencoded `[REDACTED credential N]` marker issued by an
/// earlier pass starting at `at` in `bytes`, or `0`.
fn written_marker(bytes: &[u8], starts: &[usize], at: usize) -> usize {
    let Some(tail) = bytes[at..].strip_prefix(MARKER.as_bytes()) else {
        return 0;
    };
    let digits = tail.iter().take_while(|b| b.is_ascii_digit()).count();
    let len = MARKER.len() + digits + 1;
    if digits > 0 && tail.get(digits) == Some(&b']') && starts[at + len] - starts[at] == len {
        len
    } else {
        0
    }
}

fn word_end(bytes: &[u8], starts: &[usize], start: usize) -> (usize, usize) {
    let mut end = start;
    while bytes.get(end).is_some_and(|b| {
        written_marker(bytes, starts, end) == 0
            && !b.is_ascii_whitespace()
            && !b"\"'\\,;&<>".contains(b)
            && wide_space(&bytes[end..]) == 0
    }) {
        end += 1;
    }
    scanned(end - start);
    while end > start && b".,;:)]}".contains(&bytes[end - 1]) {
        end -= 1;
    }
    (start, end)
}

/// Whether a key name's last part is `word`, ignoring case.
fn last_part(name: &str, word: &str) -> bool {
    parts(name).last().is_some_and(|last| last.eq_ignore_ascii_case(word))
}

/// Whether a key name is an `Authorization` header's, whose value starts with
/// a scheme such as `Basic`.
fn authorization(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with("authorization")
}

/// The first byte after spaces, tabs and wider spaces from `at`, and with
/// `lines` after line breaks too.
fn skip_spaces(bytes: &[u8], mut at: usize, lines: bool) -> usize {
    loop {
        match bytes.get(at..) {
            Some([b' ' | b'\t', ..]) => at += 1,
            Some([b'\n' | b'\r', ..]) if lines => at += 1,
            Some(rest) if wide_space(rest) > 0 => at += wide_space(rest),
            _ => return at,
        }
    }
}

/// Where a value starts after a key name: an optional closing quote, perhaps
/// escaped with a backslash, spaces, `=` or `:`, then any white space. A value
/// continued on the next line, after `\` or a YAML block scalar's `|` or `>`
/// with its chomping and indentation marks, starts there.
fn separator(bytes: &[u8], mut at: usize) -> Option<usize> {
    if bytes.get(at) == Some(&b'\\') && matches!(bytes.get(at + 1), Some(b'"' | b'\'')) {
        at += 2;
    } else if matches!(bytes.get(at), Some(b'"' | b'\'')) {
        at += 1;
    }
    at = skip_spaces(bytes, at, false);
    if !matches!(bytes.get(at), Some(b'=' | b':')) {
        return None;
    }
    let value = skip_spaces(bytes, at + 1, true);
    let mark = match bytes.get(value) {
        Some(b'\\') => 1,
        Some(b'|' | b'>') => {
            1 + bytes[value + 1..]
                .iter()
                .take(2)
                .take_while(|b| matches!(b, b'-' | b'+' | b'1'..=b'9'))
                .count()
        }
        _ => 0,
    };
    let after = skip_spaces(bytes, value + mark, false);
    if mark > 0 && matches!(bytes.get(after), Some(b'\n' | b'\r')) {
        return Some(skip_spaces(bytes, after, true));
    }
    Some(value)
}

/// Whether a `name=` pair, or with `colon` a `name:` pair, starts at `at`.
fn pair_at(bytes: &[u8], mut at: usize, colon: bool) -> bool {
    let start = at;
    while bytes.get(at).copied().is_some_and(is_key) {
        at += 1;
    }
    while matches!(bytes.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    at > start && (bytes.get(at) == Some(&b'=') || (colon && bytes.get(at) == Some(&b':')))
}

/// The value starting at `start`: inside its quotes, or else up to the line's
/// end or a `;`, `,`, `&` or space run after `scan` that ends the text or
/// starts another pair: `name=`, or `name:` after a `;`, `,` or `&`, so a
/// passphrase with a colon after a space stays whole. A sentence's closing
/// full stop, and a closing bracket the value does not open, are left out.
fn value_end(bytes: &[u8], start: usize, scan: usize) -> (usize, usize) {
    if let Some(quoted) = quoted_value(bytes, start) {
        return quoted;
    }
    let delimiter = |b: &u8| matches!(b, b' ' | b'\t' | b';' | b',' | b'&');
    let mut at = scan;
    let mut end = loop {
        match bytes.get(at) {
            None | Some(b'\n' | b'\r') => break at,
            Some(b) if delimiter(b) => {
                let mut next = at;
                while bytes.get(next).is_some_and(delimiter) {
                    next += 1;
                }
                let colon = bytes[at..next].iter().any(|b| matches!(b, b';' | b',' | b'&'));
                if matches!(bytes.get(next), None | Some(b'\n' | b'\r')) || pair_at(bytes, next, colon) {
                    break at;
                }
                at = next;
            }
            Some(_) => at += 1,
        }
    };
    scanned(end - scan);
    // A closing bracket is the text's when the value does not open it. Only
    // `.` and closing brackets are cut, so what the value opens stays fixed.
    let opens = (*b"([{").map(|open| bytes[start..end].contains(&open));
    scanned(3 * (end - start));
    while end > start {
        let cut = match bytes[end - 1] {
            b')' => !opens[0],
            b']' => !opens[1],
            b'}' => !opens[2],
            other => other == b'.',
        };
        if !cut {
            break;
        }
        end -= 1;
    }
    (start, end)
}

/// The value inside the quotes that open at `start`, to its closing quote or
/// the line's end. A value quoted with backslash-escaped quotes, as in JSON
/// held in a JSON string, ends at its escaped closing quote.
fn quoted_value(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    if let Some(quote) = escaped_quote(bytes, start) {
        let mut at = start + 2;
        while bytes
            .get(at)
            .is_some_and(|&b| !matches!(b, b'\n' | b'\r') && escaped_quote(bytes, at) != Some(quote))
        {
            at += 1;
        }
        scanned(at - start);
        return Some((start + 2, at));
    }
    let quote = bytes.get(start).copied().filter(|b| matches!(b, b'"' | b'\''))?;
    let mut at = start + 1;
    while let Some(&b) = bytes.get(at) {
        match b {
            b'\\' => at += 2,
            b'\n' | b'\r' => break,
            _ if b == quote => break,
            _ => at += 1,
        }
    }
    let end = at.min(bytes.len());
    scanned(end - start);
    Some((start + 1, end))
}

/// The quote at `at` when a backslash escapes it there.
fn escaped_quote(bytes: &[u8], at: usize) -> Option<u8> {
    match bytes.get(at..at + 2) {
        Some([b'\\', quote @ (b'"' | b'\'')]) => Some(*quote),
        _ => None,
    }
}

/// `text` with its `%XX` escapes decoded, again until none is left or 3
/// times, and where in `text` each decoded byte starts, with `text`'s length
/// last.
fn percent_decoded(text: &str) -> (Vec<u8>, Vec<usize>) {
    let mut bytes = text.as_bytes().to_vec();
    let mut starts: Vec<usize> = (0..=bytes.len()).collect();
    for _ in 0..3 {
        let mut decoded = Vec::with_capacity(bytes.len());
        let mut moved = Vec::with_capacity(starts.len());
        let mut at = 0;
        while at < bytes.len() {
            moved.push(starts[at]);
            let escape = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
            match escape.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()) {
                Some(byte) => {
                    decoded.push(byte);
                    at += 3;
                }
                None => {
                    decoded.push(bytes[at]);
                    at += 1;
                }
            }
        }
        if decoded.len() == bytes.len() {
            break;
        }
        moved.push(text.len());
        (bytes, starts) = (decoded, moved);
    }
    (bytes, starts)
}

/// Where an `Authorization` header's value starting at `value` starts and is
/// scanned from: its scheme word is part of the value, and a token on the
/// line after `Bearer` or `Basic` is the value, the scheme kept.
fn header_scan(bytes: &[u8], value: usize) -> (usize, usize) {
    let scheme = bytes[value..].iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let after = skip_spaces(bytes, value + scheme, false);
    let split = matches!(bytes.get(after), Some(b'\n' | b'\r'))
        && ["bearer", "basic"]
            .iter()
            .any(|word| bytes[value..value + scheme].eq_ignore_ascii_case(word.as_bytes()));
    let next = skip_spaces(bytes, after, true);
    if split && next < bytes.len() {
        (next, next)
    } else {
        (value, after)
    }
}

/// Where the value after the key name `name`, which ends at `at`, starts and
/// ends, if it is one to replace. `digit_free` holds the last unquoted value
/// after `pass` found to hold no digit: an unquoted value scan that starts
/// inside it ends where it ends, so a value after another `pass` there holds
/// no digit either and is decided without a scan. That keeps the cost linear
/// on a line such as `pass: a pass: a …`.
fn secret_value(
    bytes: &[u8],
    starts: &[usize],
    at: usize,
    name: &str,
    digit_free: &mut std::ops::Range<usize>,
) -> Option<(usize, usize)> {
    let (from, to, typed) = if let Some(value) = separator(bytes, at) {
        let typed = last_part(name, "pass");
        let quoted = matches!(bytes.get(value), Some(b'"' | b'\'')) || escaped_quote(bytes, value).is_some();
        if typed && !quoted && digit_free.contains(&value) {
            return None;
        }
        let (start, scan) = if authorization(name) {
            header_scan(bytes, value)
        } else {
            (value, value)
        };
        let (from, to) = value_end(bytes, start, scan);
        if typed && !quoted && !bytes[from..to].iter().any(u8::is_ascii_digit) {
            *digit_free = from..to;
        }
        (from, to, typed)
    } else {
        let value = loose_separator(bytes, at).filter(|&value| !pair_at(bytes, value, true))?;
        let (from, to) = match bytes[value] {
            b'"' | b'\'' => value_end(bytes, value, value),
            _ => word_end(bytes, starts, value),
        };
        (from, to, true)
    };
    // After `pass`, or a name and a space, `is`, `was` or a dash, a value is
    // one only when typed as one: letters and digits, or a PIN's digits.
    let value = bytes[from..to].trim_ascii();
    scanned(value.len());
    let digits = value.iter().filter(|b| b.is_ascii_digit()).count();
    let mixed = digits > 0 && value.iter().any(u8::is_ascii_alphabetic);
    let pin = digits == value.len() && (last_part(name, "pin") || ends_passcode(name));
    (value.len() >= 4 && (!typed || mixed || pin)).then_some((from, to))
}

/// Replaces the value after each secret's key name, matched in the text with
/// its percent escapes decoded.
fn keyed(text: &str) -> Traced {
    let (bytes, starts) = percent_decoded(text);
    let mut out = Traced::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    let mut digit_free = 0..0;
    while at < bytes.len() {
        // A marker's words are not a key name.
        let skip = written_marker(&bytes, &starts, at);
        if skip > 0 {
            at += skip;
            continue;
        }
        if bytes[at..].starts_with(QUOTED.as_bytes()) {
            at += QUOTED.len();
            continue;
        }
        if !is_key(bytes[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && is_key(bytes[at]) {
            at += 1;
        }
        let name = String::from_utf8_lossy(&bytes[start..at]);
        let phrase = String::from_utf8_lossy(&bytes[phrase_start(&bytes, start)..at]);
        if !secret_key(&name) && !ends_secret(&phrase) {
            continue;
        }
        let Some((from, to)) = secret_value(&bytes, &starts, at, &name, &mut digit_free) else {
            continue;
        };
        let (from_text, to_text) = (starts[from], starts[to]);
        out.copy(text, copied, from_text);
        out.insert(&marker(&text[from_text..to_text]));
        copied = to_text;
        at = to;
    }
    out.copy(text, copied, text.len());
    out
}

/// Where the first `://`, or `:\/\/` as JSON may escape it, in `text` ends.
fn after_scheme(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(colon) = text[from..].find(':').map(|at| from + at) {
        let tail = &text[colon..];
        if let Some(mark) = ["://", ":\\/\\/"].iter().find(|mark| tail.starts_with(**mark)) {
            return Some(colon + mark.len());
        }
        from = colon + 1;
    }
    None
}

/// Replaces the password between `scheme://user:` (or `scheme:\/\/user:`)
/// and `@`.
fn url_passwords(text: &str) -> Traced {
    let mut out = Traced::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(end) = after_scheme(&text[cursor..]) {
        let after = cursor + end;
        let tail = &text[after..];
        let authority = tail
            .find(|c: char| "/?#".contains(c) || c.is_whitespace())
            .map_or(tail, |end| &tail[..end]);
        let password = authority.rfind('@').and_then(|at| {
            let colon = authority[..at].find(':')?;
            (colon + 1 < at).then_some(colon + 1..at)
        });
        match password {
            Some(range) => {
                out.copy(text, cursor, after + range.start);
                out.insert(&marker(&tail[range.clone()]));
                cursor = after + range.end;
            }
            None => {
                out.copy(text, cursor, after);
                cursor = after;
            }
        }
    }
    out.copy(text, cursor, text.len());
    out
}

fn is_fs_path_word(gap: &str, core: &str, after: &str) -> bool {
    let unix_path =
        (core.starts_with('/') && !core.starts_with("//") || core.starts_with("./") || core.starts_with("../"))
            && core.contains('/');
    let windows_path = gap.ends_with('\\') || after.starts_with('\\');
    unix_path || windows_path
}

/// Replaces a word after `Bearer` or a JWT whole, and otherwise each
/// credential-shaped piece of a word between `/`, `=` and `.`.
fn words(text: &str, mode: EntropyMode) -> Traced {
    let mut out = Traced::with_capacity(text.len());
    let mut previous = "";
    let mut cursor = 0;
    while let Some(start) = text[cursor..].find(is_word) {
        let word_start = cursor + start;
        let gap = &text[cursor..word_start];
        out.copy(text, cursor, word_start);
        let tail = &text[word_start..];
        let end = tail.find(|c| !is_word(c)).unwrap_or(tail.len());
        let (word, after) = tail.split_at(end);
        // A sentence's closing full stop is not part of the word.
        let core = word.trim_end_matches('.');
        let include_entropy = mode.include_entropy(gap, core, after);
        let bearer =
            previous.eq_ignore_ascii_case("bearer") && matches!(gap.trim(), "" | ":" | "\"" | "'") && core.len() >= 16;
        // A JWT holds no `/` or `=`, so it is the part after the last of them.
        let last = core.rfind(['/', '=']).map_or(0, |at| at + 1);
        let whole = if bearer || (base64(core) && shaped(core, include_entropy)) {
            0
        } else if jwt(&core[last..]) {
            last
        } else {
            core.len()
        };
        let mut piece_pos = word_start;
        for piece in core[..whole].split_inclusive(['/', '=', '.']) {
            let body = piece.trim_end_matches(['/', '=', '.']);
            // Escapes would add case and digit changes, so such a piece is
            // tested decoded.
            let hit = if body.contains('%') {
                decoded_shaped(body, include_entropy)
            } else {
                shaped(body, include_entropy)
            };
            if hit {
                out.insert(&marker(body));
                out.copy(text, piece_pos + body.len(), piece_pos + piece.len());
            } else {
                out.copy(text, piece_pos, piece_pos + piece.len());
            }
            piece_pos += piece.len();
        }
        if whole < core.len() {
            out.insert(&marker(&core[whole..]));
        }
        out.copy(text, word_start + core.len(), word_start + word.len());
        previous = core;
        cursor = word_start + end;
    }
    out.copy(text, cursor, text.len());
    out
}

/// Whether a word is base64 with a `/`, so it is tested whole: a key's `/`
/// would cut it into short pieces. A `.`, `-` or `_` in a path keeps it out.
fn base64(word: &str) -> bool {
    let body = word.trim_end_matches('=');
    body.contains('/')
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

fn jwt(word: &str) -> bool {
    word.contains("eyJ") && word.matches('.').count() >= 2 && word.len() >= 24
}

/// Whether a piece decodes to a credential-shaped piece.
fn decoded_shaped(word: &str, include_entropy: bool) -> bool {
    String::from_utf8_lossy(&percent_decoded(word).0)
        .split(|c: char| !is_word(c) || "/=.".contains(c))
        .any(|piece| shaped(piece, include_entropy))
}

/// Whether a word is a GUID such as `8d1a8f4e-1b2c-4d3e-9f40-123456789abc`,
/// perhaps with a prefix and a suffix of at most 16 characters each, so a long
/// token joined to a GUID is still tested.
fn holds_guid(word: &str) -> bool {
    (0..=16).any(|at| word.len() <= at + 52 && word.get(at..at + 36).is_some_and(guid))
}

/// 32 or more hexadecimal digits that mix digits and letters, in one run or
/// in hyphen-separated groups that are not a GUID.
fn hex(word: &str) -> bool {
    let mixed = |digits: &[u8]| digits.iter().any(u8::is_ascii_digit) && digits.iter().any(u8::is_ascii_alphabetic);
    word.split(|c: char| !c.is_ascii_hexdigit() && c != '-').any(|run| {
        let groups: Vec<&[u8]> = run.as_bytes().split(|&b| b == b'-').collect();
        let digits: Vec<u8> = groups.concat();
        groups.iter().any(|group| group.len() >= 32 && mixed(group))
            || (digits.len() >= 32 && mixed(&digits) && !holds_guid(run))
    })
}

/// A reference such as `Stmt-2026-07-Acct-182512-Page-3-of-7`: 3 or more
/// hyphens, each part at most 16 characters or all digits.
fn reference(word: &str) -> bool {
    word.matches('-').count() >= 3
        && word
            .split('-')
            .all(|part| part.len() <= 16 || part.bytes().all(|b| b.is_ascii_digit()))
}

fn shaped(word: &str, include_entropy: bool) -> bool {
    let bytes = word.as_bytes();
    let aws = bytes.windows(20).any(|w| {
        (w.starts_with(b"AKIA") || w.starts_with(b"ASIA"))
            && w[4..].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    });
    let provider = PREFIXES
        .iter()
        .any(|prefix| word.find(prefix).is_some_and(|at| word.len() - at >= 20));
    if !include_entropy {
        return aws || provider;
    }
    // Upper case, lower case or digit for each alphanumeric byte. A random token
    // switches class every few characters; hyphenated prose with a year rarely
    // does, and camel-case prose switches about once every 3 letters.
    let classes: Vec<u8> = bytes
        .iter()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(|b| match b {
            b'A'..=b'Z' => 0,
            b'a'..=b'z' => 1,
            _ => 2,
        })
        .collect();
    let switches = classes.windows(2).filter(|pair| pair[0] != pair[1]).count();
    let digit = classes.contains(&2);
    let cased = classes.contains(&0) && classes.contains(&1);
    let mixed = if digit {
        classes.iter().any(|&class| class < 2) && switches * 4 >= classes.len()
    } else {
        cased && switches * 3 >= classes.len()
    };
    let long = word.len() >= 32 && mixed && !reference(word) && !holds_guid(word);
    aws || provider || hex(word) || long
}

#[cfg(test)]
mod tests;
