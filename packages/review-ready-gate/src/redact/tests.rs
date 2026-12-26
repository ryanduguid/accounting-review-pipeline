// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

/// `text` with `{N}` read as marker N and `\n`, `\r`, `\t` and `\u{X}` as
/// escapes.
fn expand(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text
        .replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t");
    while let Some(at) = rest.find("\\u{") {
        let close = at + rest[at..].find('}').unwrap();
        let code = u32::from_str_radix(&rest[at + 3..close], 16).unwrap();
        rest.replace_range(at..=close, &char::from_u32(code).unwrap().to_string());
    }
    while let Some(open) = rest.find('{') {
        let close = rest[open..].find('}').map(|end| open + end);
        let number = close.map(|close| &rest[open + 1..close]);
        match number.filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            Some(number) => {
                out.push_str(&rest[..open]);
                out.push_str(&format!("{MARKER}{number}]"));
                rest = rest[close.unwrap() + 1..].to_owned();
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = rest[open + 1..].to_owned();
            }
        }
    }
    out + &rest
}

/// The text a run makes of `text`, and its count, numbering from 1.
fn redacted(text: &str) -> (String, usize) {
    begin();
    let out = credentials(text);
    (out, take())
}

fn check(text: &str, expected: &str) {
    let expected = expand(expected);
    let count = expected.matches(MARKER).count();
    assert_eq!(redacted(text), (expected, count), "{text}");
}

/// The review's probe inputs and more, one per line: `input` when it is kept as
/// written, else `input => expected`. Each `|` is removed first; it splits
/// credential-shaped runs so no line of the table holds a whole one.
#[test]
fn every_probe_case_gives_its_expected_text() {
    let table = include_str!("cases.txt");
    let mut cases = 0;
    for line in table.lines().filter(|line| !line.starts_with('#')) {
        let line = line.replace('|', "");
        let (text, expected) = line.split_once(" => ").unwrap_or((&line, &line));
        check(&expand(text), expected);
        cases += 1;
    }
    assert!(cases >= 290, "{cases} cases");
}

#[test]
fn each_credential_shape_is_replaced_and_counted() {
    for (text, expected) in [
        (
            concat!("Feed token Bearer Zq7Lm2Xv", "9Rt4Kp8W pasted"),
            "Feed token Bearer {1} pasted",
        ),
        (
            "authorization: bearer  abcdefghijklmnop",
            "authorization: {1}",
        ),
        (concat!("key=AK", "IAQ7XRDW3MFB2LZK5T."), "key={1}."),
        (concat!("AS", "IAQ7XRDW3MFB2LZK5T"), "{1}"),
        (
            concat!("jwt ey", "JhbGciOiJIUzI1NiJ9.ey", "JzdWIiOiJ4In0.c2ln"),
            "jwt {1}",
        ),
        (
            concat!("jwt=ey", "JhbGciOiJIUzI1NiJ9.ey", "JzdWIiOiJ4In0.c2ln"),
            "jwt={1}",
        ),
        (
            concat!("hash 9f86d081884c7d65", "9a2feaa0c55ad015 end"),
            "hash {1} end",
        ),
        (
            concat!("Rk9_vT2-mQ8xLp4ZsW7n", "Bc1YdF6hJg3uKe0aPq5oVi8XtN2r"),
            "{1}",
        ),
        (
            concat!("ref k3j9x2m8p4q7r1", "t6v0w5y8z2a4b6c8d0"),
            "ref {1}",
        ),
        (
            concat!(
                "?sv=2026&sig=Zq7Lm2Xv9Rt4%2BKp8",
                "Wn3Hs6Jd1Fb5Gc0Ya%3D&se=1"
            ),
            "?sv=2026&sig={1}&se=1",
        ),
        // The cases table drops `|`, so a YAML literal block is tested here.
        (
            concat!("password: |+2\n    Hunt", "er22abc"),
            "password: |+2\n    {1}",
        ),
    ] {
        check(text, expected);
    }
}

