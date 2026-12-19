// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Credentials in text this package shows but does not write itself. Its own
//! messages never format a token, client secret or authorisation code; a URL
//! that an HTTP error quotes can, because a redirect lets the server choose it.

/// What replaces a credential, whatever its length or first characters.
pub const MARKER: &str = "[REDACTED credential]";

/// `url` with the password before `@` and every query and fragment value
/// replaced by [`MARKER`]. A redirect chooses the parameter names, so none is
/// trusted to be harmless; a parameter with no `=` is replaced whole.
pub fn url(url: &str) -> String {
    let (base, fragment) = url
        .split_once('#')
        .map_or((url, None), |(base, fragment)| (base, Some(fragment)));
    let (base, query) = base
        .split_once('?')
        .map_or((base, None), |(base, query)| (base, Some(query)));
    let mut out = password(base);
    for (mark, part) in [('?', query), ('#', fragment)] {
        if let Some(part) = part {
            out.push(mark);
            out.push_str(&values(part));
        }
    }
    out
}

/// `base` with the password between `scheme://user:` and `@` replaced.
fn password(base: &str) -> String {
    let Some(start) = base.find("://").map(|at| at + 3) else {
        return base.into();
    };
    let authority = base[start..].split('/').next().unwrap_or_default();
    let secret = authority
        .rfind('@')
        .and_then(|at| authority[..at].find(':').map(|colon| (colon, at)));
    match secret {
        Some((colon, at)) => format!("{}{MARKER}{}", &base[..=start + colon], &base[start + at..]),
        None => base.into(),
    }
}

/// Each `&`-separated parameter's value replaced; empty parameters stay empty.
fn values(part: &str) -> String {
    let masked: Vec<String> = part
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, _)) => format!("{key}={MARKER}"),
            None if pair.is_empty() => String::new(),
            None => MARKER.into(),
        })
        .collect();
    masked.join("&")
}

#[cfg(test)]
mod credential_redaction {
    use super::*;

    #[test]
    fn password_query_and_fragment_values_are_replaced() {
        assert_eq!(
            // Split so a secret scanner does not read the fixture as a URL with a password.
            url(concat!(
                "https://synthetic-user:",
                "fake-password@example.invalid/cb?code=fake-code&state=fake-state&fake-bare",
                "#access_token=fake-access&&"
            )),
            "https://synthetic-user:[REDACTED credential]@example.invalid/cb?code=[REDACTED credential]&state=[REDACTED credential]&[REDACTED credential]#access_token=[REDACTED credential]&&"
        );
    }

    #[test]
    fn short_secrets_are_replaced_whole_without_their_length_or_prefix() {
        let expected = "https://example.invalid/cb?code=[REDACTED credential]";
        for secret in [
            "a",
            "zq",
            "x1y",
            "fake",
            "ab12c",
            "Zz9-_q",
            "short_7",
            "eightchr",
            "a-much-longer-fake-code",
        ] {
            let shown = url(&format!("https://example.invalid/cb?code={secret}"));
            assert_eq!(shown, expected, "{secret}");
            let shown = url(&format!("https://synthetic-user:{secret}@example.invalid/"));
            assert_eq!(
                shown,
                "https://synthetic-user:[REDACTED credential]@example.invalid/"
            );
        }
    }

    #[test]
    fn text_without_a_credential_is_unchanged() {
        for text in [
            "https://identity.xero.com/connect/token",
            "https://api.xero.com/api.xro/2.0/Reports/TrialBalance",
            "https://synthetic-user@example.invalid/a:b@c",
            "relative/path",
            "https://example.invalid/cb?",
        ] {
            assert_eq!(url(text), text);
        }
    }

    #[test]
    fn empty_and_non_ascii_input_never_panics() {
        for text in [
            "",
            "?",
            "#",
            "&",
            "=",
            "@",
            ":",
            "://",
            "://:@",
            "?#",
            "é",
            "漢字://ü:é@ñ",
        ] {
            let _ = url(text);
        }
        assert_eq!(url(""), "");
        assert_eq!(
            url("https://ü:fake-é-secret@ñ.invalid/ü?é=fake-ü-code#ß"),
            "https://ü:[REDACTED credential]@ñ.invalid/ü?é=[REDACTED credential]#[REDACTED credential]"
        );
    }

    #[test]
    fn an_oauth_callback_does_not_print_its_code_through_debug() {
        let callback = crate::auth::Callback {
            code: Some("fake-code-ab".into()),
            error: None,
            state: Some("fake-state".into()),
        };
        for shown in [format!("{callback:?}"), format!("{callback:#?}")] {
            assert!(!shown.contains("fake-code-ab"), "{shown}");
            assert!(
                shown.contains(MARKER) && shown.contains("fake-state"),
                "{shown}"
            );
        }
        let empty = format!("{:?}", crate::auth::Callback::default());
        assert_eq!(empty, "Callback { code: None, error: None, state: None }");
    }
}
