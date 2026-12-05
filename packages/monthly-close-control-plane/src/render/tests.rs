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

/// The PDF `render` writes for `audience` into `output`.
fn pdf_path(output: &Path, audience: &str) -> PathBuf {
    output.join(if audience == "client" {
        "client-queries.pdf"
    } else {
        "close-summary.pdf"
    })
}

/// Renders `pack` for `audience` and checks the PDF's text against the
/// Markdown written beside it, returning that Markdown.
fn rendered(pack: &Path, audience: &str, stamp: &str) -> String {
    let output = PathBuf::from(format!("{}-{audience}", pack.display()));
    let (code, out, error) = render_cli(pack, audience, &output);
    assert_eq!(code, 0, "{error}");
    let pdf = pdf_path(&output, audience);
    let name = pdf.file_name().unwrap().to_str().unwrap();
    assert!(
        out.contains(&format!("the {audience} copy, stamped {stamp}, to "))
            && out.contains(&format!("{name}. FINAL")),
        "{out}"
    );
    let markdown = fs::read_to_string(pdf.with_extension("md")).unwrap();
    assert_eq!(fs::read_dir(&output).unwrap().count(), 2);
    assert_eq!(pdf_text(&fs::read(&pdf).unwrap(), stamp), words(&markdown));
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
    let temp = TempDir::new();
    let pack = review(&temp, "pack", "Bank", &[]);
    for audience in ["Client", "client ", ""] {
        let output = temp.join("out");
        let error = render(&pack, audience, &output).unwrap_err();
        assert!(error.contains("unknown audience"), "{error}");
        assert!(!output.exists());
    }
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
    let dash = review(&temp, "dash", "Motor vehicle \u{2013} fuel", &[]);
    assert!(rendered(&dash, "internal", "DRAFT").contains("Motor vehicle \u{2013} fuel"));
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

/// Text pasted from a word processor carries characters WinAnsi places at
/// 0x80 to 0x9F; each is shown, and the 5 bytes it leaves undefined are not
/// used.
#[test]
fn dashes_curly_quotes_and_the_euro_sign_are_shown() {
    let pasted = "Motor vehicle \u{2013} fuel; Director\u{2019}s loan \u{201c}A\u{201d} \u{2014} \u{20ac}5\u{2026} \u{2022} \u{2122} \u{178}";
    let bytes = pdf("DRAFT", pasted).unwrap();
    assert_eq!(pdf_text(&bytes, "DRAFT"), pasted);
    assert_eq!(
        WIN_ANSI_HIGH
            .iter()
            .filter(|&&c| c != '\0')
            .map(|&c| win_ansi(&c.to_string()).unwrap()[0])
            .collect::<Vec<_>>(),
        (0x80..=0x9f_u8)
            .filter(|byte| ![0x81, 0x8d, 0x8f, 0x90, 0x9d].contains(byte))
            .collect::<Vec<_>>()
    );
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
        let pdf = fs::read(pdf_path(&output, audience)).unwrap();
        assert!(!String::from_utf8_lossy(&pdf).contains(SECRET));
        assert!(!markdown.contains(SECRET), "{markdown}");
        assert!(markdown.contains(&format!("Bank {KEY}={}", crate::redact::MARKER)));
    }
}

/// Reviews an account named `bank`, then writes `unredacted` in place of the
/// first marker in every file, as a release before the redaction wrote the
/// typed text itself; `view` accepts that pack and `render` refuses it.
fn unredacted_pack_renders_nothing(bank: &str, unredacted: &str) {
    declared_pack_renders_nothing(bank, unredacted, None, "run the review again");
}