#[test]
fn keyed_secrets_url_passwords_and_provider_tokens_are_replaced() {
    for (text, expected) in [
        (concat!("Bearer: Zq7Lm2Xv", "9Rt4Kp8Wn3"), "Bearer: {1}"),
        (
            concat!("https://ledger:hunt", "er2@db.example/x"),
            "https://ledger:{1}@db.example/x",
        ),
        (
            concat!("Server=db;User ID=ledger;Pass", "word=secret123;"),
            "Server=db;User ID=ledger;Password={1};",
        ),
        (concat!("Pass", "word: hunter22 noted"), "Password: {1}"),
        (
            concat!("client", "Secret=abcd", "1234efgh"),
            "clientSecret={1}",
        ),
        (
            concat!(r#"{"pass"#, r#"word":"hun\"ter22abc", "n": 1}"#),
            r#"{"password":"{1}", "n": 1}"#,
        ),
        (
            concat!("pass", "word=\"hunter22abc\nnext"),
            "password=\"{1}\nnext",
        ),
        (
            concat!("Pass", "word: hunter22abc\r\nnext line"),
            "Password: {1}\r\nnext line",
        ),
        (
            concat!("xo", "xb-123456789012-123456789012-abcdefghijklmnop"),
            "{1}",
        ),
        (
            concat!("GgrcArwV-vZkaOKEbknd", "aaFbaCNYTvKQnOQLVxMe"),
            "{1}",
        ),
        (
            concat!("9f86d081-884c7d65-9a2f", "eaa0-c55ad015-a3bf4f1b"),
            "{1}",
        ),
    ] {
        check(text, expected);
    }
}

#[test]
fn a_fully_percent_encoded_credential_is_replaced() {
    let secret = concat!("Zq7Lm2Xv9Rt4Kp8W", "n3Hs6Jd1Fb5Gc0Ya");
    let encoded: String = secret.bytes().map(|b| format!("%{b:02X}")).collect();
    check(&format!("token {encoded} end"), "token {1} end");
}

#[test]
fn each_distinct_value_keeps_its_own_number() {
    let first = concat!("9f86d081884c7d659a2f", "eaa0c55ad015");
    let second = concat!("1a86d081884c7d659a2f", "eaa0c55ad016");
    check(&format!("{first} {second} {first}"), "{1} {2} {1}");
    // A new run numbers from 1 again.
    check(second, "{1}");
}

#[test]
fn identifiers_are_kept_only_whole() {
    let hex_sample = concat!("9f86d081884c7d659a2f", "eaa0c55ad015");
    let short_hex = "9f86d081deadbeef";
    let guid = "8d1a8f4e-1b2c-4d3e-9f40-123456789abc";
    for text in [
        guid.to_owned(),
        format!("{{{}}}", guid.to_uppercase()),
        short_hex.to_owned(),
        format!("TXN_{short_hex}"),
        format!("acct:{guid}"),
        "110".to_owned(),
    ] {
        assert!(identifier(&text), "{text}");
    }
    for (idx, text) in [
        String::new(),
        "{}".to_owned(),
        hex_sample.to_owned(),
        format!("TXN_{hex_sample}"),
        concat!("Zq7Lm2Xv9Rt4Kp8W", "n3Hs6Jd1Fb5Gc0Ya").to_owned(),
        format!("TRANSACTION_{short_hex}"),
        format!("TX1_{short_hex}"),
        format!("{guid}-x"),
        format!("{short_hex} 1"),
        // A secret's key name, `key` or `bearer` is no identifier's prefix.
        concat!("pass", "word:cafe1234").to_owned(),
        "pwd:abc123".to_owned(),
        format!("key-{short_hex}"),
        format!("Bearer:{short_hex}"),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            !identifier(&text),
            "unexpected identifier match at case {idx}"
        );
    }
}

#[test]
fn identifier_columns_and_members_join() {
    for field in [
        "AccountID",
        "transaction_id",
        "items.item_id",
        "Tenant",
        "tenant",
    ] {
        assert!(joins(field), "{field}");
    }
    for field in ["Description", "Paid", "purpose", "tenants"] {
        assert!(!joins(field), "{field}");
    }
}

