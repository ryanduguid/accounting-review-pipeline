// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Credential-shaped values in input text. Every CSV text field, schedule text
//! and query-response text passes through [`credentials`] as it is read, so a
//! token pasted into a memo never reaches a pack, a listing, an error message
//! or an MCP response.
//!
//! Replaced: the value after a secret's key name and `=` or `:` (quoted, or up
//! to the next key, `;`, `,`, `&` or the line's end), a word after `Bearer`, a
//! URL's password, an AWS access key id, a JWT, a provider-prefixed token, 32
//! or more hexadecimal digits that mix digits and letters, and 32 or more
//! letters and digits that switch case or between letter and digit often
//! enough to be random. A word is tested piece by piece between `/`, `=` and
//! `.`, so a path or a link keeps its readable parts; a base64 word with a `/`
//! is also tested whole. GUIDs, invoice numbers,
//! BSBs, ABNs, account numbers and hyphenated references stay as written.
//!
//! Each distinct value gets its own numbered marker, `[REDACTED credential 1]`
//! onwards, so 2 different identifiers never merge into one.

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

/// Key names whose value is a secret, compared without case and with `-` read
/// as `_`. A longer name matches when it ends in one after `_`, `-` or a
/// lower-to-upper case change: `db_password`, `x-api-key`, `clientSecret`.
const SECRET_KEYS: [&str; 15] = [
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "secret",
    "token",
    "sig",
    "signature",
    "apikey",
    "api_key",
    "access_key",
    "secret_key",
    "private_key",
    "accountkey",
    "sharedaccesskey",
];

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

/// `text` with each URL password, keyed secret and credential-shaped word
/// replaced by its marker.
pub fn credentials(text: &str) -> String {
    words(&keyed(&url_passwords(text)))
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_./+=~%".contains(c)
}

