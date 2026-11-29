// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Credential-shaped values in input text. Every CSV and JSON text field passes
//! through [`credentials`] as it is read, so a token pasted into a memo never
//! reaches a pack, a listing, an error message or an MCP response.
//!
//! A word (a run of letters, digits and `-_./+=~%`, so a percent-encoded token
//! stays whole) is replaced when it follows `Bearer`, holds an AWS access key
//! id, looks like a JWT, holds 32 or more hexadecimal digits that mix digits
//! and letters, or is 32 or more characters of letters and digits that switch
//! between upper case, lower case and digit at least once every 4 characters
//! and are not hyphenated hexadecimal. Invoice numbers, BSBs, ABNs, account
//! numbers, GUIDs and hyphenated prose stay as written.

use std::cell::Cell;

/// What a redacted word becomes.
pub const MARKER: &str = "[REDACTED credential]";

thread_local! {
    static REDACTED: Cell<usize> = const { Cell::new(0) };
}

/// Words redacted on this thread since the last call; resets the count.
pub fn take() -> usize {
    REDACTED.with(|count| count.replace(0))
}

/// `text` with each credential-shaped word replaced by [`MARKER`].
pub fn credentials(text: &str) -> String {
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
            && gap.chars().all(char::is_whitespace)
            && core.len() >= 16;
        if bearer || shaped(core) {
            REDACTED.with(|count| count.set(count.get() + 1));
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

fn shaped(word: &str) -> bool {
    let bytes = word.as_bytes();
    let aws = bytes.windows(20).any(|w| {
        (w.starts_with(b"AKIA") || w.starts_with(b"ASIA"))
            && w[4..]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    });
    let jwt = word.contains("eyJ") && word.matches('.').count() >= 2 && word.len() >= 24;
    // A hex key mixes digits and letters; a run of one kind, such as an
    // all-`A` identifier, is not one.
    let hex = bytes.split(|b| !b.is_ascii_hexdigit()).any(|run| {
        run.len() >= 32
            && run.iter().any(u8::is_ascii_digit)
            && run.iter().any(u8::is_ascii_alphabetic)
    });
    // Upper case, lower case or digit for each alphanumeric byte. A random token
    // switches class every few characters; hyphenated prose with a year rarely does.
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
    let letter = classes.iter().any(|&class| class < 2);
    let digit = classes.contains(&2);
    // Hyphenated hexadecimal is an identifier such as a GUID; the hex test above
    // catches an unbroken run.
    let identifier = bytes
        .iter()
        .all(|b| b.is_ascii_hexdigit() || !b.is_ascii_alphanumeric());
    let long = word.len() >= 32 && letter && digit && !identifier && switches * 4 >= word.len();
    aws || jwt || hex || long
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
            "Bearer: Zq7Lm2Xv9Rt4Kp8Wn3",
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
