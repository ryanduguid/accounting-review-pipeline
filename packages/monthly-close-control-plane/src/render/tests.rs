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
    review_dated(temp, name, bank, "2026-07-31", extra)
}

/// As `review`, comparing with a prior trial balance at `prior_date`.
fn review_dated(
    temp: &TempDir,
    name: &str,
    bank: &str,
    prior_date: &str,
    extra: &[&str],
) -> PathBuf {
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
        prior_date,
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

/// `text` without its whitespace, so a word broken across rows still matches.
fn letters(text: &str) -> String {
    text.split_whitespace().collect()
}

/// Panics unless every string the PDF shows lies wholly on its page, placed
/// as a page-aware reader places it: Courier advances 0.6 of the font size a
/// character.
fn assert_on_the_page(document: &lopdf::Document) {
    for page in document.get_pages().into_values() {
        let content = document.get_page_content(page);
        let (mut x, mut y, mut size, mut leading) = (0.0, 0.0, 0.0, 0.0);
        for operation in lopdf::content::Content::decode(&content)
            .unwrap()
            .operations
        {
            let number = |index: usize| operation.operands[index].as_float().unwrap();
            match operation.operator.as_str() {
                "Tf" => size = number(1),
                "TL" => leading = number(0),
                "Td" => (x, y) = (x + number(0), y + number(1)),
                "T*" => y -= leading,
                "Tj" => {
                    let shown = operation.operands[0].as_str().unwrap();
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "a row is far shorter than 2^24"
                    )]
                    let right = x + shown.len() as f32 * 0.6 * size;
                    assert!(
                        x >= 0.0 && right <= PAGE.0 && y >= 0.0 && y + size <= PAGE.1,
                        "{:?} runs from ({x}, {y}) to x = {right}, off the page",
                        String::from_utf8_lossy(shown)
                    );
                }
                _ => {}
            }
        }
    }
}

