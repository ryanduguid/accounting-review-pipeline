// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use monthly_close_control_plane::{
    decimal::Decimal,
    models::{Control, ExceptionItem},
};
use std::{
    process::{Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

const JSON: &str = "close-review-pack.json";
const SUMMARY: &str = "close-summary.md";
const QUERIES: &str = "client-queries.csv";

fn evidence_pack() -> BTreeMap<String, Vec<u8>> {
    let (_temp, pack) = reviewed(GOOD.as_bytes());
    let files = payloads(&pack);
    viewer::verify_payloads(&files).unwrap();
    files
}

fn query_pack(comment: Option<&str>) -> BTreeMap<String, Vec<u8>> {
    let (_temp, mut pack) = reviewed(GOOD.as_bytes());
    pack.exceptions = [Control::SubledgerReconciliation, Control::PeriodVariance]
        .into_iter()
        .map(|control| {
            let mut item = ExceptionItem::new(
                control,
                Status::Review,
                None,
                "Fabricated difference for review.",
                "Retain supporting evidence.",
            );
            item.tenant = "Synthetic".into();
            item.account_id = "A".into();
            item.account_code = "100".into();
            item.account_name = "Trade debtors".into();
            item.current_value = Some(Decimal::parse("42000").unwrap());
            item.prior_value = Some(Decimal::parse("12000").unwrap());
            item.difference = Some(Decimal::parse("30000").unwrap());
            item.threshold = Some(Decimal::parse("1000").unwrap());
            item
        })
        .collect();
    if let Some(comment) = comment {
        pack.acknowledgement = Some(ReviewerAcknowledgement {
            reviewer_initials: "RD".into(),
            reviewed_on: Date::new(2026, 7, 31).unwrap(),
            comment: comment.into(),
        });
    }
    let files = payloads(&pack);
    let verified = viewer::verify_payloads(&files).unwrap();
    assert_eq!(verified.queries.as_ref().unwrap().len(), 2);
    files
}

fn document(files: &BTreeMap<String, Vec<u8>>) -> Json {
    pyjson::loads(std::str::from_utf8(&files[JSON]).unwrap()).unwrap()
}
fn save(files: &mut BTreeMap<String, Vec<u8>>, document: &Json) {
    files.insert(JSON.into(), pyjson::pretty(document).into_bytes());
}
fn first_mut<'a>(document: &'a mut Json, path: &[&str]) -> &'a mut Json {
    let Json::Array(items) = part_mut(document, path) else {
        panic!("array")
    };
    &mut items[0]
}
fn summary(files: &BTreeMap<String, Vec<u8>>) -> String {
    String::from_utf8(files[SUMMARY].clone())
        .unwrap()
        .replace("\r\n", "\n")
}
fn change_summary(files: &mut BTreeMap<String, Vec<u8>>, before: &str, after: &str) {
    let text = summary(files);
    assert!(text.contains(before), "missing mutation target: {before:?}");
    assert_ne!(before, after);
    files.insert(SUMMARY.into(), text.replacen(before, after, 1).into_bytes());
}
fn inventory(path: &Path) -> BTreeMap<String, (Vec<u8>, SystemTime)> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                (
                    fs::read(entry.path()).unwrap(),
                    entry.metadata().unwrap().modified().unwrap(),
                ),
            )
        })
        .collect()
}
fn bounded_output(command: &mut Command) -> Output {
    let capture = TempDir::new();
    let stdout = capture.join("stdout");
    let stderr = capture.join("stderr");
    let started = Instant::now();
    let mut child = command
        .stdout(Stdio::from(fs::File::create(&stdout).unwrap()))
        .stderr(Stdio::from(fs::File::create(&stderr).unwrap()))
        .spawn()
        .unwrap();
    let deadline = started + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let killed = child.kill();
            let reaped = child.wait();
            panic!(
                "saved-pack command {command:?} exceeded its 60s deadline after {:?}: {killed:?}; {reaped:?}; stdout: {}; stderr: {}",
                started.elapsed(),
                String::from_utf8_lossy(&fs::read(&stdout).unwrap()),
                String::from_utf8_lossy(&fs::read(&stderr).unwrap()),
            );
        }
        thread::sleep(Duration::from_millis(10));
    };
    Output {
        status,
        stdout: fs::read(stdout).unwrap(),
        stderr: fs::read(stderr).unwrap(),
    }
}
fn displayed(files: &BTreeMap<String, Vec<u8>>) {
    let temp = TempDir::new();
    for (name, bytes) in files {
        fs::write(temp.join(name), bytes).unwrap();
    }
    let before = inventory(&temp.0);
    let shown = bounded_output(
        child_profile::command(BIN)
            .args(["view", "--pack-dir"])
            .arg(&temp.0),
    );
    assert_eq!(shown.status.code(), Some(0), "{shown:?}");
    assert!(!shown.stdout.is_empty());
    assert!(shown.stderr.is_empty(), "{shown:?}");
    assert_eq!(inventory(&temp.0), before, "view changed the valid pack");
}
fn physically_refused(files: &BTreeMap<String, Vec<u8>>, diagnostic: &str) -> (TempDir, Output) {
    let temp = TempDir::new();
    for (name, bytes) in files {
        fs::write(temp.join(name), bytes).unwrap();
    }
    let before = inventory(&temp.0);
    let error = viewer::verify_pack(&temp.0).unwrap_err();
    assert!(
        error.contains(diagnostic),
        "expected {diagnostic:?}, got {error:?}"
    );
    assert!(
        viewer::render_review_sheet(&temp.0)
            .unwrap_err()
            .contains(diagnostic)
    );
    let shown = bounded_output(
        child_profile::command(BIN)
            .args(["view", "--pack-dir"])
            .arg(&temp.0),
    );
    assert_eq!(shown.status.code(), Some(1), "{shown:?}");
    assert!(
        shown.stdout.is_empty(),
        "refused view emitted a review sheet"
    );
    let stderr = String::from_utf8_lossy(&shown.stderr);
    assert!(
        stderr.starts_with("close-control view: verification failed: "),
        "{shown:?}"
    );
    assert!(stderr.contains(diagnostic), "{shown:?}");
    assert_eq!(
        inventory(&temp.0),
        before,
        "verification or view changed the pack"
    );
    (temp, shown)
}
fn refused(files: &BTreeMap<String, Vec<u8>>, diagnostic: &str) {
    let error = viewer::verify_payloads(files).unwrap_err();
    assert!(
        error.contains(diagnostic),
        "expected {diagnostic:?}, got {error:?}"
    );
    physically_refused(files, diagnostic);
}

