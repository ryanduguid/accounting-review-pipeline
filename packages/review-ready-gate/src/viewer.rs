// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Read-only verification of the three witnesses of a readiness run.
//!
//! Policy for legacy packs without `redacted_credentials`: `verify_pack()` is a
//! read-only integrity check over already-persisted artefacts and does not
//! rewrite persisted bytes. Credential redaction happens at ingestion (`loader`,
//! `engine`, `documents`) before persistence.
use crate::{
    Result,
    decimal::Decimal,
    engine, isodate,
    loader::json_text,
    models::*,
    profiles, publication, pycsv,
    pyjson::{self, Json, LoadError, PyStr},
    pypath, pytext,
    report::{
        self, ACKNOWLEDGEMENT_EFFECT, CSV_FIELDS, CSV_FIELDS_WITH_EVIDENCE, PACK_NAMES,
        REVIEW_BOUNDARY,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const JSON_NAME: &str = "readiness-pack.json";
const SUMMARY_NAME: &str = "readiness-summary.md";
const CSV_NAME: &str = "findings.csv";
const JSON_MEMBERS: [&str; 9] = [
    "acknowledgement",
    "engagement_type",
    "findings",
    "overall_status",
    "period_end",
    "preparer_initials",
    "review_boundary",
    "source_sha256",
    "thresholds",
];
const OPTIONAL_MEMBERS: [&str; 4] = [
    "controls_not_run",
    "producer",
    "redacted_credentials",
    "required_controls",
];
const PRODUCER_FIELDS: [&str; 4] = ["commit", "component", "pack_contract", "version"];
const FINDING_HEADER: &str = "| Status | Code | Slot | Repeat | Reason |";
const FINDING_DIVIDER: &str = "| --- | --- | --- | --- | --- |";
const FINDING_HEADER_EVIDENCE: &str = "| Status | Code | Slot | Repeat | Reason | Evidence |";
const FINDING_DIVIDER_EVIDENCE: &str = "| --- | --- | --- | --- | --- | --- |";

fn parse_evidence_links(index: usize, value: &Json) -> Result<Vec<EvidenceLink>> {
    let items = value
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            format!("{JSON_NAME}: findings[{index}].evidence must be a non-empty list")
        })?;
    let mut links = Vec::with_capacity(items.len());
    for (j, entry) in items.iter().enumerate() {
        if !entry.has_exact_keys(&["file", "sha256", "locator"]) {
            return Err(format!(
                "{JSON_NAME}: findings[{index}].evidence[{j}] must hold exactly file, sha256 and locator"
            ));
        }
        let file = string(entry.at("file")).ok_or_else(|| {
            format!("{JSON_NAME}: findings[{index}].evidence[{j}].file must be a string")
        })?;
        report::validate_evidence_file(&file).map_err(|reason| {
            format!("{JSON_NAME}: findings[{index}].evidence[{j}].file {reason}")
        })?;
        let sha256 = string(entry.at("sha256")).filter(|s| digest(s)).ok_or_else(|| {
            format!(
                "{JSON_NAME}: findings[{index}].evidence[{j}].sha256 is not a lowercase SHA-256 digest"
            )
        })?;
        let locator = string(entry.at("locator"))
            .filter(|s| !pytext::strip(s).is_empty() && !pytext::control_or_format(s, false))
            .ok_or_else(|| {
                format!(
                    "{JSON_NAME}: findings[{index}].evidence[{j}].locator must be a non-empty string"
                )
            })?;
        links.push(EvidenceLink {
            file,
            sha256,
            locator,
        });
    }
    Ok(links)
}

fn finding_links(item: &Json, index: usize) -> Result<Vec<EvidenceLink>> {
    item.get("evidence")
        .map_or_else(|| Ok(Vec::new()), |ev| parse_evidence_links(index, ev))
}

use crate::loader::json_text as string;
fn value_repr(value: &Json) -> String {
    match value {
        Json::Str(s) => pytext::repr_code_points(&s.0),
        Json::Bool(true) => "True".into(),
        Json::Bool(false) => "False".into(),
        Json::Null => "None".into(),
        _ => pyjson::dumps(value, true),
    }
}
fn list_repr(mut keys: Vec<PyStr>) -> String {
    keys.sort();
    format!(
        "[{}]",
        keys.iter()
            .map(|s| pytext::repr_code_points(&s.0))
            .collect::<Vec<_>>()
            .join(", ")
    )
}
pub(crate) fn parse_json(payload: &[u8]) -> Result<Json> {
    let text = std::str::from_utf8(payload).map_err(|_| format!("{JSON_NAME}: not valid UTF-8"))?;
    let document = pyjson::loads(text).map_err(|e| match e {
        LoadError::DuplicateKey(key) => format!(
            "{JSON_NAME}: member {} appears more than once",
            pytext::repr_code_points(&key.0)
        ),
        LoadError::Invalid => format!("{JSON_NAME}: not valid JSON (invalid JSON)"),
        LoadError::Crash(msg) if msg.contains("Recursion") || msg.contains("recursion") => {
            format!("{JSON_NAME}: nested too deeply to read")
        }
        LoadError::Crash(msg) => format!("{JSON_NAME}: not readable ({msg})"),
    })?;
    verify_top_level(&document)?;
    Ok(document)
}