/// Each page's extracted text, which must open with `stamp`, joined without it.
fn pdf_text(bytes: &[u8], stamp: &str) -> String {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    assert_on_the_page(&document);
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
    assert!(
        rendered(&passed, "client", "FINAL")
            .ends_with("\n\nThere are no questions for this period.\n")
    );
    let pack = |stated: &str, statuses: &[&str]| {
        let exceptions = statuses
            .iter()
            .map(|status| Json::object([("status", Json::str(status))]))
            .collect();
        Json::object([
            ("overall_status", Json::str(stated)),
            ("exceptions", Json::Array(exceptions)),
        ])
    };
    assert_eq!(stamp(&pack("PASS", &[])), Ok("FINAL"));
    assert_eq!(stamp(&pack("PASS", &["PASS"])), Ok("FINAL"));
    assert_eq!(stamp(&pack("REVIEW", &["PASS", "REVIEW"])), Ok("DRAFT"));
    assert_eq!(stamp(&pack("BLOCKED", &["REVIEW", "BLOCKED"])), Ok("DRAFT"));
    for (stated, statuses) in [
        ("PASS", &["BLOCKED"][..]),
        ("PASS", &["REVIEW"]),
        ("REVIEW", &["BLOCKED"]),
        ("REVIEW", &[]),
    ] {
        assert!(
            stamp(&pack(stated, statuses)).is_err(),
            "{stated} {statuses:?}"
        );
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
    assert_eq!(letters(&pdf_text(&bytes, "DRAFT")), letters(&markdown));
    let long_word = long_word.as_bytes();
    assert_eq!(
        wrap(long_word),
        [&long_word[..COLUMNS], &long_word[COLUMNS..]]
    );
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
    for refused in [
        "日本",
        "tab\there",
        "\u{1f}",
        "\u{7f}",
        "\u{80}",
        "\u{9f}",
        "soft\u{ad}hyphen",
    ] {
        let error = pdf("DRAFT", refused).unwrap_err();
        assert!(error.contains("cannot show"), "{error}");
    }
    assert!(pdf("DRAFT", " ~\u{a0}\u{ac}\u{ae}\u{ff}").is_ok());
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

#[test]
fn a_pack_written_without_redaction_renders_nothing() {
    let temp = TempDir::new();
    let pack = review(&temp, "older", &format!("Bank {KEY}={SECRET}"), &[]);
    // A release before the redaction wrote the value itself in every file.
    let marker = format!("{}1]", crate::redact::MARKER);
    for name in viewer::PACK_NAMES {
        let path = pack.join(name);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace(&marker, SECRET)).unwrap();
    }
    assert_eq!(cli(&["view", "--pack-dir", pack.to_str().unwrap()]).0, 0);
    for audience in AUDIENCES {
        let output = temp.join(audience);
        let (code, _, error) = render_cli(&pack, audience, &output);
        assert_eq!(code, 1);
        assert!(error.contains("run the review again"), "{error}");
        assert!(!error.contains(SECRET), "{error}");
        assert!(!output.exists());
    }
}

#[test]
fn a_status_edited_to_pass_renders_nothing() {
    let temp = TempDir::new();
    let pack = review(&temp, "edited", "Bank cheque", &[]);
    for (name, from, to) in [
        (
            "close-review-pack.json",
            "\"overall_status\": \"REVIEW\"",
            "\"overall_status\": \"PASS\"",
        ),
        (
            "close-summary.md",
            "**Overall status: REVIEW**",
            "**Overall status: PASS**",
        ),
    ] {
        let path = pack.join(name);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{text}");
        fs::write(&path, text.replace(from, to)).unwrap();
    }
    assert_eq!(cli(&["view", "--pack-dir", pack.to_str().unwrap()]).0, 0);
    for audience in AUDIENCES {
        let output = temp.join(audience);
        let (code, _, error) = render_cli(&pack, audience, &output);
        assert_eq!(code, 1);
        assert!(error.contains("its exceptions make it REVIEW"), "{error}");
        assert!(!output.exists());
    }
}

#[test]
fn the_client_copy_holds_only_client_facing_text() {
    let temp = TempDir::new();
    let note = temp.join("note.json");
    fs::write(
        &note,
        r#"{"reviewer_initials": "QZ", "reviewed_on": "2026-09-01", "comment": "internal zebra remark"}"#,
    )
    .unwrap();
    let pack = review_dated(
        &temp,
        "crossing",
        "Bank cheque",
        "2026-06-30",
        &["--review-note", note.to_str().unwrap()],
    );
    let internal = rendered(&pack, "internal", "DRAFT");
    let client = rendered(&pack, "client", "DRAFT");
    let caveat = "putting this query to anyone";
    let document = viewer::verify_pack(&pack).unwrap().document;
    let query = &document.at("client_queries").as_array().unwrap()[0];
    let query_id = query.at("query_id").as_pystr().unwrap().os_text();
    for internal_only in [
        "# Monthly Close Review Pack",
        "Overall status",
        "review aid",
        "## Scope",
        "thresholds",
        "## Source evidence",
        "## Exceptions",
        "draft questions for the preparer",
        "Nothing has been sent to anyone",
        "Read and edit them",
        "exceptions above",
        caveat,
        "## Human acknowledgement",
        "QZ",
        "zebra",
        "period_variance",
        &query_id,
    ] {
        assert!(
            internal.contains(internal_only),
            "{internal_only}: {internal}"
        );
        assert!(!client.contains(internal_only), "{internal_only}: {client}");
    }
    assert!(client.starts_with("# Client queries\n"), "{client}");
    assert!(client.contains("2026-08-31"), "{client}");
    assert!(client.contains("Bank cheque"), "{client}");
    let question = query.at("question").as_pystr().unwrap().os_text();
    assert!(client.contains(&question), "{client}");
}

#[test]
fn marker_text_that_is_no_marker_or_a_pack_without_queries_is_refused() {
    for text in [
        "[REDACTED credential x]",
        "[REDACTED credential ]",
        "[REDACTED credential 1",
    ] {
        assert!(require_redacted(text, &Json::Null).is_err(), "{text}");
    }
    let markers = "[REDACTED credential 12] [quoted REDACTED credential 1]";
    assert!(require_redacted(markers, &Json::Null).is_ok());
    let error = client_markdown(&Json::object::<0>([])).unwrap_err();
    assert!(error.contains("no client-query register"), "{error}");
}

#[test]
fn no_glyph_is_placed_off_the_page() {
    let markdown = format!("| Bank {} |\n{}", "x".repeat(250), "word ".repeat(100));
    let bytes = pdf("DRAFT", &markdown).unwrap();
    assert_eq!(letters(&pdf_text(&bytes, "DRAFT")), letters(&markdown));
}