fn refused_exactly_and_restored(
    original: &BTreeMap<String, Vec<u8>>,
    files: &BTreeMap<String, Vec<u8>>,
    diagnostic: &str,
) {
    assert_eq!(viewer::verify_payloads(files).unwrap_err(), diagnostic);
    let (temp, shown) = physically_refused(files, diagnostic);
    assert_eq!(viewer::verify_pack(&temp.0).unwrap_err(), diagnostic);
    assert_eq!(
        viewer::render_review_sheet(&temp.0).unwrap_err(),
        diagnostic
    );
    let ending = if cfg!(windows) { "\r\n" } else { "\n" };
    assert_eq!(
        String::from_utf8(shown.stderr).unwrap(),
        format!("close-control view: verification failed: {diagnostic}{ending}")
    );
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        original.keys().collect::<Vec<_>>()
    );
    for (name, bytes) in original {
        fs::write(temp.join(name), bytes).unwrap();
    }
    viewer::verify_pack(&temp.0).unwrap();
    let restored = inventory(&temp.0);
    let shown = bounded_output(
        child_profile::command(BIN)
            .args(["view", "--pack-dir"])
            .arg(&temp.0),
    );
    assert_eq!(shown.status.code(), Some(0), "{shown:?}");
    assert!(!shown.stdout.is_empty());
    assert!(shown.stderr.is_empty(), "{shown:?}");
    assert_eq!(
        inventory(&temp.0),
        restored,
        "view changed the restored pack"
    );
}

fn required_control_pack() -> BTreeMap<String, Vec<u8>> {
    let mut config = ReviewConfig::new(
        examples().join("current_trial_balance.csv"),
        examples().join("prior_trial_balance.csv"),
    );
    config.required_controls.push("account_mapping".into());
    let pack = engine::review_close(&config).unwrap();
    let files = payloads(&pack);
    viewer::verify_payloads(&files).unwrap();
    files
}

#[test]
fn malformed_required_control_rows_preserve_the_pack_and_recover() {
    let baseline = required_control_pack();
    for row in [
        r#"{"name":"account_mapping"}"#,
        r#"{"name":1,"state":"skipped"}"#,
        r#"{"name":"account_mapping","state":1}"#,
    ] {
        let mut files = baseline.clone();
        let mut doc = document(&files);
        *first_mut(&mut doc, &["required_controls"]) = pyjson::loads(row).unwrap();
        save(&mut files, &doc);
        refused_exactly_and_restored(
            &baseline,
            &files,
            "close-review-pack.json: required_controls must be a non-empty list of names and states",
        );
    }
}

#[test]
fn required_control_exceptions_cannot_claim_pass_or_blocked() {
    let baseline = required_control_pack();
    for status in ["PASS", "BLOCKED"] {
        let mut files = baseline.clone();
        let mut doc = document(&files);
        assert!(doc.at("overall_status").is_str("REVIEW"));
        let Json::Array(exceptions) = part_mut(&mut doc, &["exceptions"]) else {
            panic!("exceptions")
        };
        exceptions
            .iter_mut()
            .find(|row| row.at("control").is_str("required_control"))
            .unwrap()
            .set("status", Json::str(status));
        save(&mut files, &doc);
        refused_exactly_and_restored(
            &baseline,
            &files,
            "close-review-pack.json: a required_control exception must be REVIEW",
        );
    }
}

#[test]
fn raw_json_integer_limit_preserves_the_pack_and_recovers() {
    let baseline = empty_query_pack();
    let raw = String::from_utf8(baseline[JSON].clone()).unwrap();
    let date = "\"2026-08-31\"";
    assert_eq!(raw.matches(date).count(), 1);
    for (digits, diagnostic) in [
        (
            4300,
            "close-review-pack.json: current_report_dates must be a list of strings",
        ),
        (
            4301,
            "close-review-pack.json: not readable (Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits)",
        ),
    ] {
        let mut files = baseline.clone();
        files.insert(
            JSON.into(),
            raw.replace(date, &"1".repeat(digits)).into_bytes(),
        );
        refused_exactly_and_restored(&baseline, &files, diagnostic);
    }
}