fn is_key(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn secret_key(name: &str) -> bool {
    let lower = name.to_ascii_lowercase().replace('-', "_");
    let bytes = name.as_bytes();
    SECRET_KEYS.iter().any(|key| {
        lower.replace('_', "") == key.replace('_', "")
            || lower.strip_suffix(key).is_some_and(|head| {
                let at = head.len();
                head.ends_with('_')
                    || (at > 0
                        && bytes[at].is_ascii_uppercase()
                        && !bytes[at - 1].is_ascii_uppercase())
            })
    })
}

/// Where a value starts after a key name: an optional closing quote, spaces,
/// `=` or `:` (or `%3D`, `%3A`), then any white space.
fn separator(bytes: &[u8], mut at: usize) -> Option<usize> {
    if matches!(bytes.get(at), Some(b'"' | b'\'')) {
        at += 1;
    }
    while matches!(bytes.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    match bytes.get(at..) {
        Some([b'=' | b':', ..]) => at += 1,
        Some([b'%', b'3', b'd' | b'D' | b'a' | b'A', ..]) => at += 3,
        _ => return None,
    }
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    Some(at)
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
/// end or a `;`, `,`, `&` or space run that ends the text or starts another
/// pair: `name=`, or `name:` after a `;`, `,` or `&`, so a passphrase with a
/// colon after a space stays whole. A sentence's closing full stop is left out.
fn value_end(bytes: &[u8], start: usize) -> (usize, usize) {
    if let Some(&quote @ (b'"' | b'\'')) = bytes.get(start) {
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
        return (start + 1, end);
    }
    let delimiter = |b: &u8| matches!(b, b' ' | b'\t' | b';' | b',' | b'&');
    let mut at = start;
    let mut end = loop {
        match bytes.get(at) {
            None | Some(b'\n' | b'\r') => break at,
            Some(b) if delimiter(b) => {
                let mut next = at;
                while bytes.get(next).is_some_and(delimiter) {
                    next += 1;
                }
                let colon = bytes[at..next]
                    .iter()
                    .any(|b| matches!(b, b';' | b',' | b'&'));
                if matches!(bytes.get(next), None | Some(b'\n' | b'\r'))
                    || pair_at(bytes, next, colon)
                {
                    break at;
                }
                at = next;
            }
            Some(_) => at += 1,
        }
    };
    while end > start && bytes[end - 1] == b'.' {
        end -= 1;
    }
    (start, end)
}

/// Replaces the value after each secret's key name.
fn keyed(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        if !is_key(bytes[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && is_key(bytes[at]) {
            at += 1;
        }
        if !secret_key(&text[start..at]) {
            continue;
        }
        let Some(value) = separator(bytes, at) else {
            continue;
        };
        let (from, to) = value_end(bytes, value);
        if text[from..to].trim().len() < 4 {
            continue;
        }
        out.push_str(&text[copied..from]);
        out.push_str(&marker(&text[from..to]));
        copied = to;
        at = to;
    }
    out.push_str(&text[copied..]);
    out
}

/// Replaces the password between `scheme://user:` and `@`.
fn url_passwords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("://") {
        let (head, tail) = rest.split_at(start + 3);
        out.push_str(head);
        let authority = tail
            .find(|c: char| "/?#".contains(c) || c.is_whitespace())
            .map_or(tail, |end| &tail[..end]);
        let password = authority.rfind('@').and_then(|at| {
            let colon = authority[..at].find(':')?;
            (colon + 1 < at).then_some(colon + 1..at)
        });
        match password {
            Some(range) => {
                out.push_str(&tail[..range.start]);
                out.push_str(&marker(&tail[range.clone()]));
                rest = &tail[range.end..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// Replaces a word after `Bearer` or a JWT whole, and otherwise each
/// credential-shaped piece of a word between `/`, `=` and `.`.
fn words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous = "";
    let mut rest = text;
    while let Some(start) = rest.find(is_word) {
        let (gap, tail) = rest.split_at(start);
        out.push_str(gap);
        let end = tail.find(|c| !is_word(c)).unwrap_or(tail.len());
        let (word, after) = tail.split_at(end);
        // A sentence's closing full stop is not part of the word.
        let core = word.trim_end_matches('.');
        let bearer = previous.eq_ignore_ascii_case("bearer")
            && matches!(gap.trim(), "" | ":" | "\"" | "'")
            && core.len() >= 16;
        // A JWT holds no `/` or `=`, so it is the part after the last of them.
        let last = core.rfind(['/', '=']).map_or(0, |at| at + 1);
        let whole = if bearer || (base64(core) && shaped(core)) {
            0
        } else if jwt(&core[last..]) {
            last
        } else {
            core.len()
        };
        for piece in core[..whole].split_inclusive(['/', '=', '.']) {
            let body = piece.trim_end_matches(['/', '=', '.']);
            if shaped(body) || decoded_shaped(body) {
                out.push_str(&marker(body));
                out.push_str(&piece[body.len()..]);
            } else {
                out.push_str(piece);
            }
        }
        if whole < core.len() {
            out.push_str(&marker(&core[whole..]));
        }
        out.push_str(&word[core.len()..]);
        previous = core;
        rest = after;
    }
    out.push_str(rest);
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

/// Whether a piece holding `%XX` escapes decodes to a credential-shaped piece.
fn decoded_shaped(word: &str) -> bool {
    if !word.contains('%') {
        return false;
    }
    let bytes = word.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escape = bytes
            .get(index + 1..index + 3)
            .filter(|_| bytes[index] == b'%');
        match escape.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()) {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded)
        .split(|c: char| !is_word(c) || "%/=.".contains(c))
        .any(shaped)
}

/// Whether hyphen-separated groups hold a GUID such as
/// `8d1a8f4e-1b2c-4d3e-9f40-123456789abc`, perhaps with a prefix or suffix.
fn holds_guid(word: &str) -> bool {
    let groups: Vec<&[u8]> = word.as_bytes().split(|&b| b == b'-').collect();
    let hex = |group: &[u8]| group.iter().all(u8::is_ascii_hexdigit);
    groups.windows(5).any(|window| {
        let (first, last) = (window[0], window[4]);
        first.len() >= 8
            && hex(&first[first.len() - 8..])
            && window[1..4]
                .iter()
                .all(|group| group.len() == 4 && hex(group))
            && last.len() >= 12
            && hex(&last[..12])
    })
}

/// 32 or more hexadecimal digits that mix digits and letters, in one run or
/// in hyphen-separated groups that are not a GUID.
fn hex(word: &str) -> bool {
    let mixed = |digits: &[u8]| {
        digits.iter().any(u8::is_ascii_digit) && digits.iter().any(u8::is_ascii_alphabetic)
    };
    word.split(|c: char| !c.is_ascii_hexdigit() && c != '-')
        .any(|run| {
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

fn shaped(word: &str) -> bool {
    let bytes = word.as_bytes();
    let aws = bytes.windows(20).any(|w| {
        (w.starts_with(b"AKIA") || w.starts_with(b"ASIA"))
            && w[4..]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    });
    let provider = word.len() >= 20 && PREFIXES.iter().any(|prefix| word.starts_with(prefix));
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
