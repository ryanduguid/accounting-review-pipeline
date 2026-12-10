// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Synthetic document bytes, transcription observations and bound human review.
use crate::{
    Result,
    decimal::Decimal,
    loader::{self, SourceSnapshot},
    models::{Finding, SourceEvidence},
    pyjson::{self, Json, LoadError, PyStr},
    pypath, pytext,
};
use num_traits::ToPrimitive;
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

pub const INTAKE_NAME: &str = "document-intake.json";
pub const REVIEW_NAME: &str = "document-review.json";
pub const TEXT_NAME: &str = "extracted.txt";
pub const FIELDS: [(&str, &str); 6] = [
    ("supplier", "Supplier"),
    ("invoice_number", "Invoice number"),
    ("invoice_date", "Invoice date"),
    ("currency", "Currency"),
    ("total", "Total"),
    ("gst_observed", "GST"),
];
pub const BOUNDARY: &str = "Synthetic supporting evidence only. Review confirms transcription, not tax treatment, GST entitlement, ledger completeness or accounting approval.";
const MIB: usize = 1024 * 1024;

fn string(value: &Json, label: &str, empty: bool) -> Result<String> {
    let invalid = || {
        format!(
            "{label} must be a {}string of at most 500 characters.",
            if empty { "possibly empty " } else { "" }
        )
    };
    let pystr = value.as_pystr().ok_or_else(invalid)?;
    let text = pystr.to_utf8().unwrap_or_else(|| pystr.os_text());
    if pystr.0.len() > 500 || (!empty && pytext::strip(&text).is_empty()) {
        return Err(invalid());
    }
    if pystr.0.iter().any(|cp| (0xd800..=0xdfff).contains(cp))
        || pytext::control_or_format(&text, false)
    {
        return Err(format!(
            "{label} contains a control or formatting character."
        ));
    }
    Ok(text)
}
fn invalid_input_size(path: &Path, limit: usize) -> String {
    format!(
        "{} must contain between 1 and {limit} bytes.",
        pypath::decode_os(path.file_name().unwrap_or_default())
    )
}
fn capture(path: &Path, limit: usize) -> Result<SourceSnapshot> {
    let mut content = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut content))
        .map_err(|e| format!("Cannot read document input {}: {e}.", pypath::text(path)))?;
    if content.is_empty() || content.len() > limit {
        return Err(invalid_input_size(path, limit));
    }
    Ok(SourceSnapshot::new(path, content))
}
fn member(root: &Path, name: &str, limit: usize) -> Result<SourceSnapshot> {
    let path = root.join(name);
    let resolved = pypath::resolve(&path, false)
        .map_err(|_| format!("Cannot resolve document input {name}."))?;
    let root = pypath::resolve(root, false)
        .map_err(|_| format!("Cannot resolve document input {name}."))?;
    if !resolved
        .parent()
        .is_some_and(|p| pypath::same_path(p, &root))
    {
        return Err(format!("{name} must stay inside its document bundle."));
    }
    capture(&path, limit)
}
fn json(source: &SourceSnapshot) -> Result<Json> {
    let name = pypath::decode_os(source.path.file_name().unwrap_or_default());
    let value = pyjson::loads(source.text("Document JSON", false)?).map_err(|e| match e {
        LoadError::DuplicateKey(key) => format!(
            "Duplicate document JSON member: {}.",
            pytext::repr_code_points(&key.0)
        ),
        _ => format!("{name} is not valid document JSON."),
    })?;
    if !matches!(value, Json::Object(_)) {
        return Err(format!("{name} must hold a JSON object."));
    }
    Ok(value)
}
pub fn encoded(value: &Json) -> Vec<u8> {
    (pyjson::pretty(value) + "\n").into_bytes()
}
fn at<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.get(key).unwrap_or(&Json::Null)
}

fn invoice_money(raw: &str) -> bool {
    let raw = raw.strip_prefix('-').unwrap_or(raw);
    let mut parts = raw.split('.');
    let integer = parts.next().unwrap_or("");
    if integer.is_empty()
        || integer.len() > 18
        || !integer.bytes().all(|b| b.is_ascii_digit())
        || (integer != "0" && integer.starts_with('0'))
    {
        return false;
    }
    if let Some(frac) = parts.next()
        && (frac.is_empty() || frac.len() > 2 || !frac.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    parts.next().is_none()
}
pub(crate) fn field_value(field: &str, value: &Json) -> Result<String> {
    let raw = string(value, field, false)?;
    let raw = pytext::strip(&raw);
    if field == "invoice_date" {
        return Ok(loader::parse_iso_date(raw, field, Path::new(TEXT_NAME), None)?.iso());
    }
    if field == "currency" && raw != "AUD" {
        return Err("This first document template supports explicit AUD only.".into());
    }
    if ["total", "gst_observed"].contains(&field) {
        if !invoice_money(raw) {
            return Err(format!(
                "{field} requires a decimal string with at most two places."
            ));
        }
        // `invoice_money` allows at most 18 integer digits and 2 places, far below the output ceiling.
        return Ok(Decimal::parse(raw)
            .unwrap()
            .format_places(2)
            .expect("an invoice amount fits fixed output"));
    }
    Ok(raw.into())
}
type Observations = [Vec<Json>; FIELDS.len()];

fn observations(text: &str) -> Observations {
    let mut fields: Observations = Default::default();
    for (page, content) in text.split('\u{c}').enumerate() {
        for (line, mut raw_line) in pytext::lines(content).enumerate() {
            let hashes = raw_line.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) && raw_line.as_bytes().get(hashes) == Some(&b' ') {
                raw_line = raw_line[hashes..].trim_start_matches(' ');
            }
            let Some((label, raw)) = raw_line.split_once(':') else {
                continue;
            };
            let Some(index) = FIELDS.iter().position(|(_, name)| *name == label) else {
                continue;
            };
            let raw_text = crate::redact::credentials(pytext::strip(raw));
            let raw = Json::str(&raw_text);
            let (value, error) = match field_value(FIELDS[index].0, &raw) {
                Ok(v) => (Json::str(&v), String::new()),
                Err(e) => (Json::Null, crate::redact::diagnostic(&e)),
            };
            fields[index].push(Json::object([
                ("page", Json::int(page as i64 + 1)),
                ("line", Json::int(line as i64 + 1)),
                ("raw", raw),
                ("value", value),
                ("error", Json::str(&error)),
            ]));
        }
    }
    fields
}