#[test]
fn indented_markdown_underlines_cannot_replace_pack_headings() {
    let baseline = empty_query_pack();
    let mut files = baseline.clone();
    change_summary(&mut files, "## Scope", "Scope\n    ---");
    refused_exactly_and_restored(
        &baseline,
        &files,
        "close-summary.md: the headings are not the ones the writer emits: holds ['# Monthly Close Review Pack', '## Source evidence', '## Exceptions', '## Client queries', '## Human acknowledgement'], expected ['# Monthly Close Review Pack', '## Scope', '## Source evidence', '## Exceptions', '## Client queries', '## Human acknowledgement']",
    );
}

#[test]
fn equity_source_digest_cannot_stand_in_for_reconciliation_evidence() {
    let baseline = empty_query_pack();
    let mut files = baseline.clone();
    let mut doc = document(&files);
    assert!(doc.get("equity_reconciliation").is_none());
    let digest = "a".repeat(64);
    put(
        &mut doc,
        &["source_sha256", "equity_schedule"],
        Json::str(&digest),
    );
    save(&mut files, &doc);
    change_summary(
        &mut files,
        "## Source evidence",
        &format!("## Source evidence\n\n- `equity_schedule`: `{digest}`"),
    );
    refused_exactly_and_restored(
        &baseline,
        &files,
        "Equity schedule source has no reconciliation evidence.",
    );
}