/// As `unredacted_pack_renders_nothing`; given `declared`, the review also
/// reads the example calculation evidence, whose `calculation_sha256` in the
/// pack is then set to `declared` with the summary's entry digest recomputed,
/// so `view` still accepts the pack. `render` refuses it with `refusal`.
fn declared_pack_renders_nothing(
    bank: &str,
    unredacted: &str,
    declared: Option<&str>,
    refusal: &str,
) {
    let temp = TempDir::new();
    let evidence = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/calculation-evidence-coal-lsl-levy.json");
    let extra: &[&str] = if declared.is_some() {
        &["--calculation-evidence", evidence.to_str().unwrap()]
    } else {
        &[]
    };
    let pack = review(&temp, "older", bank, extra);
    let files = viewer::PACK_NAMES.map(|name| pack.join(name));
    let edit = |from: &str, to: &str| {
        for path in &files {
            let text = fs::read_to_string(path).unwrap();
            fs::write(path, text.replace(from, to)).unwrap();
        }
    };
    edit(&format!("{}1]", crate::redact::MARKER), unredacted);
    if let Some(declared) = declared {
        let entry = || {
            let document = viewer::parse_json(&fs::read(&files[0]).unwrap()).unwrap();
            document
                .at("calculation_evidence")
                .at("supplied")
                .as_array()
                .unwrap()[0]
                .clone()
        };
        let before = entry();
        edit(&viewer::field(&before, "calculation_sha256"), declared);
        edit(
            &report::entry_digest(&before).unwrap(),
            &report::entry_digest(&entry()).unwrap(),
        );
    }
    assert_eq!(cli(&["view", "--pack-dir", pack.to_str().unwrap()]).0, 0);
    for audience in AUDIENCES {
        let output = temp.join(audience);
        let (code, _, error) = render_cli(&pack, audience, &output);
        assert_eq!(code, 1, "{audience}");
        assert!(error.contains(refusal), "{error}");
        assert!(!error.contains(SECRET), "{error}");
        assert!(!output.exists());
    }
}

#[test]
fn a_pack_written_without_redaction_renders_nothing() {
    unredacted_pack_renders_nothing(&format!("Bank {KEY}={SECRET}"), SECRET);
}

/// Marker text typed before a credential is not proof that it was redacted:
/// the review would have replaced the marker text and the value together.
#[test]
fn a_credential_after_typed_marker_text_renders_nothing() {
    let typed = format!("{}9]{SECRET}", crate::redact::MARKER);
    unredacted_pack_renders_nothing(&format!("Bank {KEY}={typed}"), &typed);
}

const NOT_THE_FORM: &str = "not in the form the review writes";

/// A chosen value declared as the calculation digest is no cover for itself.
#[test]
fn a_40_digit_value_declared_as_the_calculation_digest_renders_nothing() {
    let value = "0f9e8d7c6b".repeat(4);
    declared_pack_renders_nothing(&format!("Bank {value}"), &value, Some(&value), NOT_THE_FORM);
}

/// A one-letter calculation digest would hide that letter everywhere.
#[test]
fn a_one_letter_calculation_digest_exempts_nothing() {
    declared_pack_renders_nothing(
        &format!("Bank {KEY}={SECRET}"),
        SECRET,
        Some("a"),
        NOT_THE_FORM,
    );
}

#[test]
fn a_calculation_digest_of_63_or_65_digits_or_upper_case_renders_nothing() {
    let digest = "0f9e8d7c6b5a4938".repeat(4);
    for declared in [&digest[1..], &format!("{digest}0"), &digest.to_uppercase()] {
        declared_pack_renders_nothing("Bank", "", Some(declared), NOT_THE_FORM);
    }
}

/// A declared digest is exempt only as a whole word, never as part of one.
#[test]
fn a_digest_glued_inside_a_longer_word_is_no_cover() {
    let digest = "0f9e8d7c6b5a4938".repeat(4);
    for glued in [format!("{digest}Q"), format!("x_{digest}")] {
        declared_pack_renders_nothing(
            &format!("Bank {glued}"),
            &glued,
            Some(&digest),
            "run the review again",
        );
    }
}

