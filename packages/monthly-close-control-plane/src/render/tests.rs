// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use crate::{cli, stdio, test_support::TempDir};
use std::fs;

/// A secret the shared redaction replaces, split so no scanner flags the source.
const SECRET: &str = concat!("hunter", "22abc");
const KEY: &str = concat!("pass", "word");

fn trial_balance(temp: &TempDir, name: &str, date: &str, bank: &str, cash: u32) -> PathBuf {
    let path = temp.join(name);
    let csv = format!(
        "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\n\
         {date},Fabricated Varrock,Assets,A1,{bank},090,0.00,0.00,{cash}.00,0.00\n\
         {date},Fabricated Varrock,Equity,E1,Capital,300,0.00,0.00,0.00,{cash}.00\n"
    );
    fs::write(&path, csv).unwrap();
    path
}

fn cli(args: &[&str]) -> (i32, String, String) {
    stdio::capture(|| cli::main(args.iter().map(Into::into).collect()))
}

/// A pack from a close on which every control that runs passes, unless
/// `extra` requires one that does not run or `bank` names the account a
/// material variance raises.
fn review(temp: &TempDir, name: &str, bank: &str, extra: &[&str]) -> PathBuf {
    let prior_cash = if bank == "Bank" { 100 } else { 90_000 };
    let current = trial_balance(
        temp,
        &format!("{name}-current.csv"),
        "2026-08-31",
        bank,
        100,
    );
    let prior = trial_balance(
        temp,
        &format!("{name}-prior.csv"),
        "2026-07-31",
        bank,
        prior_cash,
    );
    let output = temp.join(name);
    let mut args = vec!["review", "--current", current.to_str().unwrap()];
    args.extend(["--prior", prior.to_str().unwrap()]);
    args.extend(extra);
    args.extend(["--output", output.to_str().unwrap()]);
    let (code, _, error) = cli(&args);
    assert!(code == 0 || code == 2, "{error}");
    output
}