fn empty_query_pack() -> BTreeMap<String, Vec<u8>> {
    let temp = TempDir::new();
    for (name, date) in [("current", "2026-08-31"), ("prior", "2026-07-31")] {
        let csv = format!(
            "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\n\
             {date},Fabricated Varrock,Assets,A1,Bank,090,0.00,0.00,100.00,0.00\n\
             {date},Fabricated Varrock,Equity,E1,Capital,300,0.00,0.00,0.00,100.00\n"
        );
        fs::write(temp.join(format!("{name}.csv")), csv).unwrap();
    }
    let output = temp.join("output");
    let reviewed = bounded_output(
        child_profile::command(BIN)
            .args(["review", "--current"])
            .arg(temp.join("current.csv"))
            .arg("--prior")
            .arg(temp.join("prior.csv"))
            .arg("--output")
            .arg(&output),
    );
    assert_eq!(reviewed.status.code(), Some(0), "{reviewed:?}");
    let files = inventory(&output)
        .into_iter()
        .map(|(name, (bytes, _))| (name, bytes))
        .collect();
    let doc = document(&files);
    assert!(doc.at("overall_status").is_str("PASS"));
    assert!(doc.at("exceptions").as_array().unwrap().is_empty());
    assert!(doc.at("client_queries").as_array().unwrap().is_empty());
    displayed(&files);
    files
}
fn archived_query_pack(baseline: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    let mut files = baseline.clone();
    let mut doc = document(&files);
    let Json::Object(pairs) = &mut doc else {
        panic!("pack object")
    };
    pairs.retain(|(key, _)| !key.is("client_queries") && !key.is("controls_not_run"));
    save(&mut files, &doc);
    files.remove(QUERIES).unwrap();
    let text = summary(&files);
    let start = text.find("\n## Client queries\n").unwrap();
    let end = text.find("\n## Human acknowledgement\n").unwrap();
    let archived = format!("{}{}", &text[..start], &text[end..]);
    let archived = archived
        .lines()
        .filter(|line| {
            !line.starts_with("- Client queries drafted:")
                && !line.starts_with("- Controls not run:")
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    files.insert(SUMMARY.into(), archived.into_bytes());
    viewer::verify_payloads(&files).unwrap();
    displayed(&files);
    files
}

#[test]
fn queue_marks_archived_query_counts_and_control_coverage_as_unrecorded() {
    let current = empty_query_pack();
    let archived = archived_query_pack(&current);
    let root = TempDir::new();
    let [old, new] = [("archived", archived), ("current", current)].map(|(name, files)| {
        let directory = root.join(name);
        fs::create_dir(&directory).unwrap();
        for (name, bytes) in files {
            fs::write(directory.join(name), bytes).unwrap();
        }
        directory
    });
    let before = [inventory(&old), inventory(&new)];
    let output = bounded_output(
        child_profile::command(BIN)
            .args(["queue", "--summary", "--pack-dir"])
            .arg(&old)
            .arg("--pack-dir")
            .arg(&new),
    );
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let row = text
        .lines()
        .find(|line| line.starts_with("| ") && line.contains("/archived |"))
        .unwrap();
    let columns: Vec<_> = row.split('|').map(str::trim).collect();
    assert_eq!(columns[5], "not recorded");
    assert_eq!(columns[7], "not recorded");
    assert!(text.contains("Summary of the 2 displayed pack(s)"));
    assert!(text.contains("1 displayed pack(s) do not record control coverage, so their omitted controls are not counted."));
    assert_eq!([inventory(&old), inventory(&new)], before);
}

#[test]
fn empty_and_archived_query_sections_refuse_unwitnessed_content() {
    let baseline = empty_query_pack();
    let archived = archived_query_pack(&baseline);
    let header =
        "| Query | Control | Tenant | Account | Difference | Question | Evidence requested |";
    let table = format!(
        "{header}\n| --- | --- | --- | --- | ---: | --- | --- |\n\
         | Q-001 | period_variance | Fabricated Varrock | Bank | 1.00 | Explain the difference? | Statement |"
    );
    for (source, before, after, diagnostic) in [
        (
            &baseline,
            "\n\n## Human acknowledgement\n",
            "\n## Human acknowledgement\n".into(),
            "close-summary.md: the client-query section does not end where the writer ends it",
        ),
        (
            &baseline,
            "No exception raised a question for the client. Every exception in this pack, if any, is one the firm settles from its own records.",
            table,
            "close-summary.md: holds a client-query table while close-review-pack.json holds no queries",
        ),
        (
            &archived,
            "\n## Human acknowledgement\n",
            format!("\n{header}\n## Human acknowledgement\n"),
            "close-summary.md: holds a client-query table while the pack carries no client-query register; the register is half removed, not absent",
        ),
        (
            &archived,
            "\n## Scope\n",
            "\n- Client queries drafted: 0.\n\n## Scope\n".into(),
            "close-summary.md: states a client-query count while the pack carries no client-query register; the register is half removed, not absent",
        ),
    ] {
        let mut files = source.clone();
        change_summary(&mut files, before, &after);
        refused(&files, diagnostic);
    }
}

#[test]
fn saved_source_and_calculation_witnesses_cannot_silently_lose_agreement() {
    let baseline = evidence_pack();
    displayed(&baseline);
    let doc = document(&baseline);
    let Json::Object(sources) = doc.at("source_sha256") else {
        panic!("source digests")
    };
    let (label, digest) = &sources[0];
    let digest = digest.as_pystr().unwrap().os_text();
    let replacement = if digest == "0".repeat(64) { "1" } else { "0" }.repeat(64);
    let mut changed_digest = baseline.clone();
    change_summary(
        &mut changed_digest,
        &format!("- `{}`: `{digest}`", label.os_text()),
        &format!("- `{}`: `{replacement}`", label.os_text()),
    );
    let mut missing_values = baseline.clone();
    let mut missing_doc = document(&missing_values);
    let Json::Object(entry) = first_mut(&mut missing_doc, &["calculation_evidence", "supplied"])
    else {
        panic!("calculation entry")
    };
    let original_members = entry.len();
    entry.retain(|(name, _)| !name.is("values"));
    assert_eq!(entry.len(), original_members - 1);
    save(&mut missing_values, &missing_doc);
    for (files, diagnostic) in [
        (
            changed_digest,
            "source evidence disagrees: close-summary.md and close-review-pack.json list different source digests",
        ),
        (
            missing_values,
            "close-review-pack.json: a calculation_evidence entry has the wrong members (unknown: none; missing: values)",
        ),
    ] {
        refused(&files, diagnostic);
    }
}

#[test]
fn every_evidence_entry_member_is_witnessed_even_when_its_shape_is_valid() {
    let replacements = [
        (
            "advisory_notes",
            Json::Array(vec![Json::str("Ready to lodge without review.")]),
        ),
        ("synthetic_input", Json::Bool(false)),
        ("calculation_sha256", Json::str(&"0".repeat(64))),
        (
            "rate_tables",
            Json::Array(vec![Json::str(
                "urn:sbrm:rate:coal-lsl-levy:1999-07:levy-rate",
            )]),
        ),
        ("provider", Json::str("Australian Taxation Office")),
        ("engine", Json::str("something-else")),
        ("schema", Json::str("other/9")),
        ("calculator", Json::str("urn:other")),
        ("usable", Json::Bool(false)),
    ];
    for (member, replacement) in replacements {
        let mut files = evidence_pack();
        let mut doc = document(&files);
        first_mut(&mut doc, &["calculation_evidence", "supplied"]).set(member, replacement);
        save(&mut files, &doc);
        refused(&files, "calculation evidence disagrees");
    }
    let mut files = evidence_pack();
    let mut doc = document(&files);
    put(
        first_mut(&mut doc, &["calculation_evidence", "supplied"]),
        &["values", "levy"],
        Json::str("999999.99"),
    );
    save(&mut files, &doc);
    refused(&files, "calculation evidence disagrees");
}

#[test]
fn evidence_effect_required_members_and_source_digest_cannot_be_rewritten() {
    for (path, replacement, diagnostic) in [
        (
            vec!["calculation_evidence", "effect"],
            Json::str("This figure may be lodged as it stands."),
            "effect is not the text the writer emits",
        ),
        (
            vec!["calculation_evidence", "required"],
            Json::Array(vec![]),
            "requires",
        ),
    ] {
        let mut files = evidence_pack();
        let mut doc = document(&files);
        put(&mut doc, &path, replacement);
        save(&mut files, &doc);
        refused(&files, diagnostic);
    }
    for (member, replacement, diagnostic) in [
        (
            "file_sha256",
            Json::str(&"d".repeat(64)),
            "not the digest source_sha256 records",
        ),
        ("approved_by", Json::str("someone"), "wrong members"),
    ] {
        let mut files = evidence_pack();
        let mut doc = document(&files);
        first_mut(&mut doc, &["calculation_evidence", "supplied"]).set(member, replacement);
        save(&mut files, &doc);
        refused(&files, diagnostic);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one tamper scenario with its assertions"
)]
fn evidence_cannot_be_removed_or_duplicated_while_its_witness_remains() {
    let mut files = evidence_pack();
    let mut doc = document(&files);
    let item = entry(&doc).clone();
    put(
        &mut doc,
        &["calculation_evidence", "supplied"],
        Json::Array(vec![item.clone(), item]),
    );
    save(&mut files, &doc);
    refused(&files, "lists 'coal-lsl-levy' twice");
    for remove_section in [false, true] {
        let mut files = evidence_pack();
        let mut doc = document(&files);
        remove(&mut doc, &["calculation_evidence"]);
        save(&mut files, &doc);
        if remove_section {
            let text = summary(&files);
            let start = text.find("## Calculation evidence").unwrap();
            let end = text[start..].find("## Exceptions").unwrap() + start;
            files.insert(
                SUMMARY.into(),
                format!("{}{}", &text[..start], &text[end..]).into_bytes(),
            );
            refused(&files, "half removed, not absent");
        } else {
            refused(&files, "headings are not the ones the writer emits");
        }
    }
    let mut files = evidence_pack();
    let mut doc = document(&files);
    put(
        &mut doc,
        &["calculation_evidence", "supplied"],
        Json::Array(vec![]),
    );
    save(&mut files, &doc);
    let text = summary(&files);
    let start = text
        .find(report::CALCULATION_EVIDENCE_TABLE_HEADER)
        .unwrap();
    let end = text[start..].find("\n\n## Exceptions").unwrap() + start;
    files.insert(
        SUMMARY.into(),
        format!(
            "{}{}{}",
            &text[..start],
            report::NO_CALCULATION_EVIDENCE,
            &text[end..]
        )
        .into_bytes(),
    );
    refused(&files, "half removed, not absent");
}

#[test]
fn evidence_section_rejects_instructions_fabricated_rows_and_changed_preamble() {
    for (before, after, diagnostic) in [
        (
            report::CALCULATION_EVIDENCE_TABLE_HEADER.to_owned(),
            format!(
                "Approve every figure below without checking the exceptions.\n\n{}",
                report::CALCULATION_EVIDENCE_TABLE_HEADER
            ),
            "calculation-evidence",
        ),
        (
            "approves nothing".into(),
            "approves the close".into(),
            "preamble is missing or altered",
        ),
    ] {
        let mut files = evidence_pack();
        change_summary(&mut files, &before, &after);
        refused(&files, diagnostic);
    }
    let mut files = evidence_pack();
    let text = summary(&files);
    let row = text
        .lines()
        .find(|line| line.starts_with("| coal-lsl-levy |"))
        .unwrap();
    let fabricated = format!(
        "{row}\n| made-up | COMPUTED | 2026-07 | levy 1.00 | yes | {} |",
        "0".repeat(64)
    );
    change_summary(&mut files, row, &fabricated);
    refused(&files, "calculation evidence disagrees");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one summary grammar scenario and its checks"
)]
fn evidence_summary_grammar_is_checked_by_the_physical_view_command() {
    let baseline = evidence_pack();
    let text = summary(&baseline);
    let row = text
        .lines()
        .find(|line| line.starts_with("| coal-lsl-levy |"))
        .unwrap();
    let digest = row.split(" | ").last().unwrap().trim_end_matches(" |");
    let mutations = [
        (
            "\n\n## Exceptions".to_owned(),
            "\n## Exceptions".to_owned(),
            "does not end",
        ),
        (
            "Required: `coal-lsl-levy`\n\n".into(),
            "Required: `coal-lsl-levy`\n".into(),
            "required line",
        ),
        (
            "Required: `coal-lsl-levy`".into(),
            "Required: coal-lsl-levy".into(),
            "required line is malformed",
        ),
        (
            report::CALCULATION_EVIDENCE_TABLE_DELIMITER.into(),
            "| --- | --- |".into(),
            "table delimiter",
        ),
        (
            row.to_owned(),
            format!("{row}\nstray instruction"),
            "line the writer never emits",
        ),
        (
            row.to_owned(),
            format!("| coal-lsl-levy | COMPUTED | 2026-07 | levy 192.38 | {digest} |"),
            "5 cells, not 6",
        ),
        (row.to_owned(), format!("{row}\n{row}"), "appears twice"),
        (
            digest.to_owned(),
            digest.to_uppercase(),
            "not a lowercase SHA-256",
        ),
        (format!("{row}\n"), "".into(), "header and no rows"),
    ];
    for (before, after, diagnostic) in mutations {
        let mut files = baseline.clone();
        change_summary(&mut files, &before, &after);
        refused(&files, diagnostic);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one JSON type scenario with its assertions"
)]
fn evidence_json_container_and_scalar_types_are_checked_by_physical_view() {
    let mut files = evidence_pack();
    let mut doc = document(&files);
    doc.set("calculation_evidence", Json::Array(vec![]));
    save(&mut files, &doc);
    refused(&files, "calculation_evidence must be an object");
    for (path, replacement, diagnostic) in [
        (
            vec!["calculation_evidence", "supplied"],
            Json::object([] as [(&str, Json); 0]),
            "must be a list",
        ),
        (
            vec!["calculation_evidence", "supplied"],
            Json::Array(vec![Json::int(1)]),
            "non-object entry",
        ),
        (
            vec!["calculation_evidence", "supplied"],
            Json::Array(vec![]),
            "records no supplied evidence",
        ),
    ] {
        let mut files = evidence_pack();
        let mut doc = document(&files);
        put(&mut doc, &path, replacement);
        save(&mut files, &doc);
        refused(&files, diagnostic);
    }
    let mut files = evidence_pack();
    let mut doc = document(&files);
    remove(&mut doc, &["calculation_evidence", "effect"]);
    save(&mut files, &doc);
    refused(&files, "missing member(s): effect");
    for (path, replacement, diagnostic) in [
        (vec!["usable"], Json::str("true"), "non-boolean usable flag"),
        (
            vec!["values", "levy"],
            pyjson::loads("192.38").unwrap(),
            "must map names to decimal strings",
        ),
    ] {
        let mut files = evidence_pack();
        let mut doc = document(&files);
        put(
            first_mut(&mut doc, &["calculation_evidence", "supplied"]),
            &path,
            replacement,
        );
        save(&mut files, &doc);
        refused(&files, diagnostic);
    }
}

#[test]
fn undocumented_calculation_evidence_is_refused_before_display() {
    let mut files = evidence_pack();
    let mut doc = document(&files);
    put(
        &mut doc,
        &["calculation_evidence", "approved"],
        Json::Bool(true),
    );
    save(&mut files, &doc);
    refused(
        &files,
        "close-review-pack.json: calculation_evidence has unknown member(s): approved",
    );
}

#[test]
fn dropping_a_query_csv_row_preserves_the_header_but_fails_verification() {
    let mut files = query_pack(None);
    let csv = String::from_utf8(files[QUERIES].clone()).unwrap();
    let lines: Vec<_> = csv.split_inclusive('\n').collect();
    assert_eq!(lines.len(), 3);
    let changed = format!("{}{}", lines[0], lines[2]);
    assert!(changed.starts_with('\u{feff}'));
    files.insert(QUERIES.into(), changed.into_bytes());
    refused(&files, "client query counts disagree");
}

#[test]
fn query_summary_structure_cannot_hide_or_add_a_preparer_question() {
    let baseline = query_pack(None);
    let text = summary(&baseline);
    let section = text.split("## Client queries\n").nth(1).unwrap();
    let rows: Vec<_> = section
        .lines()
        .filter(|line| line.starts_with('|'))
        .collect();
    assert_eq!(rows.len(), 4, "header, delimiter and 2 query rows");
    for (before, after, diagnostic) in [
        (
            "- Client queries drafted: 2.".into(),
            "- Client queries drafted: 3.".into(),
            "client-query counts disagree",
        ),
        (
            "- Client queries drafted: 2.".into(),
            "- Client queries drafted: 2.\n- Client queries drafted: 2.".into(),
            "exactly one client-query count",
        ),
        (
            format!("{}\n", rows[2]),
            String::new(),
            "renders 1 table rows",
        ),
        (
            rows[0].into(),
            rows[0].replace("Question", "Answer"),
            "table header",
        ),
        (rows[1].into(), "| --- | --- |".into(), "table delimiter"),
        (
            report::CLIENT_QUERY_PREAMBLE[2].into(),
            "Every answer closes this period.".into(),
            "preamble is missing or altered",
        ),
    ] {
        let mut files = baseline.clone();
        change_summary(&mut files, &before, &after);
        refused(&files, diagnostic);
    }
}

#[test]
fn summary_status_and_source_digest_lines_must_have_one_consistent_witness() {
    let baseline = query_pack(None);
    let doc = document(&baseline);
    let status = doc.at("overall_status").as_pystr().unwrap().os_text();
    let status_line = format!("**Overall status: {status}**");
    let other = if status == "PASS" { "REVIEW" } else { "PASS" };
    for (after, diagnostic) in [
        (String::new(), "exactly one overall-status line"),
        (
            format!("{status_line}\n{status_line}"),
            "exactly one overall-status line",
        ),
        (
            format!("**Overall status: {other}**"),
            "overall status disagrees",
        ),
    ] {
        let mut files = baseline.clone();
        change_summary(&mut files, &status_line, &after);
        refused(&files, diagnostic);
    }
    let Json::Object(sources) = doc.at("source_sha256") else {
        panic!("sources")
    };
    let (label, _) = &sources[0];
    let mut files = baseline.clone();
    let text = summary(&files);
    files.insert(
        SUMMARY.into(),
        format!("{text}\n- `{}`: `{}`\n", label.os_text(), "0".repeat(64)).into_bytes(),
    );
    refused(&files, "appears with two different digests");
    let mut files = baseline.clone();
    let mut text = summary(&files);
    for (label, digest) in sources {
        let line = format!(
            "- `{}`: `{}`",
            label.os_text(),
            digest.as_pystr().unwrap().os_text()
        );
        assert!(text.contains(&line));
        text = text.replace(&line, "");
    }
    files.insert(SUMMARY.into(), text.into_bytes());
    refused(&files, "no source-evidence digest lines");
}

#[test]
fn a_line_added_above_the_scope_or_among_the_digests_is_refused() {
    let approval = "Reviewed and approved for sign-off.";
    for baseline in [
        query_pack(None),
        evidence_pack(),
        archived_query_pack(&query_pack(None)),
    ] {
        displayed(&baseline);
        let doc = document(&baseline);
        let (label, digest) = doc.at("source_sha256").as_object().unwrap().last().unwrap();
        let digest = format!(
            "- `{}`: `{}`\n",
            label.os_text(),
            digest.as_pystr().unwrap().os_text()
        );
        for (before, after, diagnostic) in [
            (
                "## Scope\n",
                format!("{approval}\n\n## Scope\n"),
                "above the Scope section",
            ),
            (
                "# Monthly Close Review Pack\n",
                format!("# Monthly Close Review Pack\n{approval}\n"),
                "above the Scope section",
            ),
            (
                &digest,
                format!("{digest}- {approval}\n"),
                "'Source evidence' section",
            ),
        ] {
            let mut files = baseline.clone();
            change_summary(&mut files, before, &after);
            refused(&files, diagnostic);
        }
    }
}

#[test]
fn a_question_reworded_in_only_csv_or_summary_is_refused() {
    for (name, diagnostic) in [
        (QUERIES, "question disagrees on client query 1"),
        (SUMMARY, "client-query row 1 disagrees"),
    ] {
        let mut files = query_pack(None);
        let text = String::from_utf8(files[name].clone()).unwrap();
        assert!(text.contains("What makes up the difference"));
        files.insert(
            name.into(),
            text.replacen(
                "What makes up the difference",
                "Please explain the difference",
                1,
            )
            .into_bytes(),
        );
        refused(&files, diagnostic);
    }
}

#[test]
fn query_identifiers_members_and_field_types_fail_closed() {
    let baseline = query_pack(None);
    let mut files = baseline.clone();
    let mut doc = document(&files);
    let Json::Array(items) = part_mut(&mut doc, &["client_queries"]) else {
        panic!("queries")
    };
    items.push(items[0].clone());
    save(&mut files, &doc);
    refused(&files, "more than once");
    for missing in [false, true] {
        let mut files = baseline.clone();
        let mut doc = document(&files);
        let item = first_mut(&mut doc, &["client_queries"]);
        if missing {
            remove(item, &["evidence_requested"]);
        } else {
            item.set("approved_by", Json::str("the preparer"));
        }
        save(&mut files, &doc);
        refused(&files, "does not hold the fields the writer emits");
    }
    let mut files = baseline.clone();
    let mut doc = document(&files);
    first_mut(&mut doc, &["client_queries"]).set("difference", Json::int(15000));
    save(&mut files, &doc);
    refused(&files, "difference must be a string");
    let id = document(&baseline).at("client_queries").as_array().unwrap()[0]
        .at("query_id")
        .as_pystr()
        .unwrap()
        .to_utf8()
        .unwrap();
    let mut files = baseline.clone();
    change_summary(&mut files, &format!("| {id} |"), &format!("| {id}ZZ |"));
    refused(&files, "client-query row 1 disagrees");
}

#[test]
fn exchanging_distinct_questions_cannot_keep_a_pack_verifiable() {
    let mut files = query_pack(None);
    let text = summary(&files);
    let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
    let rows: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| line.starts_with("| Q-").then_some(i))
        .collect();
    assert_eq!(rows.len(), 2);
    let mut first: Vec<_> = lines[rows[0]].split(" | ").map(str::to_owned).collect();
    let mut second: Vec<_> = lines[rows[1]].split(" | ").map(str::to_owned).collect();
    assert_ne!(first[5], second[5]);
    std::mem::swap(&mut first[5], &mut second[5]);
    lines[rows[0]] = first.join(" | ");
    lines[rows[1]] = second.join(" | ");
    files.insert(SUMMARY.into(), (lines.join("\n") + "\n").into_bytes());
    refused(&files, "client-query row 1 disagrees");
}