/// Only digests and commits in the form the review writes are exempt; the
/// `unknown` commit of a build without one is accepted but exempts nothing.
#[test]
fn only_digests_and_commits_in_the_writers_form_are_exempt() {
    let digest = "0f9e8d7c6b5a4938".repeat(4);
    let commit = "0f9e8d7c6b".repeat(4);
    let nested = Json::object([("commit", Json::str(&digest))]);
    let producer = |commit: &str| Json::object([("commit", Json::str(commit))]);
    for (key, value, exempt) in [
        ("producer", producer(&commit), Some(&commit[..])),
        ("producer", producer("unknown"), None),
        ("file_sha256", Json::str(&digest), Some(&digest[..])),
        ("source_sha256", nested, Some(&digest[..])),
    ] {
        let found = digests(&Json::object([(key, value)])).unwrap();
        assert_eq!(found, Vec::from_iter(exempt.map(str::to_owned)), "{key}");
    }
    for (key, value) in [
        ("producer", producer(&digest)),
        ("producer", producer("")),
        ("producer", Json::object([("commit", Json::Null)])),
        ("file_sha256", Json::str(&commit)),
        ("file_sha256", Json::Null),
    ] {
        let error = digests(&Json::object([(key, value)])).unwrap_err();
        assert!(error.contains(NOT_THE_FORM), "{key}: {error}");
    }
}

/// Only the producer's commit is exempt: a member named `commit` anywhere
/// else, such as a calculation-evidence value, is ordinary text.
#[test]
fn a_commit_outside_the_producer_exempts_nothing() {
    let commit = "0f9e8d7c6b".repeat(4);
    let values = Json::object([("commit", Json::str(&commit))]);
    for document in [
        Json::object([("commit", Json::str(&commit))]),
        Json::object([("calculation_evidence", Json::object([("values", values)]))]),
    ] {
        assert_eq!(digests(&document).unwrap(), Vec::<String>::new());
    }
}

/// A calculation-evidence file changed since it was produced is reported in
/// the pack, which renders for both audiences: the reason quotes no digest
/// the pack does not record.
#[test]
fn a_changed_calculation_evidence_file_renders_for_both_audiences() {
    let temp = TempDir::new();
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/calculation-evidence-coal-lsl-levy.json");
    let text = fs::read_to_string(example).unwrap();
    let recorded = "08a47c17355895c1f71d6ef34a99d45f4e759332776e60784112c6bd9fdfcdd4";
    assert!(text.contains(recorded));
    let evidence = temp.join("changed.json");
    fs::write(
        &evidence,
        text.replace(recorded, &format!("1{}", &recorded[1..])),
    )
    .unwrap();
    let extra = ["--calculation-evidence", evidence.to_str().unwrap()];
    let pack = review(&temp, "changed", "Bank", &extra);
    let document = viewer::verify_pack(&pack).unwrap().document;
    let stamp = stamp(&document).unwrap();
    assert!(rendered(&pack, "internal", stamp).contains("does not match the calculation block"));
    rendered(&pack, "client", stamp);
}

/// The equity schedule, GST mapping and GST settlements the package's own
/// optional-control test gives the example balances `prior` and `current`.
fn equity_and_gst_inputs(temp: &TempDir, prior: &str, current: &str) -> [String; 3] {
    let digest = |path: &str| crate::sha256(&fs::read(path).unwrap());
    let schedule = temp.join("equity.json");
    fs::write(
        &schedule,
        format!(
            r#"{{"schema_version":1,"tenant":"Varrock Ventures Pty Ltd","opening_date":"2026-06-30",
            "closing_date":"2026-07-31","currency":"AUD","basis":"ledger_equity",
            "prior_source_sha256":"{}","current_source_sha256":"{}",
            "equity_account_ids":["900"],"complete":true,"movements":[]}}"#,
            digest(prior),
            digest(current)
        ),
    )
    .unwrap();
    let gst = temp.join("gst.csv");
    fs::write(
        &gst,
        "AccountID,GSTClass\n100,bas_excluded\n110,bas_excluded\n200,gst\n300,taxable_sales\n\
         400,creditable_purchases\n500,creditable_purchases\n900,bas_excluded\n",
    )
    .unwrap();
    let settlements = temp.join("settlements.csv");
    fs::write(&settlements, "Reference,Amount\n").unwrap();
    [schedule, gst, settlements].map(|path| path.to_str().unwrap().to_owned())
}

