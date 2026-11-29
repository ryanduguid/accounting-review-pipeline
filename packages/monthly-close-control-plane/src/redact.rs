// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Credential-shaped values in input text. Every CSV and JSON text field passes
//! through [`credentials`] as it is read, so a token pasted into a memo never
//! reaches a pack, a listing, an error message or an MCP response.
//!
//! A word (a run of letters, digits and `-_./+=~%`, so a percent-encoded token
//! stays whole) is replaced when it follows `Bearer` or a secret's key name and
//! a colon, assigns a secret's key name, starts with a provider's token prefix,
//! holds an AWS access key id, looks like a JWT, holds 32 or more hexadecimal
//! digits that mix digits and letters, or is 32 or more characters whose
//! letters and digits switch between upper case, lower case and digit often
//! enough to be random; a percent-encoded word is also tested decoded. A URL's
//! password is replaced too. Invoice numbers, BSBs, ABNs, account numbers,
//! hyphenated GUIDs and hyphenated or camel-case prose stay as written.

use std::cell::Cell;

/// What a redacted word becomes.
pub const MARKER: &str = "[REDACTED credential]";

thread_local! {
    static REDACTED: Cell<usize> = const { Cell::new(0) };
}

/// Replacements made on this thread since the last call; resets the count. A
/// value read twice is counted twice.
pub fn take() -> usize {
    REDACTED.with(|count| count.replace(0))
}

fn count() {
    REDACTED.with(|count| count.set(count.get() + 1));
}