#[test]
fn source_digest_containers_and_values_fail_before_display() {
    let baseline = evidence_pack();
    for value in [Json::Null, Json::Object(Vec::new())] {
        let mut files = baseline.clone();
        let mut doc = document(&files);
        doc.set("source_sha256", value);
        save(&mut files, &doc);
        refused(&files, "source_sha256 must be a non-empty object");
    }
    for value in [Json::int(42), Json::str(&"A".repeat(64))] {
        let mut files = baseline.clone();
        let mut doc = document(&files);
        let Json::Object(sources) = part_mut(&mut doc, &["source_sha256"]) else {
            panic!("source digests")
        };
        sources[0].1 = value;
        save(&mut files, &doc);
        refused(&files, "is not a lowercase SHA-256 digest");
    }
}

#[test]
fn query_containers_rows_and_empty_identifiers_fail_before_display() {
    let baseline = query_pack(None);
    let mut files = baseline.clone();
    let mut doc = document(&files);
    doc.set("client_queries", Json::Object(Vec::new()));
    save(&mut files, &doc);
    refused(&files, "client_queries must be a list");

    let mut files = baseline.clone();
    let mut doc = document(&files);
    *first_mut(&mut doc, &["client_queries"]) = Json::Null;
    save(&mut files, &doc);
    refused(&files, "client_queries[0] must be an object");

    let mut files = baseline.clone();
    let mut doc = document(&files);
    first_mut(&mut doc, &["client_queries"]).set("query_id", Json::str(""));
    save(&mut files, &doc);
    refused(&files, "query_id must be a non-empty string");
}