/// A pack of each optional shape the review writes, from the package's
/// examples: calculation evidence (the README's example command), an equity
/// schedule and a GST mapping. Each renders for both audiences.
#[test]
fn every_pack_shape_the_review_writes_renders() {
    let temp = TempDir::new();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let example = |name: &str| examples.join(name).to_str().unwrap().to_owned();
    let current = example("current_trial_balance.csv");
    let prior = example("prior_trial_balance.csv");
    let [schedule, gst, settlements] = equity_and_gst_inputs(&temp, &prior, &current);
    let evidence = example("calculation-evidence-coal-lsl-levy.json");
    for (name, section, extra) in [
        (
            "calculation",
            report::CALCULATION_EVIDENCE_HEADING,
            &[
                "--calculation-evidence",
                &evidence,
                "--require-calculation",
                "coal-lsl-levy",
            ][..],
        ),
        (
            "equity",
            "## Equity reconciliation",
            &[
                "--equity-schedule",
                &schedule,
                "--equity-currency",
                "AUD",
                "--equity-currency-evidence",
                "Fabricated report metadata: AUD",
            ],
        ),
        (
            "gst",
            "- GST reasonableness",
            &["--gst-mapping", &gst, "--gst-settlements", &settlements],
        ),
    ] {
        let pack = temp.join(name);
        let mut args = vec!["review", "--current", &current, "--prior", &prior];
        args.extend(extra);
        args.extend(["--output", pack.to_str().unwrap()]);
        let (code, _, error) = cli(&args);
        assert!(code == 0 || code == 2, "{name}: {error}");
        let document = viewer::verify_pack(&pack).unwrap().document;
        let stamp = stamp(&document).unwrap();
        assert!(
            rendered(&pack, "internal", stamp).contains(section),
            "{name}"
        );
        rendered(&pack, "client", stamp);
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
    assert_eq!(client, CLIENT_COPY);
}

/// The whole client copy of the crossing-year fixture, so a field the client
/// builder gains later fails here rather than passing a list of exclusions.
const CLIENT_COPY: &str = concat!(
    "# Client queries (DRAFT)\n",
    "\n",
    "Report date(s): 2026-08-31, compared with 2026-06-30.\n",
    "\n",
    "| Tenant | Account | Difference | Question | Evidence requested |\n",
    "| --- | --- | ---: | --- | --- |\n",
    "| Fabricated Varrock | 090 / Bank cheque | -89900.00 | What drove the year-to-date movement \
     in this account against the prior period? | The transactions or documents behind the \
     movement, and confirmation that no part of it belongs to another period. |\n",
    "| Fabricated Varrock | 300 / Capital | 89900.00 | What drove the year-to-date movement in \
     this account against the prior period? | The transactions or documents behind the movement, \
     and confirmation that no part of it belongs to another period. |\n",
);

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
    // Where the review itself leaves a marker, and where it never does.
    let marker = "[REDACTED credential 3]";
    for (text, written) in [
        (format!("| Bank {KEY}={marker} | 100.00 |"), true),
        (format!("{KEY}=\"{marker}\", next"), true),
        (format!("({KEY}={marker})."), true),
        (format!("{KEY}={marker}&token={marker}"), true),
        (format!("https://example.com/{marker}/statement.pdf"), true),
        (format!("Bearer {marker} for Xero"), true),
        (format!("{KEY}={marker}{SECRET}"), false),
        (format!("{KEY}={marker}/{SECRET}"), false),
        (format!("{KEY}={marker}.{SECRET}"), false),
        (format!("{marker}{KEY}={SECRET}"), false),
        (format!("{marker} {}", "0f9e8d7c6b5a4938".repeat(2)), false),
    ] {
        assert_eq!(
            require_redacted(&text, &Json::Null).is_ok(),
            written,
            "{text}"
        );
    }
    let error = client_markdown(&Json::object::<0>([]), "DRAFT").unwrap_err();
    assert!(error.contains("no client-query register"), "{error}");
}

#[test]
fn no_glyph_is_placed_off_the_page() {
    let markdown = format!("| Bank {} |\n{}", "x".repeat(250), "word ".repeat(100));
    let bytes = pdf("DRAFT", &markdown).unwrap();
    assert_eq!(letters(&pdf_text(&bytes, "DRAFT")), letters(&markdown));
}