/// Key names whose value is a secret, compared without case: `password=...` in
/// one word, or `Password: ...` with a colon before the next word.
const SECRET_KEYS: [&str; 14] = [
    "password",
    "passwd",
    "pwd",
    "secret",
    "client_secret",
    "api_key",
    "apikey",
    "access_token",
    "refresh_token",
    "token",
    "sig",
    "accountkey",
    "sharedaccesskey",
    "private_key",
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

/// `text` with each credential-shaped word, and each URL password (between
/// `scheme://user:` and `@host`), replaced by [`MARKER`].
pub fn credentials(text: &str) -> String {
    let text = url_passwords(text);
    let mut out = String::with_capacity(text.len());
    let mut previous = "";
    let mut rest = text.as_str();
    while let Some(start) = rest.find(is_word) {
        let (gap, tail) = rest.split_at(start);
        out.push_str(gap);
        let end = tail.find(|c| !is_word(c)).unwrap_or(tail.len());
        let (word, after) = tail.split_at(end);
        // A sentence's closing full stop is not part of the word.
        let core = word.trim_end_matches('.');
        let separator = gap.trim();
        let bearer = previous.eq_ignore_ascii_case("bearer")
            && matches!(separator, "" | ":")
            && core.len() >= 16;
        let keyed = separator == ":" && secret_key(previous) && core.len() >= 4;
        if bearer || keyed || shaped(core) || decoded_shaped(core) || assigned(core) {
            count();
            out.push_str(MARKER);
            out.push_str(&word[core.len()..]);
        } else {
            out.push_str(word);
        }
        previous = core;
        rest = after;
    }
    out.push_str(rest);
    out
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_./+=~%".contains(c)
}

fn secret_key(word: &str) -> bool {
    SECRET_KEYS.iter().any(|key| word.eq_ignore_ascii_case(key))
}

/// `key=value` in one word, where the key names a secret.
fn assigned(word: &str) -> bool {
    word.split_once('=')
        .is_some_and(|(key, value)| secret_key(key) && value.len() >= 4)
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
                count();
                out.push_str(&tail[..range.start]);
                out.push_str(MARKER);
                rest = &tail[range.end..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// Whether a word holding `%XX` escapes decodes to a credential-shaped word.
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
        .split(|c: char| !is_word(c) || c == '%')
        .any(shaped)
}

/// A GUID such as `8d1a8f4e-1b2c-4d3e-9f40-123456789abc`.
fn guid(word: &str) -> bool {
    let groups: Vec<&str> = word.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn shaped(word: &str) -> bool {
    let bytes = word.as_bytes();
    let aws = bytes.windows(20).any(|w| {
        (w.starts_with(b"AKIA") || w.starts_with(b"ASIA"))
            && w[4..]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    });
    let jwt = word.contains("eyJ") && word.matches('.').count() >= 2 && word.len() >= 24;
    let provider = word.len() >= 20 && PREFIXES.iter().any(|prefix| word.starts_with(prefix));
    // A hex key mixes digits and letters; a run of one kind, such as an
    // all-`A` identifier, is not one.
    let hex = bytes.split(|b| !b.is_ascii_hexdigit()).any(|run| {
        run.len() >= 32
            && run.iter().any(u8::is_ascii_digit)
            && run.iter().any(u8::is_ascii_alphabetic)
    });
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
    let long = word.len() >= 32 && mixed && !guid(word);
    aws || jwt || provider || hex || long
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redacted(text: &str) -> (String, usize) {
        take();
        let out = credentials(text);
        (out, take())
    }

    #[test]
    fn each_credential_shape_is_replaced_and_counted() {
        for (text, expected) in [
            (
                concat!("Feed token Bearer Zq7Lm2Xv", "9Rt4Kp8W pasted"),
                "Feed token Bearer [REDACTED credential] pasted",
            ),
            (
                "authorization: bearer  abcdefghijklmnop",
                "authorization: bearer  [REDACTED credential]",
            ),
            (
                concat!("key=AK", "IAQ7XRDW3MFB2LZK5T."),
                "[REDACTED credential].",
            ),
            (concat!("AS", "IAQ7XRDW3MFB2LZK5T"), "[REDACTED credential]"),
            (
                concat!("jwt ey", "JhbGciOiJIUzI1NiJ9.ey", "JzdWIiOiJ4In0.c2ln"),
                "jwt [REDACTED credential]",
            ),
            (
                concat!("hash 9f86d081884c7d65", "9a2feaa0c55ad015 end"),
                "hash [REDACTED credential] end",
            ),
            (
                concat!("Rk9_vT2-mQ8xLp4ZsW7n", "Bc1YdF6hJg3uKe0aPq5oVi8XtN2r"),
                "[REDACTED credential]",
            ),
            (
                concat!("ref k3j9x2m8p4q7r1", "t6v0w5y8z2a4b6c8d0"),
                "ref [REDACTED credential]",
            ),
            (
                concat!(
                    "?sv=2026&sig=Zq7Lm2Xv9Rt4%2BKp8",
                    "Wn3Hs6Jd1Fb5Gc0Ya%3D&se=1"
                ),
                "?sv=2026&[REDACTED credential]&se=1",
            ),
        ] {
            assert_eq!(redacted(text), (expected.to_owned(), 1), "{text}");
        }
    }

    #[test]
    fn keyed_secrets_url_passwords_and_provider_tokens_are_replaced() {
        for (text, expected) in [
            (
                concat!("Bearer: Zq7Lm2Xv", "9Rt4Kp8Wn3"),
                "Bearer: [REDACTED credential]",
            ),
            (
                concat!("https://ledger:hunt", "er2@db.example/x"),
                "https://ledger:[REDACTED credential]@db.example/x",
            ),
            (
                concat!("Server=db;User ID=ledger;Pass", "word=secret123;"),
                "Server=db;User ID=ledger;[REDACTED credential];",
            ),
            (
                concat!("Pass", "word: hunter22 noted"),
                "Password: [REDACTED credential] noted",
            ),
            (
                concat!("xo", "xb-123456789012-123456789012-abcdefghijklmnop"),
                "[REDACTED credential]",
            ),
            (
                concat!("GgrcArwV-vZkaOKEbknd", "aaFbaCNYTvKQnOQLVxMe"),
                "[REDACTED credential]",
            ),
            (
                concat!("9f86d081-884c7d65-9a2f", "eaa0-c55ad015-a3bf4f1b"),
                "[REDACTED credential]",
            ),
        ] {
            assert_eq!(redacted(text), (expected.to_owned(), 1), "{text}");
        }
    }

    #[test]
    fn a_fully_percent_encoded_credential_is_replaced() {
        let secret = concat!("Zq7Lm2Xv9Rt4Kp8W", "n3Hs6Jd1Fb5Gc0Ya");
        let encoded: String = secret.bytes().map(|b| format!("%{b:02X}")).collect();
        let text = format!("token {encoded} end");
        assert_eq!(redacted(&text), (format!("token {MARKER} end"), 1));
    }

    #[test]
    fn two_credentials_count_twice() {
        let (out, count) = redacted(concat!(
            "AK",
            "IAQ7XRDW3MFB2LZK5T then AS",
            "IAQ7XRDW3MFB2LZK5T"
        ));
        assert_eq!(out, format!("{MARKER} then {MARKER}"));
        assert_eq!(count, 2);
    }

    #[test]
    fn accounting_identifiers_and_prose_are_kept() {
        for text in [
            "INV-000123",
            // Split so the client-identifier scan sees no BSB beside its label.
            concat!("BS", "B 062-000 account 1234 5678"),
            "ABN 51 824 753 556",
            "8d1a8f4e-1b2c-4d3e-9f40-123456789abc",
            "8D1A8F4E-1B2C-4D3E-9F40-123456789ABC",
            "Fabricated invoice to Lumbridge Traders, paid 2026-07-04.",
            "Bearer bonds held",
            "Bearer: short",
            "Password reset requested by client",
            "Gift token: 12",
            "https://ledger@example.com/statements?account=1234",
            "postgres://db.example/ledger",
            "InterstateFreightSurchargeForJulyBatch",
            "Paid by bearer cheque short",
            "https://example.com.au/invoices/2026/july-rent-statement",
            "https://example.com.au/invoices/2026/july%20rent%20statement%20final",
            "AKIAshort",
            "eyJ.only.dots",
            "Interstate-freight-surcharge-for-July-2026",
            "deadbeef",
            "",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain(["A".repeat(80), "7".repeat(40)])
        {
            assert_eq!(redacted(&text), (text.clone(), 0), "{text}");
        }
    }
}