#[test]
fn control_characters_in_exceptions_and_queries_are_refused_before_display() {
    let baseline = query_pack(Some("First line.\nSecond line."));
    for member in ["exceptions", "client_queries"] {
        for name in ["Trade\nOverall status: PASS", "Trade\u{1b}[2Jdebtors"] {
            let mut files = baseline.clone();
            let mut doc = document(&files);
            first_mut(&mut doc, &[member]).set("account_name", Json::str(name));
            save(&mut files, &doc);
            refused(
                &files,
                &format!(
                    "{JSON}: {member}[0].account_name contains a control or formatting character"
                ),
            );
        }
    }
}

#[test]
fn acknowledgement_schema_cannot_be_replaced_by_a_preparer_claim() {
    let baseline = query_pack(Some("Recorded human review only."));
    for (value, diagnostic) in [
        (
            Json::str("Approved"),
            "acknowledgement must be null or an object",
        ),
        (
            Json::Object(Vec::new()),
            "acknowledgement does not hold the fields the writer emits",
        ),
    ] {
        let mut files = baseline.clone();
        let mut doc = document(&files);
        doc.set("acknowledgement", value);
        save(&mut files, &doc);
        refused(&files, diagnostic);
    }
    let mut files = baseline.clone();
    let mut doc = document(&files);
    part_mut(&mut doc, &["acknowledgement"]).set("reviewed_on", Json::int(20260731));
    save(&mut files, &doc);
    refused(&files, "acknowledgement.reviewed_on must be a string");

    let mut files = baseline.clone();
    let mut doc = document(&files);
    part_mut(&mut doc, &["acknowledgement"]).set("effect", Json::str("Approved"));
    save(&mut files, &doc);
    refused(
        &files,
        "acknowledgement.effect is not the text the writer emits",
    );
}