#[cfg(any(feature = "probe", test))]
pub(crate) fn extract(text: &str) -> Json {
    fields_json(observations(text))
}

fn fields_json(fields: Observations) -> Json {
    Json::Object(
        FIELDS
            .into_iter()
            .zip(fields)
            .map(|((name, _), rows)| (PyStr::from(name), Json::Array(rows)))
            .collect(),
    )
}

struct Intake<'a> {
    entity: Json,
    period: &'a str,
    origin: &'a str,
    version: Json,
    filename: String,
    source_sha256: &'a str,
    text_sha256: &'a str,
    fields: Observations,
}

impl Intake<'_> {
    fn into_json(self) -> Json {
        Json::object([
            ("schema_version", Json::str("document-intake.v1")),
            ("mode", Json::str("synthetic")),
            ("entity_ref", self.entity),
            ("period_end", Json::str(self.period)),
            ("extractor", Json::str("labelled-invoice.v1")),
            ("text_origin", Json::str(self.origin)),
            ("text_version", self.version),
            (
                "source",
                Json::object([
                    ("filename", Json::str(&self.filename)),
                    ("sha256", Json::str(self.source_sha256)),
                ]),
            ),
            (
                "text",
                Json::object([
                    ("filename", Json::str(TEXT_NAME)),
                    ("sha256", Json::str(self.text_sha256)),
                ]),
            ),
            ("fields", fields_json(self.fields)),
        ])
    }

    fn review_fields(&self) -> Json {
        Json::Object(
            FIELDS
                .iter()
                .zip(&self.fields)
                .map(|((name, _), rows)| {
                    let (value, page) = match rows.as_slice() {
                        [row] => (row.at("value").clone(), row.at("page").clone()),
                        _ => (Json::Null, Json::Null),
                    };
                    (
                        PyStr::from(*name),
                        Json::object([("value", value), ("page", page), ("note", Json::str(""))]),
                    )
                })
                .collect(),
        )
    }
}
fn manifest<'a>(
    source: &'a SourceSnapshot,
    text: &'a SourceSnapshot,
    entity: &str,
    period: &'a str,
    origin: &'a str,
    version: &str,
) -> Result<Intake<'a>> {
    let entity = Json::str(entity);
    string(&entity, "entity", false)?;
    loader::parse_iso_date(period, "period_end", Path::new(INTAKE_NAME), None)?;
    let extension = source
        .path
        .extension()
        .map(pypath::decode_os)
        .map(|s| pytext::lower(&s))
        .unwrap_or_default();
    if !["txt", "pdf"].contains(&extension.as_str()) {
        return Err("Original documents must be .txt or .pdf files.".into());
    }
    if !["manual", "pdf-inspector"].contains(&origin) {
        return Err("text_origin must be manual or pdf-inspector.".into());
    }
    let version = Json::str(version);
    string(&version, "text_version", origin == "manual")?;
    if extension == "txt" && source.content != text.content {
        return Err("A text original and its extracted text must have identical bytes.".into());
    }
    let extracted = text.text("Extracted text", false)?;
    Ok(Intake {
        entity,
        period,
        origin,
        version,
        filename: format!("original.{extension}"),
        source_sha256: &source.sha256,
        text_sha256: &text.sha256,
        fields: observations(extracted),
    })
}

pub struct IntakeOptions<'a> {
    pub source: &'a Path,
    pub text: &'a Path,
    pub output: &'a Path,
    pub entity: &'a str,
    pub period: &'a str,
    pub origin: &'a str,
    pub version: &'a str,
}

pub fn create_intake(options: IntakeOptions<'_>) -> Result<std::path::PathBuf> {
    create_intake_with(options, |file, content| file.write_all(content))
}