#[test]
fn a_marker_is_recognised_only_whole() {
    assert!(is_marker("[REDACTED credential 12]"));
    for text in [
        "[REDACTED credential ]",
        "[REDACTED credential 1",
        "[REDACTED credential x]",
        "REDACTED credential 1]",
    ] {
        assert!(!is_marker(text), "{text}");
    }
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
        "https://go.xero.com/AccountsReceivable/View.aspx?InvoiceID=8d1a8f4e-1b2c-4d3e-9f40-123456789abc",
        "TXN_8d1a8f4e-1b2c-4d3e-9f40-123456789abc",
        "Stmt-2026-07-Acct-182512-Page-3-of-7",
        "C:/Users/Client/Documents/Exports/FY2026-27/July/TrialBalance_v2_FINAL.csv",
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
        check(&text, &text);
    }
}

/// Bytes the value scans read for `unit` repeated to fill `size` bytes.
fn scan_cost(unit: &str, size: usize) -> usize {
    SCANNED.with(|count| count.set(0));
    credentials(&unit.repeat(size / unit.len()));
    SCANNED.with(Cell::get)
}

#[test]
fn value_scans_stay_linear_on_hostile_lines() {
    for unit in [
        "pass: a ",
        "pass: \"a pass: 'a pass: \\\"a ",
        "pass: a:b pass: a,b ",
        "pass:\u{2009}a pass\u{3000}: a ",
        "PIN is a PIN \u{2212} a ",
        "pass: a) ",
        "password=\\\n",
        "password: |\n",
        "Authorization: Bearer\n",
    ] {
        let (small, large) = (scan_cost(unit, 16 << 10), scan_cost(unit, 128 << 10));
        assert!(
            large <= 10 * small.max(1 << 10),
            "{unit:?}: {small} then {large}"
        );
    }
}

/// A value followed by a long run of closing brackets is trimmed in one pass:
/// a rescan of the value for each bracket cut takes minutes at 4 MiB, and one
/// pass a fraction of a second in a release build.
#[test]
fn trimming_a_run_of_closing_brackets_stays_linear() {
    let text = format!("password: Hun{}{}", "ter22abc", ")".repeat(4 << 20));
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(credentials(&text)).unwrap());
    let replaced = wait
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("trimming 4 MiB of closing brackets took over a minute");
    let kept = replaced.trim_end_matches(')');
    assert_eq!(kept, "password: [REDACTED credential 1]");
    assert_eq!(replaced.len() - kept.len(), 4 << 20);
}

/// A quoted value after a `pass` inside a digit-free unquoted value is still
/// read: the memo of digit-free values skips unquoted values only.
#[test]
fn a_quoted_value_inside_a_digit_free_value_is_read() {
    let replaced = credentials(concat!("pass: a pass: \"b x=Hun", "ter22\""));
    assert!(!replaced.contains("ter22"), "{replaced}");
}

#[test]
fn complete_and_truncated_marker_text_is_quoted_once() {
    for prefix in ["A ", "A%20"] {
        for suffix in ["12]", "12", "", "12.", "0"] {
            begin();
            let input = format!("{prefix}{MARKER}{suffix}");
            let expected = input.replace("[REDACTED", "[quoted REDACTED");
            assert_eq!(credentials(&input), expected);
            assert_eq!(take(), 0);
        }
    }
}

#[test]
fn encoded_marker_text_is_unchanged_even_when_truncated() {
    let encoded = MARKER.replace(' ', "%20");
    for suffix in ["12]", "12", "", "12.", "0"] {
        begin();
        let input = format!("{encoded}{suffix}");
        assert_eq!(credentials(&input), input);
        assert_eq!(take(), 0);
    }
}

#[test]
fn ordinary_percent_text_does_not_create_markers() {
    for text in [
        "",
        "30% of total",
        "Item%20one and two",
        "Payment 12 [review]",
    ] {
        begin();
        assert_eq!(credentials(text), text);
        assert_eq!(take(), 0);
    }
}