fn render_cli(pack: &Path, audience: &str, output: &Path) -> (i32, String, String) {
    cli(&[
        "render",
        "--pack-dir",
        pack.to_str().unwrap(),
        "--audience",
        audience,
        "--output",
        output.to_str().unwrap(),
    ])
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Each page's extracted text, which must open with `stamp`, joined without it.
fn pdf_text(bytes: &[u8], stamp: &str) -> String {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    let pages: Vec<_> = document.get_pages().keys().copied().collect();
    assert!(!pages.is_empty());
    let mut text = String::new();
    for page in pages {
        let page_text = document.extract_text(&[page]).unwrap();
        let body = page_text.trim_start().strip_prefix(stamp);
        text.push_str(body.unwrap_or_else(|| panic!("page {page} lacks {stamp}: {page_text}")));
        text.push('\n');
    }
    words(&text)
}

/// Renders `pack` for `audience` and checks the PDF's text against the
/// Markdown written beside it, returning that Markdown.
fn rendered(pack: &Path, audience: &str, stamp: &str) -> String {
    let output = PathBuf::from(format!("{}-{audience}", pack.display()));
    let (code, out, error) = render_cli(pack, audience, &output);
    assert_eq!(code, 0, "{error}");
    assert!(
        out.contains(&format!("the {audience} copy, stamped {stamp}")),
        "{out}"
    );
    let markdown = fs::read_to_string(output.join("close-summary.md")).unwrap();
    let pdf = fs::read(output.join("close-summary.pdf")).unwrap();
    assert_eq!(pdf_text(&pdf, stamp), words(&markdown));
    markdown
}

#[test]
fn final_only_for_a_pass_and_draft_otherwise() {
    let temp = TempDir::new();
    let passed = review(&temp, "passed", "Bank", &[]);
    let held = review(
        &temp,
        "held",
        "Bank",
        &["--require-control", "account_mapping"],
    );
    rendered(&passed, "internal", "FINAL");
    rendered(&held, "internal", "DRAFT");
    for document in [
        Json::Null,
        Json::object::<0>([]),
        Json::object([("overall_status", Json::str("REVIEW"))]),
        Json::object([("overall_status", Json::int(1))]),
    ] {
        assert_eq!(stamp(&document), "DRAFT");
    }
}

#[test]
fn help_and_an_unknown_audience_follow_the_other_commands() {
    let (code, out, _) = cli(&["render", "--help"]);
    assert_eq!(code, 0);
    assert!(
        out.starts_with("usage: close-control render [-h] --pack-dir PACK_DIR"),
        "{out}"
    );
    let (code, _, error) = render_cli(Path::new("pack"), "partner", Path::new("out"));
    assert_eq!(code, 1);
    assert!(
        error.contains(
            "argument --audience: invalid choice: 'partner' (choose from 'internal', 'client')"
        ),
        "{error}"
    );
}

#[test]
fn an_unverifiable_pack_renders_nothing() {
    let temp = TempDir::new();
    let pack = review(&temp, "pack", "Bank", &[]);
    fs::remove_file(pack.join("close-summary.md")).unwrap();
    let output = temp.join("out");
    let (code, _, error) = render_cli(&pack, "client", &output);
    assert_eq!(code, 1);
    assert!(error.contains("close-summary.md"), "{error}");
    assert!(!output.exists());
}

#[test]
fn a_summary_the_font_cannot_show_or_a_used_output_writes_nothing() {
    let temp = TempDir::new();
    let pack = review(&temp, "wide", "Bank 日本", &[]);
    let output = temp.join("wide-copy");
    let (code, _, error) = render_cli(&pack, "internal", &output);
    assert_eq!(code, 1);
    assert!(error.contains("cannot show"), "{error}");
    assert!(!output.exists());
    let used = temp.join("used");
    fs::create_dir(&used).unwrap();
    let passed = review(&temp, "passed", "Bank", &[]);
    let (code, _, error) = render_cli(&passed, "internal", &used);
    assert_eq!(code, 1);
    assert!(error.contains("Output already exists"), "{error}");
    assert_eq!(fs::read_dir(&used).unwrap().count(), 0);
}

#[test]
fn the_client_copy_keeps_only_the_opening_lines_and_client_queries() {
    let temp = TempDir::new();
    let pack = review(
        &temp,
        "held",
        "Bank",
        &["--require-control", "account_mapping"],
    );
    let internal = rendered(&pack, "internal", "DRAFT");
    let client = rendered(&pack, "client", "DRAFT");
    for internal_only in [
        "## Scope",
        "## Source evidence",
        "## Exceptions",
        "thresholds",
    ] {
        assert!(internal.contains(internal_only), "{internal}");
        assert!(!client.contains(internal_only), "{client}");
    }
    assert!(
        client.starts_with("# Monthly Close Review Pack\n"),
        "{client}"
    );
    assert!(client.contains("**Overall status: REVIEW**"), "{client}");
    assert!(client.contains("## Client queries"), "{client}");
    let summary =
        "# Pack\nopening\n## Client queries\nasked\n### Detail\nhidden\n## Mystery\nnew\n";
    assert_eq!(
        audience_markdown(summary, true),
        "# Pack\nopening\n## Client queries\nasked\n"
    );
    assert_eq!(audience_markdown(summary, false), summary);
}

#[test]
fn the_pdf_text_is_the_markdown_however_lines_wrap() {
    let long_word = "x".repeat(COLUMNS + 10);
    let markdown = [
        "Café (a) \\ b".to_owned(),
        String::new(),
        "word ".repeat(100),
        long_word.clone(),
        format!("{long_word} tail end"),
    ]
    .join("\n");
    let bytes = pdf("DRAFT", &markdown).unwrap();
    assert_eq!(pdf_text(&bytes, "DRAFT"), words(&markdown));
    assert_eq!(wrap(long_word.as_bytes()), [long_word.as_bytes()]);
    assert!(
        wrap("word ".repeat(100).as_bytes())
            .iter()
            .all(|row| row.len() <= COLUMNS)
    );
    let pages = (0..ROWS * 2 + 1)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>();
    let bytes = pdf("FINAL", &pages.join("\n")).unwrap();
    assert_eq!(
        lopdf::Document::load_mem(&bytes).unwrap().get_pages().len(),
        3
    );
    assert_eq!(pdf_text(&bytes, "FINAL"), words(&pages.join(" ")));
    for refused in ["日本", "tab\there", "\u{80}"] {
        let error = pdf("DRAFT", refused).unwrap_err();
        assert!(error.contains("cannot show"), "{error}");
    }
}

#[test]
fn equal_inputs_give_equal_bytes() {
    let markdown = "# Monthly Close Review Pack\n\n**Overall status: PASS**\n";
    let first = pdf("FINAL", markdown).unwrap();
    assert_eq!(first, pdf("FINAL", markdown).unwrap());
    assert_eq!(
        crate::sha256(&first),
        "0e6f96133ccf790d345951e923131629a0ba1cbf8e269fbaa0abef710c5dd2c7"
    );
}

#[test]
fn credential_shaped_text_never_reaches_a_copy() {
    let temp = TempDir::new();
    let bank = format!("Bank {KEY}={SECRET}");
    let pack = review(&temp, "planted", &bank, &[]);
    let internal = fs::read_to_string(pack.join("close-summary.md")).unwrap();
    assert!(internal.contains(crate::redact::MARKER), "{internal}");
    for audience in AUDIENCES {
        let markdown = rendered(&pack, audience, "DRAFT");
        let output = PathBuf::from(format!("{}-{audience}", pack.display()));
        let pdf = fs::read(output.join("close-summary.pdf")).unwrap();
        assert!(!String::from_utf8_lossy(&pdf).contains(SECRET));
        assert!(!markdown.contains(SECRET), "{markdown}");
        assert!(markdown.contains(&format!("Bank {KEY}={}", crate::redact::MARKER)));
    }
}