#[expect(
    clippy::too_many_lines,
    reason = "validates and writes one document intake"
)]
fn create_intake_with(
    options: IntakeOptions<'_>,
    mut write: impl FnMut(&mut File, &[u8]) -> io::Result<()>,
) -> Result<std::path::PathBuf> {
    crate::redact::begin();
    let output = crate::report::require_output_outside_repository(options.output)?;
    if output.exists() {
        return Err(
            "Document intake requires a new output directory; existing files stay intact.".into(),
        );
    }
    let source = capture(options.source, 20 * MIB)?;
    let separate_text;
    let text = if options.source.as_os_str() == options.text.as_os_str() {
        if source.content.len() > MIB {
            return Err(invalid_input_size(options.text, MIB));
        }
        &source
    } else {
        separate_text = capture(options.text, MIB)?;
        &separate_text
    };
    let manifest = manifest(
        &source,
        text,
        options.entity,
        options.period,
        options.origin,
        options.version,
    )?;
    let filename = manifest.filename.clone();
    let review_fields = manifest.review_fields();
    let bytes = encoded(&manifest.into_json());
    if bytes.len() > MIB {
        return Err("Extracted observations exceed the 1 MiB intake limit.".into());
    }
    let review = Json::object([
        ("schema_version", Json::str("document-review.v1")),
        ("intake_sha256", Json::str(&crate::sha256(&bytes))),
        ("reviewer_initials", Json::str("")),
        ("reviewed_on", Json::str("")),
        ("source_text_checked", Json::Bool(false)),
        ("fields", review_fields),
    ]);
    let review_bytes = encoded(&review);
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::create_dir(&output).map_err(|e| e.to_string())?;
    let files = [
        (filename.as_str(), source.content.as_slice()),
        (TEXT_NAME, text.content.as_slice()),
        (INTAKE_NAME, bytes.as_slice()),
        ("document-review.example.json", review_bytes.as_slice()),
    ];
    let mut opened = 0;
    let result = (|| -> io::Result<()> {
        for &(name, content) in &files {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output.join(name))?;
            opened += 1;
            write(&mut file, content)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut cleanup = Ok(());
        for (name, _) in files[..opened].iter().rev() {
            if let Err(error) = fs::remove_file(output.join(name))
                && error.kind() != io::ErrorKind::NotFound
            {
                cleanup = cleanup.and(Err(error));
            }
        }
        return Err(match cleanup.and(fs::remove_dir(&output)) {
            Ok(()) => error.to_string(),
            Err(cleanup_error) => format!(
                "Document intake write failed ({error}) and its incomplete output could not be removed ({cleanup_error})."
            ),
        });
    }
    Ok(output)
}

#[derive(Clone, Debug)]
pub struct DocumentBundle {
    pub manifest: Json,
    pub snapshots: Vec<SourceSnapshot>,
    pub review: Option<Json>,
    pub issues: Vec<String>,
}
impl DocumentBundle {
    pub fn evidence(&self, index: usize) -> Vec<SourceEvidence> {
        self.snapshots
            .iter()
            .enumerate()
            .map(|(n, s)| SourceEvidence {
                slot: format!("document_{index:03}_{}", n + 1),
                filename: format!(
                    "document_{index:03}/{}",
                    pypath::decode_os(s.path.file_name().unwrap_or_default())
                ),
                sha256: s.sha256.clone(),
            })
            .collect()
    }
}
pub fn load_document(root: &Path) -> Result<DocumentBundle> {
    let intake = member(root, INTAKE_NAME, MIB)?;
    let manifest_value = json(&intake)?;
    let source_info = at(&manifest_value, "source");
    let filename = loader::json_text(at(source_info, "filename")).unwrap_or_default();
    if !matches!(source_info, Json::Object(_))
        || !["original.txt", "original.pdf"].contains(&filename.as_str())
    {
        return Err("Document source must name original.txt or original.pdf.".into());
    }
    let source = member(root, &filename, 20 * MIB)?;
    let text = member(root, TEXT_NAME, MIB)?;
    let entity = string(at(&manifest_value, "entity_ref"), "entity_ref", false)?;
    let period = string(at(&manifest_value, "period_end"), "period_end", false)?;
    let origin = string(at(&manifest_value, "text_origin"), "text_origin", false)?;
    let version = string(
        at(&manifest_value, "text_version"),
        "text_version",
        origin == "manual",
    )?;
    let expected = manifest(&source, &text, &entity, &period, &origin, &version)?;
    if encoded(&manifest_value) != encoded(&expected.into_json()) {
        return Err("Document intake does not match its sources or supported schema.".into());
    }
    let mut snapshots = vec![intake, source, text];
    if !root.join(REVIEW_NAME).exists() {
        return Ok(DocumentBundle {
            manifest: manifest_value,
            snapshots,
            review: None,
            issues: vec!["Human transcription review is missing.".into()],
        });
    }
    let review_source = member(root, REVIEW_NAME, MIB)?;
    let review = json(&review_source)?;
    let issues = review_issues(
        &review,
        &snapshots[0].sha256,
        &manifest_value,
        &snapshots[2],
    )?;
    snapshots.push(review_source);
    Ok(DocumentBundle {
        manifest: manifest_value,
        snapshots,
        review: Some(review),
        issues,
    })
}
#[expect(clippy::too_many_lines, reason = "checks every human review field")]
fn review_issues(
    review: &Json,
    digest: &str,
    manifest: &Json,
    text: &SourceSnapshot,
) -> Result<Vec<String>> {
    if !review.has_exact_keys(&[
        "schema_version",
        "intake_sha256",
        "reviewer_initials",
        "reviewed_on",
        "source_text_checked",
        "fields",
    ]) || !review.at("schema_version").is_str("document-review.v1")
    {
        return Err("Unsupported document review schema.".into());
    }
    if !review.at("intake_sha256").is_str(digest) {
        return Err("Document review is bound to different intake bytes.".into());
    }
    let initials = string(review.at("reviewer_initials"), "reviewer_initials", true)?;
    let reviewed = string(review.at("reviewed_on"), "reviewed_on", true)?;
    if !reviewed.is_empty() {
        loader::parse_iso_date(&reviewed, "reviewed_on", Path::new(REVIEW_NAME), None)?;
    }
    let Json::Bool(checked) = review.at("source_text_checked") else {
        return Err("source_text_checked must be a boolean.".into());
    };
    let mut issues = Vec::new();
    if pytext::strip(&initials).is_empty() || reviewed.is_empty() || !checked {
        issues.push(
            "Record the reviewer, date and confirmation against the original document.".into(),
        );
    }
    let decisions = review.at("fields");
    if !decisions.has_exact_keys(&FIELDS.map(|(name, _)| name)) {
        return Err("Document review must include every field exactly once.".into());
    }
    let pages = text.text("Extracted text", false)?.matches('\u{c}').count() + 1;
    let mut total = None;
    let mut gst = None;
    for (name, _) in FIELDS {
        let decision = decisions.at(name);
        if !decision.has_exact_keys(&["value", "page", "note"]) {
            return Err(format!("Invalid review shape for {name}."));
        }
        let note = string(decision.at("note"), &format!("{name}.note"), true)?;
        let page = decision
            .at("page")
            .as_plain_int()
            .and_then(ToPrimitive::to_usize)
            .filter(|&n| n >= 1 && n <= pages);
        if !matches!(decision.at("page"), Json::Null) && page.is_none() {
            return Err(format!(
                "{name}.page must identify a page in the extracted text."
            ));
        }
        if matches!(decision.at("value"), Json::Null) {
            issues.push(format!("{name}: unresolved."));
            continue;
        }
        let value = field_value(name, decision.at("value"))?;
        let page =
            page.ok_or_else(|| format!("{name}.page must identify a page in the extracted text."))?;
        let rows = manifest
            .at("fields")
            .at(name)
            .as_array()
            .expect("validated manifest field must be an array");
        if (rows.len() != 1
            || !rows[0].at("value").is_str(&value)
            || rows[0]
                .at("page")
                .as_plain_int()
                .and_then(ToPrimitive::to_usize)
                != Some(page))
            && pytext::strip(&note).is_empty()
        {
            issues.push(format!(
                "{name}: explain the correction or choice between observations."
            ));
        }
        if name == "total" {
            total = Some(Decimal::parse(&value).unwrap());
        }
        if name == "gst_observed" {
            gst = Some(Decimal::parse(&value).unwrap());
        }
    }
    if let (Some(total), Some(gst)) = (total, gst)
        && (gst.copy_abs() > total.copy_abs()
            || (!total.is_zero() && !gst.is_zero() && total.is_signed() != gst.is_signed()))
    {
        issues.push("Observed GST has a different sign from the total or exceeds it.".into());
    }
    Ok(issues)
}

pub fn document_controls(
    bundles: &[DocumentBundle],
    entity: Option<&str>,
    period: Option<&str>,
) -> (Vec<Finding>, Vec<SourceEvidence>) {
    let mut findings = Vec::new();
    let mut evidence = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, bundle) in bundles.iter().enumerate() {
        let slot = format!("document_{:03}", i + 1);
        evidence.extend(bundle.evidence(i + 1));
        if entity.is_some_and(|e| !bundle.manifest.at("entity_ref").is_str(e))
            || period.is_some_and(|p| !bundle.manifest.at("period_end").is_str(p))
        {
            findings.push(Finding::new(
                "DOCUMENT_CONTEXT_MISMATCH",
                "BLOCKED",
                &slot,
                "Document entity or review period differs from the pack.",
                "Check the original and attach evidence for this entity and period.",
            ));
        }
        if !bundle.issues.is_empty() {
            findings.push(Finding::new(
                "DOCUMENT_REVIEW_REQUIRED",
                "NOT_READY",
                &slot,
                bundle.issues.join(" "),
                "Resolve transcription against the original; keep tax treatment separate.",
            ));
        }
        let digest = loader::json_text(bundle.manifest.at("source").at("sha256")).unwrap();
        if !seen.insert(digest) {
            findings.push(Finding::new(
                "DOCUMENT_DUPLICATE",
                "NOT_READY",
                &slot,
                "These original bytes already occur in the supplied documents.",
                "Review the duplicate attachment; no document was deleted or merged.",
            ));
        }
    }
    (findings, evidence)
}
#[expect(
    clippy::too_many_lines,
    reason = "writes the document evidence lines in order"
)]
pub fn render_document(bundle: &DocumentBundle) -> String {
    let m = &bundle.manifest;
    let mut lines = vec![
        "Document evidence".into(),
        BOUNDARY.into(),
        format!("Entity: {}", pyjson::dumps(m.at("entity_ref"), false)),
        format!(
            "Review period: {}",
            loader::json_text(m.at("period_end")).unwrap()
        ),
        format!(
            "Text extraction: {}",
            pyjson::dumps(
                &Json::Array(vec![
                    m.at("text_origin").clone(),
                    m.at("text_version").clone()
                ]),
                false
            )
        ),
    ];
    if let Some(r) = &bundle.review {
        lines.extend([
            format!(
                "Transcription reviewer: {}",
                pyjson::dumps(r.at("reviewer_initials"), false)
            ),
            format!("Reviewed on: {}", pyjson::dumps(r.at("reviewed_on"), false)),
            format!(
                "Original checked: {}",
                pyjson::dumps(r.at("source_text_checked"), false)
            ),
        ]);
    }
    for source in &bundle.snapshots {
        lines.push(format!(
            "{}: SHA-256 {}",
            pypath::decode_os(source.path.file_name().unwrap_or_default()),
            source.sha256
        ));
    }
    for (name, label) in FIELDS {
        lines.push(format!("{label}:"));
        let rows = m
            .at("fields")
            .at(name)
            .as_array()
            .expect("validated manifest field must be an array");
        for row in rows {
            lines.push(format!(
                "  observed page {}, line {}: {}",
                pyjson::dumps(row.at("page"), false),
                pyjson::dumps(row.at("line"), false),
                crate::redact::diagnostic(&pyjson::dumps(row.at("raw"), false))
            ));
            lines.push(format!(
                "  proposed: {}",
                crate::redact::diagnostic(&pyjson::dumps(row.at("value"), false))
            ));
            if !row.at("error").is_str("") {
                lines.push(format!(
                    "  validation: {}",
                    crate::redact::diagnostic(&pyjson::dumps(row.at("error"), false))
                ));
            }
        }
        if rows.is_empty() {
            lines.push("  no observation".into());
        }
        if let Some(r) = &bundle.review {
            lines.push(format!(
                "  review: {}",
                crate::redact::diagnostic(&pyjson::dumps(r.at("fields").at(name), true))
            ));
        }
    }
    lines.extend(bundle.issues.iter().map(|s| format!("Unresolved: {s}")));
    if bundle.issues.is_empty() {
        lines.push(format!("Transcription review recorded. {BOUNDARY}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{self, TempDir};

    #[test]
    fn extraction_keeps_colons_in_values_and_requires_exact_labels() {
        let fields = extract("## Supplier: Demo: Parts\nSupplier : ignored\n");
        let expected = Json::Array(vec![Json::object([
            ("page", Json::int(1)),
            ("line", Json::int(1)),
            ("raw", Json::str("Demo: Parts")),
            ("value", Json::str("Demo: Parts")),
            ("error", Json::str("")),
        ])]);
        assert!(pyjson::py_eq(fields.at("supplier"), &expected, false));
    }

    #[test]
    fn intake_preserves_observation_positions_and_only_prefills_single_fields() {
        let tmp = TempDir::new();
        let path = bundle(
            &tmp,
            "\r\nSupplier: Demo\r\nTotal: 125.5\u{2028}GST: 10\u{c}\nSupplier: Fabricated",
            "Demo",
            "txt",
        );
        let intake = load_document(&path).unwrap();
        let expected = Json::Array(vec![
            Json::object([
                ("page", Json::int(1)),
                ("line", Json::int(2)),
                ("raw", Json::str("Demo")),
                ("value", Json::str("Demo")),
                ("error", Json::str("")),
            ]),
            Json::object([
                ("page", Json::int(2)),
                ("line", Json::int(2)),
                ("raw", Json::str("Fabricated")),
                ("value", Json::str("Fabricated")),
                ("error", Json::str("")),
            ]),
        ]);
        assert!(pyjson::py_eq(
            intake.manifest.at("fields").at("supplier"),
            &expected,
            false
        ));
        let review = json(&member(&path, "document-review.example.json", MIB).unwrap()).unwrap();
        let fields = review.at("fields");
        assert!(matches!(fields.at("supplier").at("value"), Json::Null));
        assert!(matches!(fields.at("supplier").at("page"), Json::Null));
        assert!(matches!(
            fields.at("invoice_number").at("value"),
            Json::Null
        ));
        assert!(fields.at("total").at("value").is_str("125.50"));
        assert_eq!(
            fields
                .at("gst_observed")
                .at("page")
                .as_plain_int()
                .and_then(ToPrimitive::to_usize),
            Some(1)
        );
    }

    fn bundle(tmp: &TempDir, text: &str, entity: &str, suffix: &str) -> std::path::PathBuf {
        let source = tmp.join(format!("source.{suffix}"));
        let extracted = tmp.join("text.txt");
        fs::write(
            &source,
            if suffix == "pdf" {
                b"%PDF-fabricated".as_slice()
            } else {
                text.as_bytes()
            },
        )
        .unwrap();
        fs::write(&extracted, text).unwrap();
        create_intake(IntakeOptions {
            source: &source,
            text: &extracted,
            output: &tmp.join("bundle"),
            entity,
            period: "2026-03-31",
            origin: "manual",
            version: "",
        })
        .unwrap()
    }
    fn set(value: &mut Json, keys: &[&str], replacement: Json) {
        let Json::Object(pairs) = value else { panic!() };
        if keys.len() == 1 {
            if let Some((_, value)) = pairs.iter_mut().find(|(key, _)| key.is(keys[0])) {
                *value = replacement;
            } else {
                pairs.push((PyStr::from(keys[0]), replacement));
            }
        } else {
            set(
                &mut pairs.iter_mut().find(|(key, _)| key.is(keys[0])).unwrap().1,
                &keys[1..],
                replacement,
            );
        }
    }
    fn reviewed(path: &Path) -> Json {
        let mut value = json(
            &SourceSnapshot::capture(&path.join("document-review.example.json"), "review").unwrap(),
        )
        .unwrap();
        set(&mut value, &["reviewer_initials"], Json::str("XY"));
        set(&mut value, &["reviewed_on"], Json::str("2026-04-10"));
        set(&mut value, &["source_text_checked"], Json::Bool(true));
        fs::write(path.join(REVIEW_NAME), encoded(&value)).unwrap();
        value
    }
    fn source_text() -> String {
        fs::read_to_string(test_support::examples().join("document-intake/invoice.txt")).unwrap()
    }

    #[test]
    fn copying_the_review_template_does_not_confirm_transcription() {
        let tmp = TempDir::new();
        let path = bundle(&tmp, &source_text(), "Demo", "txt");
        fs::copy(
            path.join("document-review.example.json"),
            path.join(REVIEW_NAME),
        )
        .unwrap();
        let loaded = load_document(&path).unwrap();
        let issue = "Record the reviewer, date and confirmation against the original document.";
        assert_eq!(loaded.issues, [issue]);
        let rendered = render_document(&loaded);
        assert!(rendered.contains(issue));
        assert!(!rendered.contains("Transcription review recorded."));
        let (findings, _) = document_controls(&[loaded], Some("Demo"), Some("2026-03-31"));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "DOCUMENT_REVIEW_REQUIRED");
        assert_eq!(findings[0].status, "NOT_READY");
    }
    #[test]
    fn reviewed_gst_must_share_the_total_sign_and_not_exceed_it() {
        for (total, gst, invalid) in [
            ("110.00", "-10.00", true),
            ("110.00", "120.00", true),
            ("-110.00", "-10.00", false),
        ] {
            let tmp = TempDir::new();
            let text = source_text()
                .replace("Total: 110.00", &format!("Total: {total}"))
                .replace("GST: 10.00", &format!("GST: {gst}"));
            let path = bundle(&tmp, &text, "Demo", "txt");
            reviewed(&path);
            let loaded = load_document(&path).unwrap();
            if invalid {
                assert_eq!(
                    loaded.issues,
                    ["Observed GST has a different sign from the total or exceeds it."]
                );
            } else {
                assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
            }
        }
    }
    #[cfg(unix)]
    #[test]
    fn extracted_text_symlink_cannot_escape_the_document_bundle() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new();
        let path = bundle(&tmp, &source_text(), "Demo", "txt");
        let outside = tmp.join("outside.txt");
        let prior = b"fabricated text outside this bundle";
        fs::write(&outside, prior).unwrap();
        let member = path.join(TEXT_NAME);
        fs::remove_file(&member).unwrap();
        symlink(&outside, &member).unwrap();
        assert_eq!(
            load_document(&path).unwrap_err(),
            "extracted.txt must stay inside its document bundle."
        );
        assert_eq!(fs::read(&outside).unwrap(), prior);
        assert_eq!(fs::read_link(&member).unwrap(), outside);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one table of the 15 benchmark documents"
    )]
    fn all_fifteen_fabricated_transcription_benchmarks() {
        let benchmark = SourceSnapshot::capture(
            &test_support::examples().join("document-intake/benchmark.json"),
            "benchmark",
        )
        .unwrap();
        let benchmark = json(&benchmark).unwrap();
        let cases = benchmark.at("cases").as_array().expect("benchmark list");
        assert_eq!(cases.len(), 15);
        for case in cases {
            let tmp = TempDir::new();
            let mut text = source_text();
            let replacements = case.at("replace").as_array().expect("replace list");
            for replacement in replacements {
                let [from, to]: &[Json; 2] = replacement
                    .as_array()
                    .and_then(|pair| pair.try_into().ok())
                    .expect("replacement pair");
                text = text.replace(
                    &loader::json_text(from).unwrap(),
                    &loader::json_text(to).unwrap(),
                );
            }
            text.push_str(&loader::json_text(case.at("append")).unwrap());
            let path = bundle(&tmp, &text, "Cedar and Pine Consulting Pty Ltd", "txt");
            let draft = json(
                &SourceSnapshot::capture(&path.join("document-review.example.json"), "draft")
                    .unwrap(),
            )
            .unwrap();
            let expected = case.at("expected").as_object().expect("expected object");
            let id = pyjson::canonical(case.at("id"));
            for (field, value) in expected {
                assert!(
                    pyjson::py_eq(
                        draft
                            .at("fields")
                            .get(&field.os_text())
                            .unwrap()
                            .at("value"),
                        value,
                        false
                    ),
                    "{id}:{field:?}"
                );
            }
            let mut unresolved: Vec<_> = FIELDS
                .iter()
                .filter(|(name, _)| matches!(draft.at("fields").at(name).at("value"), Json::Null))
                .map(|(name, _)| (*name).to_owned())
                .collect();
            unresolved.sort();
            let expected = case.at("unresolved").as_array().expect("unresolved list");
            let mut expected: Vec<_> = expected
                .iter()
                .map(|v| loader::json_text(v).unwrap())
                .collect();
            expected.sort();
            assert_eq!(unresolved, expected);
            if let Some(page) = case.get("total_page") {
                assert!(pyjson::py_eq(
                    draft.at("fields").at("total").at("page"),
                    page,
                    false
                ));
            }
            assert_eq!(
                load_document(&path).unwrap().issues,
                ["Human transcription review is missing."]
            );
            reviewed(&path);
            let loaded = load_document(&path).unwrap();
            let id = pyjson::canonical(case.at("id"));
            assert_eq!(loaded.issues.is_empty(), unresolved.is_empty(), "{id}");
        }
    }
    #[test]
    fn corrections_require_a_reason_and_keep_original_observations() {
        let tmp = TempDir::new();
        let path = bundle(
            &tmp,
            &source_text().replace("110.00", "unreadable"),
            "Demo",
            "txt",
        );
        let mut review = reviewed(&path);
        set(
            &mut review,
            &["fields", "total", "value"],
            Json::str("110.00"),
        );
        set(&mut review, &["fields", "total", "page"], Json::int(1));
        fs::write(path.join(REVIEW_NAME), encoded(&review)).unwrap();
        assert!(
            load_document(&path)
                .unwrap()
                .issues
                .iter()
                .any(|s| s.contains("explain the correction"))
        );
        set(
            &mut review,
            &["fields", "total", "note"],
            Json::str("Read 110.00 on the original page."),
        );
        fs::write(path.join(REVIEW_NAME), encoded(&review)).unwrap();
        let loaded = load_document(&path).unwrap();
        assert!(loaded.issues.is_empty());
        let rows = loaded
            .manifest
            .at("fields")
            .at("total")
            .as_array()
            .expect("loaded total field must be an array");
        assert!(rows[0].at("raw").is_str("unreadable"));
        let sheet = render_document(&loaded);
        assert!(sheet.contains("\"110.00\""));
        assert!(sheet.contains("\"unreadable\""));
    }
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one table of malformed review values"
    )]
    fn malformed_human_review_values_and_pages_fail_closed() {
        for (keys, value, expected) in [
            (
                vec!["intake_sha256"],
                Json::str(&"0".repeat(64)),
                "different intake bytes",
            ),
            (vec!["source_text_checked"], Json::str("true"), "boolean"),
            (vec!["reviewed_on"], Json::str("01/02/2026"), "ISO date"),
            (
                vec!["fields", "total", "value"],
                Json::str("1e2"),
                "decimal string",
            ),
            (vec!["fields", "total", "value"], Json::Bool(true), "string"),
            (
                vec!["fields", "total", "value"],
                Json::Float(110.0),
                "string",
            ),
            (
                vec!["fields", "total", "page"],
                Json::Bool(true),
                "identify a page",
            ),
            (
                vec!["fields", "total", "page"],
                Json::int(2),
                "identify a page",
            ),
            (
                vec!["fields", "total", "page"],
                Json::Null,
                "identify a page",
            ),
            (
                vec!["fields", "total", "approved"],
                Json::Bool(true),
                "review shape",
            ),
            (vec!["approved"], Json::Bool(true), "review schema"),
            (
                vec!["reviewer_initials"],
                Json::str("XY\u{1b}[2J"),
                "control",
            ),
        ] {
            let tmp = TempDir::new();
            let path = bundle(&tmp, &source_text(), "Demo", "txt");
            let mut review = reviewed(&path);
            set(&mut review, &keys, value);
            fs::write(path.join(REVIEW_NAME), encoded(&review)).unwrap();
            assert!(
                load_document(&path).unwrap_err().contains(expected),
                "{keys:?}"
            );
        }
    }
    #[test]
    fn document_bytes_context_and_duplicate_occurrences_are_bound_to_the_pack() {
        let tmp = TempDir::new();
        let path = bundle(
            &tmp,
            &source_text(),
            "Cedar and Pine Consulting Pty Ltd",
            "txt",
        );
        reviewed(&path);
        let docs = vec![load_document(&path).unwrap(), load_document(&path).unwrap()];
        let (findings, evidence) =
            document_controls(&docs, Some("Other entity"), Some("2026-06-30"));
        assert_eq!(
            findings.iter().map(|f| f.code.as_str()).collect::<Vec<_>>(),
            [
                "DOCUMENT_CONTEXT_MISMATCH",
                "DOCUMENT_CONTEXT_MISMATCH",
                "DOCUMENT_DUPLICATE"
            ]
        );
        assert_eq!(evidence.len(), 8);
        let (findings, _) = document_controls(&docs[..1], None, None);
        assert!(findings.is_empty());
        let mut pack = test_support::ready_pack();
        let (findings, evidence) = document_controls(
            &docs[..1],
            Some("Cedar and Pine Consulting Pty Ltd"),
            Some("2026-03-31"),
        );
        pack.findings.extend(findings);
        pack.source_evidence.extend(evidence);
        let output = tmp.join("pack");
        crate::report::write_review_pack(&pack, &output).unwrap();
        assert!(crate::viewer::render_review_sheet(&output, std::slice::from_ref(&path)).is_ok());
        let mut review = reviewed(&path);
        set(&mut review, &["reviewer_initials"], Json::str("YZ"));
        fs::write(path.join(REVIEW_NAME), encoded(&review)).unwrap();
        assert!(
            crate::viewer::render_review_sheet(&output, &[path])
                .unwrap_err()
                .contains("Document bytes or order")
        );
    }
    #[test]
    fn original_text_intake_and_review_tampering_are_refused() {
        for filename in ["original.txt", TEXT_NAME, INTAKE_NAME] {
            let tmp = TempDir::new();
            let path = bundle(&tmp, &source_text(), "Demo", "txt");
            reviewed(&path);
            let text = fs::read_to_string(path.join(filename))
                .unwrap()
                .replace("110.00", "120.00");
            fs::write(path.join(filename), text).unwrap();
            assert!(load_document(&path).is_err());
        }
        let tmp = TempDir::new();
        let path = bundle(&tmp, &source_text(), "Demo", "pdf");
        reviewed(&path);
        let loaded = load_document(&path).unwrap();
        assert!(loaded.issues.is_empty());
        assert!(
            loaded
                .manifest
                .at("source")
                .at("filename")
                .is_str("original.pdf")
        );
    }
    #[test]
    fn intake_is_exclusive_and_original_sources_are_never_overwritten() {
        let tmp = TempDir::new();
        let path = bundle(&tmp, &source_text(), "Demo", "txt");
        let original = fs::read(tmp.join("source.txt")).unwrap();
        let options = IntakeOptions {
            source: &tmp.join("source.txt"),
            text: &tmp.join("text.txt"),
            output: &path,
            entity: "Demo",
            period: "2026-03-31",
            origin: "manual",
            version: "",
        };
        assert!(
            create_intake(options)
                .unwrap_err()
                .contains("new output directory")
        );
        assert_eq!(fs::read(tmp.join("source.txt")).unwrap(), original);
    }

    #[cfg(windows)]
    #[test]
    fn intake_at_the_root_of_a_missing_drive_is_refused() {
        // No prefix of the root resolves, so it is kept as given and has no parent.
        let root = (b'A'..=b'Z')
            .map(|letter| std::path::PathBuf::from(format!("{}:\\", letter as char)))
            .find(|root| !root.exists())
            .expect("a drive letter with no volume");
        let tmp = TempDir::new();
        let text = source_text();
        fs::write(tmp.join("source.txt"), &text).unwrap();
        fs::write(tmp.join("text.txt"), &text).unwrap();
        let error = create_intake(IntakeOptions {
            source: &tmp.join("source.txt"),
            text: &tmp.join("text.txt"),
            output: &root,
            entity: "Demo",
            period: "2026-03-31",
            origin: "manual",
            version: "",
        })
        .unwrap_err();
        assert!(error.contains("(os error 3)"), "{error}");
        assert!(!root.exists());
    }

    #[test]
    fn intake_can_retry_after_a_partial_write() {
        let tmp = TempDir::new();
        let source = tmp.join("source.txt");
        let extracted = tmp.join("text.txt");
        let output = tmp.join("intake");
        let text = source_text();
        fs::write(&source, &text).unwrap();
        fs::write(&extracted, &text).unwrap();
        let options = || IntakeOptions {
            source: &source,
            text: &extracted,
            output: &output,
            entity: "Demo",
            period: "2026-03-31",
            origin: "manual",
            version: "",
        };
        let mut attempts = 0;
        let error = create_intake_with(options(), |file, content| {
            attempts += 1;
            if attempts == 2 {
                file.write_all(&content[..1])?;
                return Err(io::Error::other("test write interrupted"));
            }
            file.write_all(content)
        })
        .unwrap_err();
        assert_eq!(error, "test write interrupted");
        assert_eq!(attempts, 2);
        assert!(!output.exists());

        create_intake(options()).unwrap();
        assert_eq!(fs::read_to_string(&source).unwrap(), text);
        assert_eq!(fs::read_to_string(&extracted).unwrap(), text);
        assert!(load_document(&output).is_ok());
    }

    #[test]
    fn intake_reports_member_cleanup_failure_and_removes_other_members() {
        let tmp = TempDir::new();
        let source = tmp.join("source.txt");
        let output = tmp.join("intake");
        let replaced = output.join(TEXT_NAME);
        let marker = replaced.join("unowned");
        fs::write(&source, source_text()).unwrap();
        let mut writes = 0;
        let error = create_intake_with(
            IntakeOptions {
                source: &source,
                text: &source,
                output: &output,
                entity: "Demo",
                period: "2026-03-31",
                origin: "manual",
                version: "",
            },
            |file, content| {
                writes += 1;
                if writes == 3 {
                    fs::remove_file(&replaced)?;
                    fs::create_dir(&replaced)?;
                    fs::write(&marker, b"preserve")?;
                    return Err(io::Error::other("test write interrupted"));
                }
                file.write_all(content)
            },
        )
        .unwrap_err();
        assert!(!output.join("original.txt").exists());
        assert!(!output.join(INTAKE_NAME).exists());
        assert_eq!(fs::read(&marker).unwrap(), b"preserve");
        let cleanup_error = fs::remove_file(&replaced).unwrap_err();
        assert_eq!(
            error,
            format!(
                "Document intake write failed (test write interrupted) and its incomplete output could not be removed ({cleanup_error})."
            )
        );
    }

    #[test]
    fn intake_preserves_a_file_created_by_another_writer() {
        let tmp = TempDir::new();
        let source = tmp.join("source.txt");
        let output = tmp.join("intake");
        let unowned = output.join(TEXT_NAME);
        let text = source_text();
        fs::write(&source, &text).unwrap();
        let options = IntakeOptions {
            source: &source,
            text: &source,
            output: &output,
            entity: "Demo",
            period: "2026-03-31",
            origin: "manual",
            version: "",
        };
        let unowned_contents = b"fabricated text from another writer";
        let mut attempts = 0;
        let error = create_intake_with(options, |file, content| {
            attempts += 1;
            file.write_all(content)?;
            fs::write(&unowned, unowned_contents)
        })
        .unwrap_err();

        let already_exists = File::create_new(&unowned).unwrap_err();
        assert_eq!(already_exists.kind(), io::ErrorKind::AlreadyExists);
        assert!(error.starts_with(&format!("Document intake write failed ({already_exists})")));
        assert!(error.contains("its incomplete output could not be removed"));
        assert_eq!(attempts, 1);
        assert_eq!(fs::read(&unowned).unwrap(), unowned_contents);
        assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&source).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn intake_only_creates_missing_parents_when_the_directory_is_writable() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new();
        let source = tmp.join("source.txt");
        let extracted = tmp.join("extracted.txt");
        let text = source_text();
        fs::write(&source, &text).unwrap();
        fs::write(&extracted, &text).unwrap();
        for (name, mode) in [("writable", 0o755), ("read-only", 0o555)] {
            let directory = tmp.join(name);
            let parent = directory.join("missing");
            let output = parent.join("bundle");
            fs::create_dir(&directory).unwrap();
            let permissions = fs::metadata(&directory).unwrap().permissions();
            fs::set_permissions(&directory, fs::Permissions::from_mode(mode)).unwrap();
            // A privileged process may be able to write even under the read-only mode.
            let probe = fs::create_dir(directory.join("probe"));
            let result = create_intake(IntakeOptions {
                source: &source,
                text: &extracted,
                output: &output,
                entity: "Demo",
                period: "2026-03-31",
                origin: "manual",
                version: "",
            });
            fs::set_permissions(&directory, permissions).unwrap();
            match probe {
                Ok(()) => {
                    assert_eq!(
                        fs::canonicalize(result.unwrap()).unwrap(),
                        fs::canonicalize(&output).unwrap()
                    );
                    assert_eq!(
                        fs::read_to_string(output.join("original.txt")).unwrap(),
                        text
                    );
                }
                Err(error) => {
                    assert_eq!(mode, 0o555);
                    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                    assert_eq!(result.unwrap_err(), error.to_string());
                    assert!(!parent.exists());
                    assert!(!output.exists());
                }
            }
            assert_eq!(fs::read_to_string(&source).unwrap(), text);
            assert_eq!(fs::read_to_string(&extracted).unwrap(), text);
        }
    }

    #[test]
    fn intake_refuses_unsupported_original_extensions_and_text_origins() {
        for (suffix, origin, expected) in [
            (
                "csv",
                "manual",
                "Original documents must be .txt or .pdf files.",
            ),
            ("txt", "ocr", "text_origin must be manual or pdf-inspector."),
        ] {
            let tmp = TempDir::new();
            let source = tmp.join(format!("source.{suffix}"));
            let text = tmp.join("extracted.txt");
            let output = tmp.join("bundle");
            fs::write(&source, source_text()).unwrap();
            fs::write(&text, source_text()).unwrap();
            assert_eq!(
                create_intake(IntakeOptions {
                    source: &source,
                    text: &text,
                    output: &output,
                    entity: "Demo",
                    period: "2026-03-31",
                    origin,
                    version: "",
                })
                .unwrap_err(),
                expected
            );
            assert!(!output.exists());
        }
    }

    #[test]
    fn intake_keeps_the_text_size_limit_when_both_roles_use_one_path() {
        let tmp = TempDir::new();
        let source = tmp.join("source.txt");
        let output = tmp.join("intake");
        fs::write(&source, vec![b'x'; MIB + 1]).unwrap();
        let error = create_intake(IntakeOptions {
            source: &source,
            text: &source,
            output: &output,
            entity: "Demo",
            period: "2026-03-31",
            origin: "manual",
            version: "",
        })
        .unwrap_err();
        assert_eq!(
            error,
            format!("source.txt must contain between 1 and {MIB} bytes.")
        );
        assert!(!output.exists());
    }

    #[test]
    fn intake_limits_expanded_observations_even_when_source_text_fits() {
        let tmp = TempDir::new();
        let source = tmp.join("source.txt");
        let output = tmp.join("bundle");
        let text = "Total: 1\n".repeat(20_000);
        assert_eq!(text.len(), 180_000);
        fs::write(&source, text).unwrap();
        assert_eq!(
            create_intake(IntakeOptions {
                source: &source,
                text: &source,
                output: &output,
                entity: "Demo",
                period: "2026-03-31",
                origin: "manual",
                version: "",
            })
            .unwrap_err(),
            "Extracted observations exceed the 1 MiB intake limit."
        );
        assert!(!output.exists());
    }

    #[test]
    fn document_loading_refuses_bad_source_names_and_non_string_versions() {
        let tmp = TempDir::new();
        let path = bundle(&tmp, &source_text(), "Demo", "txt");
        assert!(load_document(&path).is_ok());
        let intake = path.join(INTAKE_NAME);
        let original = json(&SourceSnapshot::capture(&intake, "intake").unwrap()).unwrap();
        for (keys, replacement, expected) in [
            (
                &["source", "filename"][..],
                Json::str("original.csv"),
                "Document source must name original.txt or original.pdf.",
            ),
            (
                &["text_version"][..],
                Json::int(1),
                "text_version must be a possibly empty string of at most 500 characters.",
            ),
        ] {
            let mut manifest = original.clone();
            set(&mut manifest, keys, replacement);
            fs::write(&intake, encoded(&manifest)).unwrap();
            assert_eq!(load_document(&path).err().unwrap(), expected);
        }
    }

    #[test]
    fn document_review_cannot_omit_a_whole_field_decision() {
        let tmp = TempDir::new();
        let path = bundle(&tmp, &source_text(), "Demo", "txt");
        let mut review = reviewed(&path);
        assert!(load_document(&path).is_ok());
        let fields = review.at("fields");
        let retained = fields
            .keys()
            .unwrap()
            .into_iter()
            .filter(|name| !name.is("gst_observed"))
            .map(|name| (name.clone(), fields.at(&name.to_utf8().unwrap()).clone()))
            .collect();
        set(&mut review, &["fields"], Json::Object(retained));
        fs::write(path.join(REVIEW_NAME), encoded(&review)).unwrap();
        assert_eq!(
            load_document(&path).err().unwrap(),
            "Document review must include every field exactly once."
        );
    }

    #[test]
    fn missing_gst_observation_still_requires_human_transcription_review() {
        let tmp = TempDir::new();
        let text = source_text()
            .lines()
            .filter(|line| !line.starts_with("GST:"))
            .collect::<Vec<_>>()
            .join("\n");
        let path = bundle(&tmp, &text, "Demo", "txt");
        let document = load_document(&path).unwrap();
        let rendered = render_document(&document);
        assert!(rendered.contains("GST:\n  no observation"), "{rendered}");
        assert!(rendered.contains("Unresolved: Human transcription review is missing."));
        let (findings, evidence) = document_controls(&[document], Some("Demo"), Some("2026-03-31"));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "DOCUMENT_REVIEW_REQUIRED");
        assert_eq!(findings[0].status, "NOT_READY");
        assert_eq!(findings[0].reason, "Human transcription review is missing.");
        assert_eq!(evidence.len(), 3);
    }

    #[test]
    fn unreadable_and_unresolvable_document_inputs_are_refused() {
        let temp = TempDir::new();
        let dir = temp.join("dir");
        fs::create_dir(&dir).unwrap();
        // A directory opens but cannot be read.
        let error = capture(&dir, 10).err().unwrap();
        assert!(error.starts_with("Cannot read document input "), "{error}");
        let error = member(&dir, "na\0me", 10).err().unwrap();
        assert_eq!(error, "Cannot resolve document input na\0me.");
        // An empty root cannot be made absolute, though the joined name can.
        let error = member(Path::new(""), "name", 10).err().unwrap();
        assert_eq!(error, "Cannot resolve document input name.");
    }
}