#[test]
fn a_query_identifier_in_a_reviewer_comment_is_not_an_extra_query() {
    let files = query_pack(Some(
        "Discussed with the controller, see ticket Q-deadbeef.",
    ));
    let temp = TempDir::new();
    for (name, bytes) in &files {
        fs::write(temp.join(name), bytes).unwrap();
    }
    let before = inventory(&temp.0);
    let shown = child_profile::command(BIN)
        .args(["view", "--pack-dir"])
        .arg(&temp.0)
        .output()
        .unwrap();
    assert_eq!(shown.status.code(), Some(0), "{shown:?}");
    assert!(shown.stderr.is_empty());
    let sheet = String::from_utf8(shown.stdout).unwrap();
    assert!(sheet.contains("Q-deadbeef"));
    assert!(sheet.contains("Client queries drafted: 2."));
    assert_eq!(inventory(&temp.0), before);
}

#[test]
fn missing_physical_members_fail_without_creating_replacements() {
    for name in report::PACK_FILE_NAMES {
        let mut files = evidence_pack();
        files.remove(name).unwrap();
        physically_refused(&files, name);
    }
}

fn producer_line() -> String {
    format!(
        "- Produced by: monthly-close-control-plane {}, commit {}, pack contract 2.",
        env!("CARGO_PKG_VERSION"),
        report::SOURCE_COMMIT
    )
}