pub(crate) fn verify_top_level(document: &Json) -> Result<()> {
    let Json::Object(pairs) = document else {
        return Err(format!("{JSON_NAME}: top level must be a JSON object"));
    };
    let mut members = BTreeSet::new();
    for (key, _) in pairs {
        if !members.insert(key.os_text()) {
            return Err(format!(
                "{JSON_NAME}: member {} appears more than once",
                pytext::repr_code_points(&key.0)
            ));
        }
    }
    let unknown: Vec<_> = members
        .iter()
        .filter(|s| !JSON_MEMBERS.contains(&s.as_str()) && !OPTIONAL_MEMBERS.contains(&s.as_str()))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "{JSON_NAME}: unknown top-level member(s): {}",
            unknown.join(", ")
        ));
    }
    let mut missing: Vec<_> = JSON_MEMBERS
        .iter()
        .filter(|&&s| !members.contains(s))
        .copied()
        .collect();
    missing.sort();
    if !missing.is_empty() {
        return Err(format!(
            "{JSON_NAME}: missing top-level member(s): {}",
            missing.join(", ")
        ));
    }
    Ok(())
}
fn threshold(value: &Json) -> Result<Decimal> {
    let text = string(value)
        .ok_or_else(|| format!("{JSON_NAME}: thresholds.tieout_tolerance must be a string"))?;
    let value = Decimal::parse(&text).map_err(|_| {
        format!(
            "{JSON_NAME}: thresholds.tieout_tolerance is not a decimal: {}",
            pytext::repr(&text)
        )
    })?;
    if !value.is_finite() || value < Decimal::zero() {
        return Err(format!(
            "{JSON_NAME}: thresholds.tieout_tolerance must be finite and non-negative"
        ));
    }
    Ok(value)
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn verify_producer(producer: &Json) -> Result<()> {
    let text = |key| {
        producer
            .get(key)
            .and_then(Json::as_pystr)
            .map(PyStr::os_text)
    };
    let version = text("version").unwrap_or_default();
    if !producer.has_exact_keys(&PRODUCER_FIELDS)
        || text("component").as_deref() != Some(report::COMPONENT)
        || text("pack_contract").as_deref() != Some(report::PACK_CONTRACT)
        || !text("commit").is_some_and(|c| c == "unknown" || report::is_commit(&c))
        || version.is_empty()
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
    {
        return Err(format!(
            "{JSON_NAME}: producer must hold exactly {}, naming {} and pack contract {} with a version and a full commit or unknown",
            PRODUCER_FIELDS.join(", "),
            report::COMPONENT,
            report::PACK_CONTRACT
        ));
    }
    Ok(())
}
#[expect(
    clippy::too_many_lines,
    reason = "checks every review pack field in schema order"
)]
pub(crate) fn verify_schema(document: &Json) -> Result<()> {
    if let Some(producer) = document.get("producer") {
        verify_producer(producer)?;
    }
    if let Some(count) = document.get("redacted_credentials")
        && !count
            .as_plain_int()
            .is_some_and(|n| n.sign() == num_bigint::Sign::Plus)
    {
        return Err(format!(
            "{JSON_NAME}: redacted_credentials must be a positive integer"
        ));
    }
    let status = document.at("overall_status");
    if !["READY", "NOT_READY", "BLOCKED"]
        .iter()
        .any(|s| status.is_str(s))
    {
        return Err(format!(
            "{JSON_NAME}: overall_status must be one of READY, NOT_READY, BLOCKED; got {}",
            value_repr(status)
        ));
    }
    let engagement = document.at("engagement_type");
    if !["bas", "ias", "month_end", "year_end"]
        .iter()
        .any(|s| engagement.is_str(s))
    {
        return Err(format!(
            "{JSON_NAME}: engagement_type must be one of bas, ias, month_end, year_end; got {}",
            value_repr(engagement)
        ));
    }
    for member in ["period_end", "preparer_initials", "review_boundary"] {
        if string(document.at(member)).is_none() {
            return Err(format!("{JSON_NAME}: {member} must be a string"));
        }
    }
    if !document.at("review_boundary").is_str(REVIEW_BOUNDARY) {
        return Err(format!(
            "{JSON_NAME}: review_boundary does not match the written contract"
        ));
    }
    let thresholds = document.at("thresholds");
    if !thresholds.has_exact_keys(&["tieout_tolerance"]) {
        return Err(format!(
            "{JSON_NAME}: thresholds must hold exactly tieout_tolerance"
        ));
    }
    threshold(thresholds.at("tieout_tolerance"))?;
    let Json::Object(sources) = document.at("source_sha256") else {
        return Err(format!("{JSON_NAME}: source_sha256 must be an object"));
    };
    for (label, info) in sources {
        if label.to_utf8().is_none() {
            return Err(format!(
                "{JSON_NAME}: source_sha256 key is not valid Unicode"
            ));
        }
        let label = pytext::repr_code_points(&label.0);
        if !info.has_exact_keys(&["filename", "sha256"]) {
            return Err(format!(
                "{JSON_NAME}: source_sha256[{label}] must hold exactly filename and sha256"
            ));
        }
        if string(info.at("filename")).is_none_or(|s| s.is_empty()) {
            return Err(format!(
                "{JSON_NAME}: source_sha256[{label}].filename must be a non-empty string"
            ));
        }
        if json_text(info.at("sha256")).is_none_or(|s| !digest(&s)) {
            return Err(format!(
                "{JSON_NAME}: source_sha256[{label}].sha256 is not a lowercase SHA-256 digest"
            ));
        }
    }
    let ack = document.at("acknowledgement");
    if !matches!(ack, Json::Null) {
        if !ack.has_exact_keys(&["reviewer_initials", "reviewed_on", "comment", "effect"]) {
            return Err(format!(
                "{JSON_NAME}: acknowledgement must be null or hold exactly comment, effect, reviewed_on, reviewer_initials"
            ));
        }
        for key in ["comment", "effect", "reviewed_on", "reviewer_initials"] {
            if string(ack.at(key)).is_none() {
                return Err(format!(
                    "{JSON_NAME}: acknowledgement.{key} must be a string"
                ));
            }
        }
        if !ack.at("effect").is_str(ACKNOWLEDGEMENT_EFFECT) {
            return Err(format!(
                "{JSON_NAME}: acknowledgement.effect disagrees with the written contract"
            ));
        }
    }
    let Json::Array(findings) = document.at("findings") else {
        return Err(format!("{JSON_NAME}: findings must be a list"));
    };
    for (i, item) in findings.iter().enumerate() {
        let Json::Object(pairs) = item else {
            return Err(format!("{JSON_NAME}: findings[{i}] must be an object"));
        };
        if !item.has_exact_keys(&CSV_FIELDS)
            && !item.has_exact_keys(&[&CSV_FIELDS[..], &["evidence"]].concat())
        {
            return Err(format!(
                "{JSON_NAME}: findings[{i}] does not hold the fields the writer emits: holds {}, expected {}",
                list_repr(pairs.iter().map(|(k, _)| k.clone()).collect()),
                list_repr(CSV_FIELDS.iter().map(|s| (*s).into()).collect())
            ));
        }
        if let Some(ev) = item.get("evidence") {
            parse_evidence_links(i, ev)?;
        }
        if !["NOT_READY", "BLOCKED"]
            .iter()
            .any(|s| item.at("status").is_str(s))
        {
            return Err(format!(
                "{JSON_NAME}: findings[{i}].status is not a finding status"
            ));
        }
    }
    if let Some(controls) = document.get("controls_not_run") {
        let Json::Array(controls) = controls else {
            return Err(format!("{JSON_NAME}: controls_not_run must be a list"));
        };
        for (i, c) in controls.iter().enumerate() {
            if !c.has_exact_keys(&["slot", "filename", "reason"]) {
                return Err(format!(
                    "{JSON_NAME}: controls_not_run[{i}] does not hold the fields the writer emits: expected ['filename', 'reason', 'slot']"
                ));
            }
            for key in ["filename", "reason", "slot"] {
                if string(c.at(key)).is_none_or(|s| s.is_empty()) {
                    return Err(format!(
                        "{JSON_NAME}: controls_not_run[{i}].{key} must be a non-empty string"
                    ));
                }
            }
        }
    }
    verify_required_controls(document, findings)
}
/// The gate writes no control or formatting character to a pack, except the
/// line breaks and tabs of the reviewer's comment. Any other would add a line,
/// or a terminal code, to the sheet, so every text and member name is checked.
/// A lone surrogate needs no check here: the summary is UTF-8 and cannot match it.
fn verify_text(value: &Json, path: &str) -> Result<()> {
    let refused = |text: &PyStr| {
        text.to_utf8()
            .is_some_and(|text| pytext::control_or_format(&text, path == "acknowledgement.comment"))
    };
    match value {
        Json::Str(text) if refused(text) => {
            return Err(format!(
                "{JSON_NAME}: {path} contains a control or formatting character"
            ));
        }
        Json::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                verify_text(item, &format!("{path}[{index}]"))?;
            }
        }
        Json::Object(pairs) => {
            for (key, item) in pairs {
                if refused(key) {
                    return Err(format!(
                        "{JSON_NAME}: a member name in {path} contains a control or formatting character"
                    ));
                }
                let dot = if path.is_empty() { "" } else { "." };
                verify_text(item, &format!("{path}{dot}{}", key.os_text()))?;
            }
        }
        _ => {}
    }
    Ok(())
}
type RaisedControl = (Option<String>, Option<String>);
/// The slot and code each unmet control in `required_controls` must raise.
fn required_control_findings(required: &Json) -> Result<Vec<RaisedControl>> {
    let invalid =
        || format!("{JSON_NAME}: required_controls must be a non-empty list of names and states");
    let Json::Array(required) = required else {
        return Err(invalid());
    };
    if required.is_empty() {
        return Err(invalid());
    }
    let known = &*profiles::CONTROL_NAMES;
    let mut expected = Vec::new();
    let mut previous = String::new();
    for entry in required {
        if !entry.has_exact_keys(&["name", "state"]) {
            return Err(invalid());
        }
        let (Some(name), Some(state)) = (string(entry.at("name")), string(entry.at("state")))
        else {
            return Err(invalid());
        };
        if !known.contains(name.as_str()) {
            return Err(format!(
                "{JSON_NAME}: required_controls names {name}, not a control"
            ));
        }
        if name <= previous {
            return Err(format!(
                "{JSON_NAME}: required_controls must be sorted, without repeats"
            ));
        }
        if !["ran", "skipped", "failed"].contains(&state.as_str()) {
            return Err(invalid());
        }
        if let Some(code) = engine::required_control_code(&state) {
            expected.push((Some(name.clone()), Some(code.to_owned())));
        }
        previous = name;
    }
    Ok(expected)
}
/// `required_controls` and the `REQUIRED_CONTROL_*` findings must say the same
/// thing, or an edited state could pass off a gap as coverage.
fn verify_required_controls(document: &Json, findings: &[Json]) -> Result<()> {
    let is_requirement = |item: &&Json| {
        ["skipped", "failed"]
            .iter()
            .filter_map(|state| engine::required_control_code(state))
            .any(|code| item.at("code").is_str(code))
    };
    let mut raised: Vec<_> = findings
        .iter()
        .filter(is_requirement)
        .map(|item| (string(item.at("slot")), string(item.at("code"))))
        .collect();
    let Some(required) = document.get("required_controls") else {
        return if raised.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "{JSON_NAME}: a required control finding names no required_controls member"
            ))
        };
    };
    let mut expected = required_control_findings(required)?;
    raised.sort();
    expected.sort();
    if raised != expected {
        return Err(format!(
            "{JSON_NAME}: required_controls disagrees with the required control findings"
        ));
    }
    Ok(())
}
fn read_csv(payload: &[u8], has_evidence: bool) -> Result<Vec<Vec<String>>> {
    let payload = payload.strip_prefix(b"\xef\xbb\xbf").unwrap_or(payload);
    let text = std::str::from_utf8(payload).map_err(|_| format!("{CSV_NAME}: not valid UTF-8"))?;
    let mut reader = pycsv::Reader::new(text);
    let csv_error = || format!("{CSV_NAME}: not valid CSV: field larger than field limit (131072)");
    let fields = if has_evidence {
        &CSV_FIELDS_WITH_EVIDENCE[..]
    } else {
        &CSV_FIELDS[..]
    };
    let expected_header: Vec<String> = fields.iter().map(|s| (*s).to_string()).collect();
    if reader
        .next()
        .transpose()
        .map_err(|_| csv_error())?
        .as_deref()
        != Some(expected_header.as_slice())
    {
        return Err(format!(
            "{CSV_NAME}: header row does not match the written contract"
        ));
    }
    let mut rows = Vec::new();
    for (i, row) in reader.enumerate() {
        let row = row.map_err(|_| csv_error())?;
        if row.len() != expected_header.len() {
            return Err(format!(
                "{CSV_NAME}: row {} holds {} cells, but the header declares {}",
                i + 1,
                row.len(),
                expected_header.len()
            ));
        }
        rows.push(row);
    }
    Ok(rows)
}
fn summary_evidence(summary: &str) -> Vec<SourceEvidence> {
    let mut found = Vec::new();
    for (at, _) in summary.match_indices("- `") {
        let mut text = &summary[at + 3..];
        let Some(end) = text.find('`') else {
            continue;
        };
        if end == 0 {
            continue;
        }
        let slot = &text[..end];
        text = &text[end..];
        let Some(rest) = text.strip_prefix("` (`") else {
            continue;
        };
        text = rest;
        let Some(end) = text.find('`') else {
            continue;
        };
        if end == 0 {
            continue;
        }
        let filename = &text[..end];
        text = &text[end..];
        let Some(rest) = text.strip_prefix("`): `") else {
            continue;
        };
        text = rest;
        let Some(hash) = text.get(..64) else {
            continue;
        };
        if digest(hash) && text.as_bytes().get(64) == Some(&b'`') {
            found.push(SourceEvidence {
                slot: slot.into(),
                filename: filename.into(),
                sha256: hash.into(),
            });
        }
    }
    found
}
fn md_cells(line: &str) -> Vec<&str> {
    let mut chars = line.char_indices();
    let mut cells = Vec::new();
    let mut start = 0;
    while let Some((at, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == '|' {
            cells.push(pytext::strip(&line[start..at]));
            start = at + 1;
        }
    }
    cells.push(pytext::strip(&line[start..]));
    if cells.first() == Some(&"") {
        cells.remove(0);
    }
    if cells.last() == Some(&"") {
        cells.pop();
    }
    cells
}
fn scope_values<'a>(lines: &[&'a str], label: &str) -> Vec<&'a str> {
    let prefix = format!("- {label}: ");
    lines
        .iter()
        .filter_map(|line| line.strip_prefix(&prefix))
        .collect()
}
#[expect(
    clippy::too_many_lines,
    reason = "checks each summary section against the pack"
)]
fn verify_agreement(
    document: &Json,
    summary: &str,
    csv: &[Vec<String>],
) -> Result<Vec<SourceEvidence>> {
    let statuses: Vec<_> = summary
        .match_indices("**Overall status: ")
        .filter_map(|(at, _)| {
            let text = &summary[at + "**Overall status: ".len()..];
            ["READY", "NOT_READY", "BLOCKED"]
                .into_iter()
                .find(|s| text.starts_with(&format!("{s}**")))
        })
        .collect();
    if statuses.len() != 1 {
        return Err(format!(
            "{SUMMARY_NAME}: expected exactly one overall-status line, found {}",
            statuses.len()
        ));
    }
    let status = string(document.at("overall_status")).unwrap();
    if status != statuses[0] {
        return Err(format!(
            "overall status disagrees: {JSON_NAME} says {status}, {SUMMARY_NAME} says {}",
            statuses[0]
        ));
    }
    if !summary.contains(REVIEW_BOUNDARY) {
        return Err(format!(
            "{SUMMARY_NAME}: the review-boundary statement is missing or altered"
        ));
    }
    let evidence = summary_evidence(summary);
    let sources = document
        .at("source_sha256")
        .as_object()
        .expect("validated pack sources must be an object");
    if sources.is_empty() {
        if !evidence.is_empty() {
            return Err(format!(
                "source evidence disagrees: {SUMMARY_NAME} lists digests but {JSON_NAME} lists none"
            ));
        }
    } else {
        let mut hashes = BTreeMap::new();
        for e in &evidence {
            if hashes
                .insert(e.slot.as_str(), (e.filename.as_str(), e.sha256.as_str()))
                .is_some()
            {
                return Err(format!(
                    "{SUMMARY_NAME}: source slot {} carries more than one evidence line",
                    pytext::repr(&e.slot)
                ));
            }
        }
        if hashes.is_empty() {
            return Err(format!(
                "{SUMMARY_NAME}: no source-evidence digest lines found"
            ));
        }
        let matches = hashes.len() == sources.len()
            && sources.iter().all(|(key, value)| {
                let slot = key.to_utf8().unwrap();
                hashes.get(slot.as_str()).is_some_and(|(filename, sha256)| {
                    value.at("filename").is_str(filename) && value.at("sha256").is_str(sha256)
                })
            });
        if !matches {
            return Err(format!(
                "source evidence disagrees: {SUMMARY_NAME} and {JSON_NAME} list different source digests"
            ));
        }
    }
    let findings = document
        .at("findings")
        .as_array()
        .expect("validated pack findings must be an array");
    if csv.len() != findings.len() {
        return Err(format!(
            "finding counts disagree: {JSON_NAME} holds {}, {CSV_NAME} holds {} data rows",
            findings.len(),
            csv.len()
        ));
    }
    let has_evidence = findings.iter().any(|f| f.get("evidence").is_some());
    for (i, (item, row)) in findings.iter().zip(csv).enumerate() {
        for (col, field) in CSV_FIELDS.iter().enumerate() {
            let mut expected = string(item.at(field))
                .ok_or_else(|| format!("{JSON_NAME}: findings[{i}].{field} must be a string"))?;
            if ["slot", "reason", "reviewer_action"].contains(field) {
                expected = report::csv_safe(&expected);
            }
            if expected != row[col] {
                return Err(format!(
                    "{field} disagrees on finding {}: {JSON_NAME} says {}, {CSV_NAME} says {}",
                    i + 1,
                    pytext::repr(&expected),
                    pytext::repr(&row[col])
                ));
            }
        }
        if has_evidence {
            let expected = report::evidence_csv(&finding_links(item, i)?);
            if expected != row[CSV_FIELDS.len()] {
                return Err(format!(
                    "evidence_file disagrees on finding {}: {JSON_NAME} says {}, {CSV_NAME} says {}",
                    i + 1,
                    pytext::repr(&expected),
                    pytext::repr(&row[CSV_FIELDS.len()])
                ));
            }
        }
    }
    let lines = pytext::split_lines(summary);
    let (table_header, table_divider, expected_cells) = if has_evidence {
        (FINDING_HEADER_EVIDENCE, FINDING_DIVIDER_EVIDENCE, 6)
    } else {
        (FINDING_HEADER, FINDING_DIVIDER, 5)
    };
    if findings.is_empty() {
        if summary.contains(FINDING_HEADER) || summary.contains(FINDING_HEADER_EVIDENCE) {
            return Err(format!(
                "findings disagree: {SUMMARY_NAME} tabulates findings but {JSON_NAME} lists none"
            ));
        }
    } else {
        let headers: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| **line == table_header)
            .map(|(i, _)| i)
            .collect();
        if headers.len() != 1 {
            return Err(format!(
                "{SUMMARY_NAME}: expected exactly one findings-table header, found {}",
                headers.len()
            ));
        }
        let divider = headers[0] + 1;
        if lines.get(divider) != Some(&table_divider) {
            return Err(format!(
                "{SUMMARY_NAME}: the findings table has no delimiter row"
            ));
        }
        let rows = lines[divider + 1..]
            .iter()
            .take_while(|line| line.starts_with('|'));
        let row_count = rows.clone().count();
        if row_count != findings.len() {
            return Err(format!(
                "finding counts disagree: {JSON_NAME} holds {}, {SUMMARY_NAME} tabulates {row_count}",
                findings.len()
            ));
        }
        for (i, (item, line)) in findings.iter().zip(rows).enumerate() {
            let row = md_cells(line);
            if row.len() != expected_cells {
                return Err(format!(
                    "{SUMMARY_NAME}: finding {} has {} cells, expected {expected_cells}",
                    i + 1,
                    row.len()
                ));
            }
            let repeat = string(item.at("repeat")).unwrap();
            if !["true", "false"].contains(&repeat.as_str()) {
                return Err(format!(
                    "{JSON_NAME}: findings[{i}].repeat must be 'true' or 'false'"
                ));
            }
            let expected = [
                string(item.at("status")).unwrap(),
                string(item.at("code")).unwrap(),
                report::md_cell(&string(item.at("slot")).unwrap()),
                if repeat == "true" {
                    "yes".into()
                } else {
                    "no".into()
                },
                report::md_cell(&string(item.at("reason")).unwrap()),
            ];
            for ((column, expected), actual) in ["status", "code", "slot", "repeat", "reason"]
                .iter()
                .zip(expected)
                .zip(&row[..5])
            {
                if expected != *actual {
                    return Err(format!(
                        "{column} disagrees on finding {}: {JSON_NAME} says {}, {SUMMARY_NAME} says {}",
                        i + 1,
                        pytext::repr(&expected),
                        pytext::repr(actual)
                    ));
                }
            }
            if has_evidence {
                let expected = report::evidence_markdown(&finding_links(item, i)?);
                if expected != row[5] {
                    return Err(format!(
                        "evidence disagrees on finding {}: {JSON_NAME} says {}, {SUMMARY_NAME} says {}",
                        i + 1,
                        pytext::repr(&expected),
                        pytext::repr(row[5])
                    ));
                }
            }
        }
    }
    let absent = |s: String| if s.is_empty() { "n/a".into() } else { s };
    let initials = string(document.at("preparer_initials")).unwrap();
    for (label, expected) in [
        (
            "Engagement type",
            string(document.at("engagement_type")).unwrap(),
        ),
        (
            "Period end",
            absent(string(document.at("period_end")).unwrap()),
        ),
        (
            "Preparer initials",
            if initials.is_empty() {
                "n/a".into()
            } else {
                report::md_cell(&initials)
            },
        ),
        (
            "Tie-out tolerance",
            format!(
                "${}",
                string(document.at("thresholds").at("tieout_tolerance")).unwrap()
            ),
        ),
    ] {
        let values = scope_values(&lines, label);
        if values.len() != 1 {
            return Err(format!(
                "{SUMMARY_NAME}: expected exactly one {} scope line, found {}",
                pytext::repr(label),
                values.len()
            ));
        }
        if values[0] != expected {
            return Err(format!(
                "{} disagrees: {JSON_NAME} says {}, {SUMMARY_NAME} says {}",
                label.to_lowercase(),
                pytext::repr(&expected),
                pytext::repr(values[0])
            ));
        }
    }
    let counts = scope_values(&lines, "Findings");
    if counts.len() != 1 {
        return Err(format!(
            "{SUMMARY_NAME}: expected exactly one 'Findings' scope line, found {}",
            counts.len()
        ));
    }
    let blocked = findings
        .iter()
        .filter(|f| f.at("status").is_str("BLOCKED"))
        .count();
    let not_ready = findings
        .iter()
        .filter(|f| f.at("status").is_str("NOT_READY"))
        .count();
    let repeats = findings
        .iter()
        .filter(|f| f.at("repeat").is_str("true"))
        .count();
    let expected = format!(
        "{} total; {blocked} blocked; {not_ready} not ready; {repeats} repeats.",
        findings.len()
    );
    if counts[0] != expected {
        return Err(format!(
            "finding counts disagree: {JSON_NAME} says {}, {SUMMARY_NAME} says {}",
            pytext::repr(&expected),
            pytext::repr(counts[0])
        ));
    }
    Ok(evidence)
}
#[expect(
    clippy::too_many_lines,
    reason = "rebuilds the pack from its document fields"
)]
pub(crate) fn canonical_pack(
    document: &Json,
    evidence: Vec<SourceEvidence>,
) -> Result<ReadinessPack> {
    let ack = document.at("acknowledgement");
    let acknowledgement = if matches!(ack, Json::Null) {
        None
    } else {
        let reviewed = string(ack.at("reviewed_on")).unwrap();
        let cps: Vec<_> = reviewed.chars().collect();
        if cps.len() != 10
            || cps[4] != '-'
            || cps[7] != '-'
            || cps
                .iter()
                .enumerate()
                .any(|(i, c)| i != 4 && i != 7 && pytext::decimal_value(*c as u32).is_none())
        {
            return Err(format!(
                "{JSON_NAME}: acknowledgement.reviewed_on must be an extended-format ISO date, YYYY-MM-DD"
            ));
        }
        let date = isodate::date_fromisoformat(&reviewed)
            .ok_or_else(|| format!("{JSON_NAME}: acknowledgement.reviewed_on is not a date"))?;
        Some(ReviewerAcknowledgement {
            reviewer_initials: string(ack.at("reviewer_initials")).unwrap(),
            reviewed_on: date,
            comment: string(ack.at("comment")).unwrap(),
        })
    };
    let findings = document
        .at("findings")
        .as_array()
        .expect("validated pack findings must be an array");
    let findings = findings
        .iter()
        .enumerate()
        .map(|(i, f)| {
            Ok(Finding {
                code: string(f.at("code")).unwrap(),
                status: string(f.at("status")).unwrap(),
                slot: string(f.at("slot")).unwrap(),
                reason: string(f.at("reason")).unwrap(),
                reviewer_action: string(f.at("reviewer_action")).unwrap(),
                repeat: f.at("repeat").is_str("true"),
                evidence: finding_links(f, i)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let controls_not_run = document.get("controls_not_run").map(|controls| {
        controls
            .as_array()
            .expect("validated controls not run must be an array")
            .iter()
            .map(|c| ControlNotRun {
                slot: string(c.at("slot")).unwrap(),
                filename: string(c.at("filename")).unwrap(),
                reason: string(c.at("reason")).unwrap(),
            })
            .collect()
    });
    let required_controls = match document.get("required_controls") {
        Some(Json::Array(required)) => required
            .iter()
            .map(|r| RequiredControl {
                name: string(r.at("name")).unwrap(),
                state: string(r.at("state")).unwrap(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let redacted_credentials = document
        .get("redacted_credentials")
        .and_then(Json::as_plain_int)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    Ok(ReadinessPack {
        status: string(document.at("overall_status")).unwrap(),
        engagement_type: string(document.at("engagement_type")).unwrap(),
        period_end: string(document.at("period_end")).unwrap(),
        preparer_initials: string(document.at("preparer_initials")).unwrap(),
        findings,
        source_evidence: evidence,
        tieout_tolerance: threshold(document.at("thresholds").at("tieout_tolerance"))?,
        acknowledgement,
        controls_not_run,
        required_controls,
        producer: document.get("producer").cloned(),
        redacted_credentials,
    })
}
pub struct VerifiedPack {
    pub document: Json,
    pub summary: String,
    pub artefact_sha256: BTreeMap<String, String>,
}
fn read_pack_payloads(
    directory: &Path,
    mut snapshot_revision: impl FnMut(&Path) -> std::io::Result<Option<String>>,
) -> Result<[Vec<u8>; PACK_NAMES.len()]> {
    let revision = snapshot_revision(directory).map_err(|e| e.to_string())?;
    let mut payloads = [const { Vec::new() }; PACK_NAMES.len()];
    for (name, payload) in PACK_NAMES.into_iter().zip(&mut payloads) {
        let path = directory.join(name);
        *payload = publication::read_single_link(&path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    format!("{name}: not found in {}", pypath::text(directory))
                } else {
                    format!("{name}: cannot read artefact: {e}")
                }
            })?
            .ok_or_else(|| format!("{name}: expected a regular, single-link artefact"))?;
    }
    if snapshot_revision(directory).map_err(|e| e.to_string())? != revision {
        return Err("pack publication changed during acquisition; retry".into());
    }
    Ok(payloads)
}

pub fn verify_pack(directory: &Path) -> Result<VerifiedPack> {
    let [json_bytes, summary_bytes, csv_bytes] =
        read_pack_payloads(directory, publication::snapshot_revision)?;
    let document = parse_json(&json_bytes)?;
    verify_schema(&document)?;
    verify_text(&document, "")?;
    let summary =
        String::from_utf8(summary_bytes).map_err(|_| format!("{SUMMARY_NAME}: not valid UTF-8"))?;
    let has_evidence = document
        .at("findings")
        .as_array()
        .expect("validated pack findings must be an array")
        .iter()
        .any(|f| f.get("evidence").is_some());
    let csv = read_csv(&csv_bytes, has_evidence)?;
    let evidence = verify_agreement(&document, &summary, &csv)?;
    let pack = canonical_pack(&document, evidence)?;
    if pack.status != engine::overall(&pack.findings) {
        return Err(format!(
            "{JSON_NAME}: overall_status disagrees with the findings"
        ));
    }
    let canonical = report::as_markdown(&pack)?;
    let matches = summary == canonical
        || (summary.contains("\r\n") && summary.replace("\r\n", "\n") == canonical);
    if !matches {
        return Err(format!(
            "{SUMMARY_NAME}: document does not match its canonical rendering"
        ));
    }
    let payloads = [
        json_bytes.as_slice(),
        summary.as_bytes(),
        csv_bytes.as_slice(),
    ];
    let artefact_sha256 = PACK_NAMES
        .iter()
        .zip(payloads)
        .map(|(name, bytes)| ((*name).into(), crate::sha256(bytes)))
        .collect();
    Ok(VerifiedPack {
        document,
        summary,
        artefact_sha256,
    })
}
pub fn render_review_sheet(directory: &Path, documents: &[PathBuf]) -> Result<String> {
    let pack = verify_pack(directory)?;
    let mut lines = vec![
        pack.summary
            .trim_end_matches(|c: char| pytext::is_space(c as u32))
            .to_owned(),
        "".into(),
        "## Artefact digests".into(),
        "".into(),
    ];
    for name in PACK_NAMES {
        lines.push(format!("- `{name}`: `{}`", pack.artefact_sha256[name]));
    }
    if !documents.is_empty() {
        let bundles = documents
            .iter()
            .map(|p| crate::documents::load_document(p))
            .collect::<Result<Vec<_>>>()?;
        let supplied: BTreeMap<_, _> = bundles
            .iter()
            .enumerate()
            .flat_map(|(i, b)| b.evidence(i + 1))
            .map(|e| (e.slot, (e.filename, e.sha256)))
            .collect();
        let recorded: BTreeMap<_, _> = pack
            .document
            .at("source_sha256")
            .as_object()
            .expect("validated pack sources must be an object")
            .iter()
            .filter_map(|(key, value)| {
                let slot = key.to_utf8().unwrap();
                slot.starts_with("document_").then(|| {
                    (
                        slot,
                        (
                            string(value.at("filename")).unwrap(),
                            string(value.at("sha256")).unwrap(),
                        ),
                    )
                })
            })
            .collect();
        if supplied != recorded {
            return Err("Document bytes or order differ from the saved readiness pack.".into());
        }
        lines.extend(bundles.iter().map(crate::documents::render_document));
    }
    lines.push(String::new());
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempDir, ready_pack};

    #[test]
    fn source_evidence_checks_slot_filename_digest_and_uniqueness() {
        let [json, summary, csv] = report::rendered(&ready_pack()).unwrap();
        let document = parse_json(&json).unwrap();
        verify_schema(&document).unwrap();
        let summary = String::from_utf8(summary).unwrap();
        let csv = read_csv(&csv, false).unwrap();
        let evidence = verify_agreement(&document, &summary, &csv).unwrap();
        let first = &evidence[0];
        let line = format!(
            "- `{}` (`{}`): `{}`",
            first.slot, first.filename, first.sha256
        );
        let other_digest = ["0", "1"][usize::from(first.sha256.starts_with('0'))].repeat(64);
        let altered = [
            format!(
                "- `other_fixture` (`{}`): `{}`",
                first.filename, first.sha256
            ),
            format!("- `{}` (`different.csv`): `{}`", first.slot, first.sha256),
            format!(
                "- `{}` (`{}`): `{other_digest}`",
                first.slot, first.filename
            ),
        ];
        for replacement in altered {
            let changed = summary.replacen(&line, &replacement, 1);
            assert_eq!(
                verify_agreement(&document, &changed, &csv).unwrap_err(),
                format!(
                    "source evidence disagrees: {SUMMARY_NAME} and {JSON_NAME} list different source digests"
                )
            );
        }
        let duplicate = format!("{summary}\n{line}\n");
        assert_eq!(
            verify_agreement(&document, &duplicate, &csv).unwrap_err(),
            format!(
                "{SUMMARY_NAME}: source slot {} carries more than one evidence line",
                pytext::repr(&first.slot)
            )
        );
    }

    #[test]
    fn every_text_in_a_pack_is_checked_before_display() {
        let bad =
            |path: &str| format!("{JSON_NAME}: {path} contains a control or formatting character");
        let document = |text: &str| pyjson::loads(text).unwrap();
        for (text, path) in [
            (r#"{"a":"\u001b"}"#, "a"),
            (r#"{"a":[{"b":1},{"b":"x\ny"}]}"#, "a[1].b"),
            (r#"{"a":{"b":{"c\u001b":1}}}"#, "a member name in a.b"),
            (
                r#"{"acknowledgement":{"comment":"a\u001b"}}"#,
                "acknowledgement.comment",
            ),
            (r#"{"x":{"comment":"a\nb"}}"#, "x.comment"),
        ] {
            assert_eq!(verify_text(&document(text), "").unwrap_err(), bad(path));
        }
        for text in [
            r#"{"acknowledgement":{"comment":"a\tb\r\nc"},"a":[1,null,true,"caf\u00e9"]}"#,
            r#"{"acknowledgement":null}"#,
        ] {
            assert_eq!(verify_text(&document(text), ""), Ok(()));
        }
    }

    #[test]
    fn a_terminal_code_in_all_3_files_is_refused() {
        let temp = TempDir::new();
        let mut pack = ready_pack();
        pack.acknowledgement = Some(ReviewerAcknowledgement {
            reviewer_initials: "RD".into(),
            reviewed_on: isodate::date_fromisoformat("2026-04-12").unwrap(),
            comment: "First\nSecond".into(),
        });
        let view = |pack: &ReadinessPack, name: &str| {
            let directory = temp.join(name);
            std::fs::create_dir(&directory).unwrap();
            publication::publish(&directory, &report::rendered(pack).unwrap()).unwrap();
            verify_pack(&directory).map(|_| ())
        };
        assert_eq!(view(&pack, "clean"), Ok(()));
        pack.status = "BLOCKED".into();
        pack.findings = vec![Finding::new("CODE", "BLOCKED", "slot", "a\u{1b}[2J", "act")];
        assert_eq!(
            view(&pack, "edited").unwrap_err(),
            format!("{JSON_NAME}: findings[0].reason contains a control or formatting character")
        );
    }

    #[test]
    fn changed_publication_is_refused_then_a_stable_retry_succeeds() {
        let temp = TempDir::new();
        let directory = temp.join("pack");
        std::fs::create_dir(&directory).unwrap();
        let mut pack = ready_pack();
        publication::publish(&directory, &report::rendered(&pack).unwrap()).unwrap();
        pack.preparer_initials = "ZX".into();
        let replacement = report::rendered(&pack).unwrap();

        let mut observations = 0;
        let error = read_pack_payloads(&directory, |path| {
            observations += 1;
            if observations == 2 {
                publication::publish(path, &replacement)?;
            }
            publication::snapshot_revision(path)
        })
        .unwrap_err();
        assert_eq!(error, "pack publication changed during acquisition; retry");
        assert_eq!(observations, 2);

        let verified = verify_pack(&directory).unwrap();
        assert!(verified.document.at("preparer_initials").is_str("ZX"));
    }

    #[test]
    fn an_oversized_csv_header_is_refused() {
        let payload = "x".repeat(131_073).into_bytes();
        assert_eq!(
            read_csv(&payload, false).unwrap_err(),
            format!("{CSV_NAME}: not valid CSV: field larger than field limit (131072)")
        );
    }

    #[test]
    fn summary_lines_without_a_digest_and_table_rows_without_edge_pipes() {
        let line = format!(
            "- `trial_balance` (`trial_balance.csv`): `{}`",
            "z".repeat(64)
        );
        assert!(summary_evidence(&line).is_empty());
        assert_eq!(md_cells("a | b"), ["a", "b"]);
    }

    #[test]
    fn canonical_pack_refuses_an_empty_evidence_list() {
        let pack = engine::review_pack(
            "bas",
            &crate::test_support::examples().join("bas-not-ready"),
            None,
            Decimal::parse("0.01").unwrap(),
            &[],
        )
        .unwrap();
        let [json, _, _] = report::rendered(&pack).unwrap();
        let mut document = parse_json(&json).unwrap();
        let findings = document
            .get_mut("findings")
            .and_then(Json::as_array_mut)
            .unwrap();
        // The fixture's first finding cites no evidence; give it an empty list.
        let finding = pyjson::canonical(&findings[0]);
        findings[0] = pyjson::loads(&format!("{{\"evidence\":[],{}", &finding[1..])).unwrap();
        assert_eq!(
            canonical_pack(&document, Vec::new()).err().unwrap(),
            format!("{JSON_NAME}: findings[0].evidence must be a non-empty list")
        );
    }

    #[test]
    fn a_review_sheet_refuses_an_unreadable_document() {
        let temp = TempDir::new();
        let directory = temp.join("pack");
        std::fs::create_dir(&directory).unwrap();
        publication::publish(&directory, &report::rendered(&ready_pack()).unwrap()).unwrap();
        let document = temp.join("document");
        std::fs::create_dir(&document).unwrap();
        std::fs::write(
            document.join(crate::documents::INTAKE_NAME),
            r#"{"source": {"filename": "other.txt"}}"#,
        )
        .unwrap();
        assert_eq!(
            render_review_sheet(&directory, &[document]).unwrap_err(),
            "Document source must name original.txt or original.pdf."
        );
    }
}