/// A later redactor pass skips markers issued by an earlier pass instead of
/// cutting `[REDACTED credential N]` in half at its internal space, whilst
/// still redacting percent-encoded text that imitates a marker.
#[test]
fn a_later_pass_never_cuts_an_earlier_marker() {
    let url = concat!("https://", "u1", ":", "fake-pw", "@example.invalid");
    check(&format!("token /{url}"), "token {2}:{1}@example.invalid");
    check(
        "token 1a%5BREDACTED credential 1]",
        "token {1} credential 1]",
    );
    check(
        "token 1a%5BREDACTED credential x]",
        "token {1} credential x]",
    );

    let pem = concat!(
        "token -----BEGIN ",
        "PRIVATE KEY-----\nfake-key-body\n-----END"
    );
    let alt = concat!("/1a://", "u", ":", "fake-pw", "@example.invalid");
    for sample in [
        format!("token /{url}"),
        format!("pass {alt}"),
        format!("secret is 1234/{url}"),
        format!("token={url}"),
        pem.to_owned(),
    ] {
        let (out, _) = redacted(&sample);
        assert!(
            !out.contains("fake-pw") && !out.contains("fake-key-body"),
            "{sample} => {out}"
        );
        let mut rest = out.as_str();
        while let Some(at) = rest.find(MARKER) {
            let tail = &rest[at + MARKER.len()..];
            let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
            assert!(
                digits > 0 && tail.as_bytes().get(digits) == Some(&b']'),
                "truncated marker in {sample} => {out}"
            );
            rest = &tail[digits + 1..];
        }
    }
}

#[test]
fn fast_paths_cover_percent_hex_entropy_and_length_bounds() {
    assert_eq!(percent_decoded("plain text").1, None);
    assert!(percent_decoded("100% done").1.is_some());
    assert_eq!(
        String::from_utf8(percent_decoded("%70%61%73%73=a1b2c3").0.into_owned()).unwrap(),
        "pass=a1b2c3"
    );

    let aws = ["AK", "IA", "Q7XR", "DW3M", "FB2L", "ZK5T"].concat();
    let provider = format!("gh{}_{}", "p", "ab12".repeat(5));
    let hex32 = ["9f86d081", "884c7d65", "9a2feaa0", "c55ad015"].concat();
    let hex_groups = ["9f86d081", "884c7d65", "9a2feaa0", "c55ad015"].join("-");
    let hex_with_prefix_group = format!("ab-{hex32}");
    let hex_mixed_group_hyphen = format!("{}-{}", "a1".repeat(16), "1".repeat(8));
    let hex_split_mixed = format!("{}-{}", "a".repeat(32), "1".repeat(8));
    let guid_text = ["8d1a8f4e", "1b2c", "4d3e", "9f40", "123456789abc"].join("-");
    let entropy_digits = "a1B2c3D4".repeat(4);
    let entropy_cased = "aB".repeat(16);
    let non_alnum = "!".repeat(32);

    assert!(!hex("short"));
    assert!(!hex(&format!(
        "{}{}{}",
        "1a".repeat(8),
        "!",
        "2b".repeat(8)
    )));
    assert!(hex(&hex32));
    assert!(hex(&hex_groups));
    assert!(hex(&hex_with_prefix_group));
    assert!(hex(&hex_mixed_group_hyphen));
    assert!(hex(&hex_split_mixed));
    assert!(!hex(&guid_text));

    assert!(!shaped("short", true));
    assert!(shaped(&aws, false));
    assert!(shaped(&provider, false));
    assert!(!shaped(&"a".repeat(24), false));
    assert!(!shaped(&"a".repeat(24), true));
    assert!(!shaped(&hex32, false));
    assert!(shaped(&hex32, true));
    assert!(shaped(&entropy_digits, true));
    assert!(shaped(&entropy_cased, true));
    assert!(!shaped(&non_alnum, true));
    assert!(!shaped(&guid_text, true));
    assert!(!entropy_shaped(b""));
}