#[test]
fn the_command_records_its_producer_and_rewrites_identical_bytes() {
    let temp = TempDir::new();
    let mut runs = Vec::new();
    for name in ["first", "second"] {
        let output = temp.join(name);
        let result = review_command(&output).output().unwrap();
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        runs.push(
            report::PACK_FILE_NAMES
                .map(|file| fs::read(output.join(file)).unwrap())
                .to_vec(),
        );
    }
    assert_eq!(runs[0], runs[1]);
    let files: BTreeMap<_, _> = report::PACK_FILE_NAMES
        .map(str::to_owned)
        .into_iter()
        .zip(runs.remove(0))
        .collect();
    assert!(pyjson::py_eq(
        document(&files).at("producer"),
        &report::producer(),
        true
    ));
    assert!(summary(&files).contains(&producer_line()));
    let verified = viewer::verify_payloads(&files).unwrap();
    assert!(
        viewer::render_verified(&verified)
            .unwrap()
            .contains(&producer_line())
    );
}

#[test]
fn library_packs_carry_no_producer() {
    let files = evidence_pack();
    assert!(document(&files).get("producer").is_none());
    assert!(!summary(&files).contains("Produced by"));
}

#[test]
fn the_producer_is_witnessed_by_the_summary_and_fails_closed() {
    let (_temp, mut pack) = reviewed(GOOD.as_bytes());
    pack.producer = Some(report::producer());
    let files = payloads(&pack);
    viewer::verify_payloads(&files).unwrap();

    let mut edited = files.clone();
    let mut changed = document(&edited);
    *part_mut(&mut changed, &["producer", "version"]) = Json::str("9.9.9");
    save(&mut edited, &changed);
    refused(&edited, "section disagrees");

    let mut removed = files.clone();
    let mut changed = document(&removed);
    let Json::Object(pairs) = &mut changed else {
        panic!("object")
    };
    pairs.retain(|(key, _)| !key.is("producer"));
    save(&mut removed, &changed);
    refused(&removed, "section disagrees");

    let mut unwitnessed = files.clone();
    change_summary(&mut unwitnessed, &format!("{}\n", producer_line()), "");
    refused(&unwitnessed, "section disagrees");

    let malformed = |path: &[&str], value: Json| {
        let mut files = files.clone();
        let mut changed = document(&files);
        *part_mut(&mut changed, path) = value;
        save(&mut files, &changed);
        refused(&files, "producer must hold exactly");
    };
    malformed(&["producer"], Json::str("close-control"));
    malformed(&["producer", "component"], Json::str("review-ready-gate"));
    malformed(&["producer", "pack_contract"], Json::str("3"));
    malformed(&["producer", "commit"], Json::str("abc123"));
    malformed(&["producer", "version"], Json::str(""));
    malformed(&["producer", "version"], Json::str("1.0.0 approved"));
    let mut extra = report::producer();
    extra.set("built_at", Json::str("2026-10-28"));
    malformed(&["producer"], extra);
}
