// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::{
    Result,
    calculation_evidence::CalculationEvidence,
    decimal::{self, Decimal},
    engine::CloseReviewPack,
    equity,
    models::{ClientQuery, ExceptionItem, Status},
    pycsv,
    pyjson::{self, Json, PyStr},
    pytext,
    sampling::ReviewSample,
};

pub const PACK_FILE_NAMES: [&str; 4] = [
    "close-review-pack.json",
    "close-summary.md",
    "exceptions.csv",
    "client-queries.csv",
];
pub const EXCEPTION_FIELDS: [&str; 14] = [
    "control",
    "status",
    "tenant",
    "account_id",
    "account_code",
    "account_name",
    "review_group",
    "current_value",
    "prior_value",
    "difference",
    "threshold",
    "percentage_change",
    "reason",
    "reviewer_action",
];
pub const QUERY_FIELDS: [&str; 10] = [
    "query_id",
    "control",
    "tenant",
    "account_id",
    "account_code",
    "account_name",
    "review_group",
    "difference",
    "question",
    "evidence_requested",
];
pub const ACKNOWLEDGEMENT_EFFECT: &str =
    "Acknowledgement is evidence of human review only; it does not approve or close a period.";
pub const CALCULATION_EVIDENCE_EFFECT: &str = "Evidence read from files. This pack made no calculation and contacted no service. A figure here supports review; it does not approve anything. `usable` is true only where the file hangs together, carries a figure and covers this close's period; read the exceptions for why one is false.";
pub const CALCULATION_EVIDENCE_HEADING: &str = "## Calculation evidence";
pub const CALCULATION_EVIDENCE_PREAMBLE: &str = "Read from files supplied to this run. This pack made no calculation and contacted no service. A figure here supports review and approves nothing.";
pub const CALCULATION_EVIDENCE_TABLE_HEADER: &str =
    "| Calculation | Status | Period | Figures | Relied on | Entry digest |";
pub const CALCULATION_EVIDENCE_TABLE_DELIMITER: &str = "| --- | --- | --- | --- | --- | --- |";
pub const NO_CALCULATION_EVIDENCE: &str = "A calculation was required for this close and no evidence file was supplied for it. The exceptions below say which.";
pub const CLIENT_QUERY_PREAMBLE: [&str; 4] = [
    "These are draft questions for the preparer, derived from the exceptions above. Nothing has been sent to anyone. Read and edit them before they reach a client, and record the answers in the firm's own tracker: this pack is evidence of one run, and editing it breaks the check that its files still agree.",
    "",
    "Answering every query does not close the period, and a query nobody raised is not evidence that nothing needs asking.",
    "",
];
pub const PRIOR_ZERO_PERCENTAGE: &str = "n/a (prior period zero)";
pub const COMPONENT: &str = "monthly-close-control-plane";
/// The pack layout a `producer` block declares. Packs without the block are contract 1.
pub const PACK_CONTRACT: &str = "2";
/// The commit recorded in `producer`: the full SHA given in
/// `ACCOUNTING_REVIEW_SOURCE_COMMIT` at build time, else `GITHUB_SHA` when it
/// is a full lowercase commit, as in the release build of a tag, else `unknown`.
pub const SOURCE_COMMIT: &str = source_commit(
    option_env!("ACCOUNTING_REVIEW_SOURCE_COMMIT"),
    option_env!("GITHUB_SHA"),
);
const fn source_commit(explicit: Option<&'static str>, ci: Option<&'static str>) -> &'static str {
    match (explicit, ci) {
        (Some(commit), _) => commit,
        (None, Some(commit)) if is_commit(commit) => commit,
        _ => "unknown",
    }
}
const _: () = assert!(
    option_env!("ACCOUNTING_REVIEW_SOURCE_COMMIT").is_none() || is_commit(SOURCE_COMMIT),
    "ACCOUNTING_REVIEW_SOURCE_COMMIT must be a 40-character lowercase hexadecimal commit"
);
pub const fn is_commit(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !matches!(bytes[index], b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
        index += 1;
    }
    bytes.len() == 40
}
/// Identifies the build that wrote a pack. It holds no time, host or path, so
/// the same build and inputs still write byte-identical packs.
pub fn producer() -> Json {
    Json::object([
        ("commit", Json::str(SOURCE_COMMIT)),
        ("component", Json::str(COMPONENT)),
        ("pack_contract", Json::str(PACK_CONTRACT)),
        ("version", Json::str(env!("CARGO_PKG_VERSION"))),
    ])
}
/// The scope line for a pack's GST review heuristic, from its 2 rendered thresholds.
pub fn gst_tolerance_line(absolute: &str, percentage: &str) -> String {
    format!(
        "- GST reasonableness review heuristic, not a rounding bound: ${absolute} plus {percentage} of the expected GST on sales and purchases, after the declared GST settlements, which the trial balance cannot verify"
    )
}
/// The scope line telling a reviewer that input text was altered.
pub fn redaction_line(count: Option<&Json>) -> Option<String> {
    count.map(|count| {
        format!(
            "- Credential-shaped input values redacted: {}.",
            pyjson::repr(count)
        )
    })
}

pub fn producer_line(producer: &Json) -> String {
    let field = |key| producer.at(key).as_pystr().unwrap().os_text();
    format!(
        "- Produced by: {} {}, commit {}, pack contract {}.",
        field("component"),
        field("version"),
        field("commit"),
        field("pack_contract")
    )
}

pub fn money(value: &Decimal) -> Result<String> {
    value
        .format_places(2.max(-value.exponent()))
        .ok_or_else(|| "decimal fixed-point output exceeds available memory".into())
}
fn optional_money(value: Option<&Decimal>) -> Result<String> {
    value.map(money).transpose().map(Option::unwrap_or_default)
}
pub fn percentage(value: &Decimal) -> Result<String> {
    decimal::with_precision(28, || {
        let scaled = value.mul(&Decimal::parse("100").unwrap());
        let fixed = scaled.format_places(2.max(-scaled.adjusted())).expect(
            "context arithmetic keeps the exponent within EMAX, far below the output ceiling",
        );
        Ok(format!("{fixed}%"))
    })
}
pub fn percentage_cell(item: &ExceptionItem) -> Result<String> {
    if item.percentage_change.is_none()
        && matches!(
            item.control.as_str(),
            "period_variance" | "monthly_movement"
        )
        && item.prior_value.as_ref().is_some_and(Decimal::is_zero)
    {
        return Ok(PRIOR_ZERO_PERCENTAGE.into());
    }
    item.percentage_change
        .as_ref()
        .map(percentage)
        .transpose()
        .map(Option::unwrap_or_default)
}
pub fn csv_safe(value: &str) -> String {
    if value
        .trim_start_matches(|c: char| pytext::is_space(c as u32))
        .starts_with(['=', '+', '-', '@'])
    {
        format!("'{value}")
    } else {
        value.into()
    }
}
pub fn md_cell(value: &str) -> String {
    let mut escaped = String::new();
    for word in value
        .split(|c: char| pytext::is_space(c as u32))
        .filter(|s| !s.is_empty())
    {
        if !escaped.is_empty() {
            escaped.push(' ');
        }
        for ch in word.chars() {
            if matches!(ch, '\\' | '|' | '*' | '`') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
    }
    escaped
}
pub fn note_lines(comment: &str) -> Vec<String> {
    if !comment.contains(['\r', '\n']) {
        return vec![format!("- Comment: {}", md_cell(comment))];
    }
    let mut lines = vec!["- Comment:".into()];
    for raw in pytext::split_lines(comment) {
        let mut line = md_cell(raw);
        if line.starts_with('#') {
            line.insert(0, '\\');
        }
        lines.push(format!("  > {line}").trim_end().into());
    }
    lines
}
pub fn exception_dict(item: &ExceptionItem) -> Result<Json> {
    Ok(Json::object([
        ("control", Json::str(&item.control)),
        ("status", Json::str(item.status.as_str())),
        ("tenant", Json::str(&item.tenant)),
        ("account_id", Json::str(&item.account_id)),
        ("account_code", Json::str(&item.account_code)),
        ("account_name", Json::str(&item.account_name)),
        ("review_group", Json::str(&item.review_group)),
        (
            "current_value",
            Json::str(&optional_money(item.current_value.as_ref())?),
        ),
        (
            "prior_value",
            Json::str(&optional_money(item.prior_value.as_ref())?),
        ),
        (
            "difference",
            Json::str(&optional_money(item.difference.as_ref())?),
        ),
        (
            "threshold",
            Json::str(&optional_money(item.threshold.as_ref())?),
        ),
        ("percentage_change", Json::str(&percentage_cell(item)?)),
        ("reason", Json::str(&item.reason)),
        ("reviewer_action", Json::str(&item.reviewer_action)),
    ]))
}
pub fn query_dict(item: &ClientQuery) -> Result<Json> {
    Ok(Json::object([
        ("query_id", Json::str(&item.query_id)),
        ("control", Json::str(&item.control)),
        ("tenant", Json::str(&item.tenant)),
        ("account_id", Json::str(&item.account_id)),
        ("account_code", Json::str(&item.account_code)),
        ("account_name", Json::str(&item.account_name)),
        ("review_group", Json::str(&item.review_group)),
        (
            "difference",
            Json::str(&optional_money(item.difference.as_ref())?),
        ),
        ("question", Json::str(&item.question)),
        ("evidence_requested", Json::str(&item.evidence_requested)),
    ]))
}
fn strings(values: &[String]) -> Json {
    Json::Array(values.iter().map(|s| Json::str(s)).collect())
}
pub fn evidence_entry(pack: &CloseReviewPack, item: &CalculationEvidence) -> Result<Json> {
    Ok(Json::object([
        ("label", Json::str(&item.label)),
        ("schema", Json::str(&item.schema)),
        ("provider", Json::str(&item.provider)),
        ("calculator", Json::str(&item.calculator)),
        ("period", Json::str(&item.period)),
        ("status", Json::str(&item.status)),
        ("engine", Json::str(&item.engine)),
        ("calculation_sha256", Json::str(&item.calculation_sha256)),
        ("file_sha256", Json::str(&item.sha256)),
        ("synthetic_input", Json::Bool(item.synthetic_input)),
        ("rate_tables", strings(&item.rate_tables)),
        ("advisory_notes", strings(&item.advisory_notes)),
        (
            "values",
            Json::Object(
                item.values
                    .iter()
                    .map(|(key, value)| Ok((PyStr::from(key.as_str()), Json::str(&money(value)?))))
                    .collect::<Result<_>>()?,
            ),
        ),
        ("usable", Json::Bool(pack.relied_on.contains(&item.label))),
    ]))
}
pub fn entry_digest(entry: &Json) -> Result<String> {
    Ok(crate::sha256(
        pyjson::canonical_utf8(entry)
            .map_err(str::to_owned)?
            .as_bytes(),
    ))
}
pub const REVIEW_SAMPLE_HEADING: &str = "## Review sample";

pub fn review_sample_json(sample: &ReviewSample) -> Json {
    let accounts = sample
        .selected_accounts
        .iter()
        .map(|a| {
            Json::object([
                ("account_code", Json::str(&a.account_code)),
                ("account_id", Json::str(&a.account_id)),
                ("account_name", Json::str(&a.account_name)),
                ("section", Json::str(&a.section)),
                ("tenant", Json::str(&a.tenant)),
            ])
        })
        .collect();
    Json::object([
        ("algorithm", Json::str(&sample.algorithm)),
        (
            "population",
            Json::Int(num_bigint::BigInt::from(sample.population)),
        ),
        (
            "requested",
            Json::Int(num_bigint::BigInt::from(sample.requested)),
        ),
        ("seed", Json::str(&sample.seed)),
        (
            "selected",
            Json::Int(num_bigint::BigInt::from(sample.selected)),
        ),
        ("selected_accounts", Json::Array(accounts)),
    ])
}

pub fn review_sample_lines(sample: &Json) -> Vec<String> {
    let str_field =
        |obj: &Json, key: &str| obj.at(key).as_pystr().expect("validated string").os_text();
    let int_field = |obj: &Json, key: &str| {
        obj.at(key)
            .as_plain_int()
            .expect("validated int")
            .to_string()
    };
    let accounts = sample.at("selected_accounts").as_array().unwrap();
    let mut lines = vec![
        "Deterministic hash-ranked sample across all current trial-balance accounts for additional human inspection. It does not filter or suppress control exceptions.".into(),
        String::new(),
        format!("- Algorithm: `{}`", str_field(sample, "algorithm")),
        format!("- Seed: {}", pytext::repr(&str_field(sample, "seed"))),
        format!(
            "- Selected: {} of {} current trial-balance account(s) (requested {}).",
            int_field(sample, "selected"),
            int_field(sample, "population"),
            int_field(sample, "requested")
        ),
        String::new(),
    ];
    if accounts.is_empty() {
        lines.push("No accounts were selected.".into());
    } else {
        lines.extend([
            "| Rank | Tenant | Account ID | Account | Section |".into(),
            "| ---: | --- | --- | --- | --- |".into(),
        ]);
        for (index, item) in accounts.iter().enumerate() {
            lines.push(format!(
                "| {} | {} | {} | {} | {} |",
                index + 1,
                md_cell(&str_field(item, "tenant")),
                md_cell(&str_field(item, "account_id")),
                md_cell(&account_name(
                    &str_field(item, "account_code"),
                    &str_field(item, "account_name"),
                    &str_field(item, "account_id"),
                )),
                md_cell(&str_field(item, "section")),
            ));
        }
    }
    lines
}

#[expect(
    clippy::too_many_lines,
    reason = "one JSON field per pack field, in order"
)]
pub fn as_json(pack: &CloseReviewPack) -> Result<Json> {
    let acknowledgement = pack.acknowledgement.as_ref().map_or(Json::Null, |a| {
        Json::object([
            ("reviewer_initials", Json::str(&a.reviewer_initials)),
            ("reviewed_on", Json::str(&a.reviewed_on.iso())),
            ("comment", Json::str(&a.comment)),
            ("effect", Json::str(ACKNOWLEDGEMENT_EFFECT)),
        ])
    });
    let mut thresholds = Json::object([
        (
            "absolute_variance",
            Json::str(&money(&pack.absolute_threshold)?),
        ),
        (
            "percentage_variance",
            Json::str(&percentage(&pack.percentage_threshold)?),
        ),
        (
            "reconciliation_tolerance",
            Json::str(&money(&pack.reconciliation_tolerance)?),
        ),
    ]);
    if let Some((absolute, percent)) = &pack.gst_tolerance {
        thresholds.set("gst_absolute_tolerance", Json::str(&money(absolute)?));
        thresholds.set("gst_percentage_tolerance", Json::str(&percentage(percent)?));
    }
    let mut result = Json::object([
        ("acknowledgement", acknowledgement),
        (
            "client_queries",
            Json::Array(
                pack.client_queries()?
                    .iter()
                    .map(query_dict)
                    .collect::<Result<_>>()?,
            ),
        ),
        ("controls_not_run", strings(&pack.controls_not_run)),
        ("current_report_dates", strings(&pack.current_report_dates)),
        (
            "exceptions",
            Json::Array(
                pack.exceptions
                    .iter()
                    .map(exception_dict)
                    .collect::<Result<_>>()?,
            ),
        ),
        ("overall_status", Json::str(pack.status.as_str())),
        ("prior_report_dates", strings(&pack.prior_report_dates)),
        (
            "source_sha256",
            Json::Object(
                pack.source_hashes
                    .iter()
                    .map(|(k, v)| (PyStr::from(k.as_str()), Json::str(v)))
                    .collect(),
            ),
        ),
        ("thresholds", thresholds),
    ]);
    if !pack.required_controls.is_empty() {
        let runs = pack.required_controls.iter().map(|run| {
            Json::object([
                ("name", Json::str(run.control.as_str())),
                ("state", Json::str(run.state.as_str())),
            ])
        });
        result.set("required_controls", Json::Array(runs.collect()));
    }
    if !pack.calculation_evidence.is_empty() || !pack.required_calculations.is_empty() {
        let mut evidence: Vec<_> = pack.calculation_evidence.iter().collect();
        evidence.sort_by(|a, b| a.label.cmp(&b.label));
        result.set(
            "calculation_evidence",
            Json::object([
                ("required", strings(&pack.required_calculations)),
                (
                    "supplied",
                    Json::Array(
                        evidence
                            .into_iter()
                            .map(|e| evidence_entry(pack, e))
                            .collect::<Result<_>>()?,
                    ),
                ),
                ("effect", Json::str(CALCULATION_EVIDENCE_EFFECT)),
            ]),
        );
    }
    if let Some(equity) = &pack.equity_reconciliation {
        result.set("equity_reconciliation", equity.clone());
    }
    if let Some(producer) = &pack.producer {
        result.set("producer", producer.clone());
    }
    if pack.redacted_credentials > 0 {
        result.set(
            "redacted_credentials",
            Json::int(pack.redacted_credentials as i64),
        );
    }
    if let Some(sample) = &pack.review_sample {
        result.set("review_sample", review_sample_json(sample));
    }
    Ok(result)
}
pub fn required_controls_line(runs: &[String]) -> String {
    format!("- Required controls: {}.", runs.join(", "))
}
pub fn required_control_run(name: &str, state: &str) -> String {
    format!("{name} ({state})")
}
fn absent(value: &str) -> &str {
    if value.is_empty() { "n/a" } else { value }
}
pub fn account_name(code: &str, name: &str, id: &str) -> String {
    let pieces: Vec<_> = [code, name].into_iter().filter(|s| !s.is_empty()).collect();
    if pieces.is_empty() {
        absent(id).into()
    } else {
        pieces.join(" / ")
    }
}
#[expect(
    clippy::too_many_lines,
    reason = "writes the summary sections in output order"
)]
pub fn as_markdown(pack: &CloseReviewPack) -> Result<PyStr> {
    let queries = pack.client_queries()?;
    let blocked = pack
        .exceptions
        .iter()
        .filter(|e| e.status == Status::Blocked)
        .count();
    let review = pack
        .exceptions
        .iter()
        .filter(|e| e.status == Status::Review)
        .count();
    let controls = pack.controls_not_run.join(", ");
    let mut lines = vec!["# Monthly Close Review Pack".into(),String::new(),format!("**Overall status: {}**",pack.status.as_str()),String::new(),
        "This pack is a review aid. It does not approve a close, post a journal, make a payment, lodge a return, or lock a period.".into(),String::new(),"## Scope".into(),String::new(),
        format!("- Current report date(s): {}",pack.current_report_dates.join(", ")),format!("- Prior report date(s): {}",pack.prior_report_dates.join(", ")),
        format!("- Material variance thresholds: ${} and {}",money(&pack.absolute_threshold)?,percentage(&pack.percentage_threshold)?),
        format!("- Reconciliation tolerance: ${}",money(&pack.reconciliation_tolerance)?),format!("- Exceptions: {} total; {blocked} blocked; {review} requiring review.",pack.exceptions.len()),
        format!("- Client queries drafted: {}.",queries.len()),format!("- Controls not run: {}.",if controls.is_empty() {"none"} else {&controls}),
    ];
    if !pack.required_controls.is_empty() {
        let runs: Vec<_> = pack
            .required_controls
            .iter()
            .map(|run| required_control_run(run.control.as_str(), run.state.as_str()))
            .collect();
        lines.push(required_controls_line(&runs));
    }
    if let Some((absolute, percent)) = &pack.gst_tolerance {
        lines.push(gst_tolerance_line(&money(absolute)?, &percentage(percent)?));
    }
    if pack.redacted_credentials > 0 {
        lines.extend(redaction_line(Some(&Json::int(
            pack.redacted_credentials as i64,
        ))));
    }
    lines.extend(pack.producer.as_ref().map(producer_line));
    lines.extend([String::new(), "## Source evidence".into(), String::new()]);
    for (name, digest) in &pack.source_hashes {
        lines.push(format!("- `{name}`: `{digest}`"));
    }
    if !pack.calculation_evidence.is_empty() || !pack.required_calculations.is_empty() {
        lines.extend([
            String::new(),
            CALCULATION_EVIDENCE_HEADING.into(),
            String::new(),
            CALCULATION_EVIDENCE_PREAMBLE.into(),
            String::new(),
        ]);
        let required = pack
            .required_calculations
            .iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join("; ");
        lines.extend([
            format!(
                "Required: {}",
                if required.is_empty() {
                    "none"
                } else {
                    &required
                }
            ),
            String::new(),
        ]);
        if pack.calculation_evidence.is_empty() {
            lines.push(NO_CALCULATION_EVIDENCE.into());
        } else {
            lines.extend([
                CALCULATION_EVIDENCE_TABLE_HEADER.into(),
                CALCULATION_EVIDENCE_TABLE_DELIMITER.into(),
            ]);
            let mut evidence: Vec<_> = pack.calculation_evidence.iter().collect();
            evidence.sort_by(|a, b| a.label.cmp(&b.label));
            for item in evidence {
                let figures = item
                    .values
                    .iter()
                    .map(|(name, value)| money(value).map(|v| format!("{name} {v}")))
                    .collect::<Result<Vec<_>>>()?
                    .join("; ");
                lines.push(format!(
                    "| {} | {} | {} | {} | {} | {} |",
                    md_cell(&item.label),
                    md_cell(&item.status),
                    md_cell(absent(&item.period)),
                    md_cell(absent(&figures)),
                    if pack.relied_on.contains(&item.label) {
                        "yes"
                    } else {
                        "no"
                    },
                    entry_digest(&evidence_entry(pack, item)?)?
                ));
            }
        }
    }
    let mut equity_range = None;
    if let Some(equity) = &pack.equity_reconciliation {
        lines.extend([
            String::new(),
            "## Equity reconciliation".into(),
            String::new(),
        ]);
        let start = lines.len();
        lines.extend(equity::summary_lines(equity));
        equity_range = Some(start..lines.len());
    }
    lines.extend([String::new(), "## Exceptions".into(), String::new()]);
    if pack.exceptions.is_empty() {
        lines.push("No exceptions were raised. A human must still decide whether the close is appropriate.".into());
    } else {
        lines.extend([
            "| Status | Control | Tenant | Account | Difference | Reason |".into(),
            "| --- | --- | --- | --- | ---: | --- |".into(),
        ]);
        for item in &pack.exceptions {
            lines.push(format!(
                "| {} | {} | {} | {} | {} | {} |",
                item.status.as_str(),
                item.control,
                md_cell(absent(&item.tenant)),
                md_cell(&account_name(
                    &item.account_code,
                    &item.account_name,
                    &item.account_id
                )),
                absent(&optional_money(item.difference.as_ref())?),
                md_cell(&item.reason)
            ));
        }
    }
    lines.extend([String::new(), "## Client queries".into(), String::new()]);
    lines.extend(CLIENT_QUERY_PREAMBLE.map(str::to_owned));
    if queries.is_empty() {
        lines.push("No exception raised a question for the client. Every exception in this pack, if any, is one the firm settles from its own records.".into());
    } else {
        lines.extend([
            "| Query | Control | Tenant | Account | Difference | Question | Evidence requested |"
                .into(),
            "| --- | --- | --- | --- | ---: | --- | --- |".into(),
        ]);
        for item in queries {
            lines.push(format!(
                "| {} | {} | {} | {} | {} | {} | {} |",
                item.query_id,
                item.control,
                md_cell(absent(&item.tenant)),
                md_cell(&account_name(
                    &item.account_code,
                    &item.account_name,
                    &item.account_id
                )),
                absent(&optional_money(item.difference.as_ref())?),
                md_cell(&item.question),
                md_cell(&item.evidence_requested)
            ));
        }
    }
    if let Some(sample) = &pack.review_sample {
        lines.extend([String::new(), REVIEW_SAMPLE_HEADING.into(), String::new()]);
        lines.extend(review_sample_lines(&review_sample_json(sample)));
    }
    lines.extend([
        String::new(),
        "## Human acknowledgement".into(),
        String::new(),
    ]);
    if let Some(a) = &pack.acknowledgement {
        lines.extend([
            format!("- Reviewer initials: {}", md_cell(&a.reviewer_initials)),
            format!("- Reviewed on: {}", a.reviewed_on.iso()),
        ]);
        lines.extend(note_lines(&a.comment));
        lines.push("- Effect: acknowledgement records a human action only; it does not change the control status or approve a close.".into());
    } else {
        lines.push(
            "No reviewer acknowledgement was supplied. This does not create or imply an approval."
                .into(),
        );
    }
    lines.push(String::new());
    let mut points = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if index != 0 {
            points.push(10);
        }
        let value = if equity_range.as_ref().is_some_and(|r| r.contains(&index)) {
            PyStr::from_os_text(line)
        } else {
            PyStr::from(line.as_str())
        };
        points.extend(value.0);
    }
    Ok(PyStr(points))
}
fn csv(records: impl IntoIterator<Item = Json>, fields: &[&str], guarded: &[&str]) -> String {
    let mut output = pycsv::write_record(fields);
    for record in records {
        let values: Vec<_> = fields
            .iter()
            .map(|key| {
                let raw = record.at(key).as_pystr().unwrap().to_utf8().unwrap();
                if guarded.contains(key) {
                    csv_safe(&raw)
                } else {
                    raw
                }
            })
            .collect();
        output.push_str(&pycsv::write_record(
            &values.iter().map(String::as_str).collect::<Vec<_>>(),
        ));
    }
    output
}
pub fn as_csv(pack: &CloseReviewPack) -> Result<String> {
    Ok(csv(
        pack.exceptions
            .iter()
            .map(exception_dict)
            .collect::<Result<Vec<_>>>()?,
        &EXCEPTION_FIELDS,
        &[
            "tenant",
            "account_id",
            "account_code",
            "account_name",
            "review_group",
        ],
    ))
}
pub fn as_query_csv(pack: &CloseReviewPack) -> Result<String> {
    Ok(csv(
        pack.client_queries()?
            .iter()
            .map(query_dict)
            .collect::<Result<Vec<_>>>()?,
        &QUERY_FIELDS,
        &[
            "tenant",
            "account_id",
            "account_code",
            "account_name",
            "review_group",
            "question",
            "evidence_requested",
        ],
    ))
}
pub(crate) fn utf8_bom(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(3 + text.len());
    bytes.extend_from_slice(b"\xef\xbb\xbf");
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

pub fn rendered(pack: &CloseReviewPack) -> Result<[Vec<u8>; 4]> {
    let native = |s: String| {
        if cfg!(windows) {
            s.replace('\n', "\r\n").into_bytes()
        } else {
            s.into_bytes()
        }
    };
    let csv = |s: String| utf8_bom(&s);
    let markdown = as_markdown(pack)?;
    let markdown = if cfg!(windows) {
        let mut points = Vec::with_capacity(markdown.0.len());
        for cp in markdown.0 {
            if cp == 10 {
                points.push(13);
            }
            points.push(cp);
        }
        PyStr(points)
    } else {
        markdown
    };
    Ok([
        native(pyjson::pretty(&as_json(pack)?) + "\n"),
        pyjson::encode_utf8(&markdown)?.into_bytes(),
        csv(as_csv(pack)?),
        csv(as_query_csv(pack)?),
    ])
}

#[cfg(test)]
mod source_commit_tests {
    use super::*;

    #[test]
    fn the_explicit_commit_wins_then_a_full_ci_commit_then_unknown() {
        let explicit = "1111111111111111111111111111111111111111";
        let ci = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(source_commit(Some(explicit), Some(ci)), explicit);
        assert_eq!(source_commit(None, Some(ci)), ci);
        for malformed in [
            "0123456789ABCDEF0123456789ABCDEF01234567",
            "0123456789abcdef0123456789abcdef0123456",
            "0123456789abcdef0123456789abcdef012345678",
            "0123456789abcdef0123456789abcdef0123456g",
        ] {
            assert_eq!(
                source_commit(None, Some(malformed)),
                "unknown",
                "{malformed}"
            );
        }
        assert_eq!(source_commit(None, None), "unknown");
    }

    #[test]
    fn the_producer_names_the_built_commit() {
        assert_eq!(
            producer()
                .at("commit")
                .as_pystr()
                .unwrap()
                .to_utf8()
                .unwrap(),
            SOURCE_COMMIT
        );
    }
}

#[cfg(test)]
mod output_ceiling_tests {
    use super::*;
    use crate::engine::{ReviewConfig, review_close};

    const CEILING: &str = "decimal fixed-point output exceeds available memory";

    fn pack() -> CloseReviewPack {
        let examples = crate::test_support::examples();
        let mut config = ReviewConfig::new(
            examples.join("current_trial_balance.csv"),
            examples.join("prior_trial_balance.csv"),
        );
        config.subledger_path = Some(examples.join("subledger_balances.csv"));
        review_close(&config).unwrap()
    }

    fn huge() -> Decimal {
        Decimal::parse("1E+999999999999999999").unwrap()
    }

    #[test]
    fn calculation_evidence_past_the_output_ceiling_is_refused() {
        let mut pack = pack();
        pack.calculation_evidence.push(CalculationEvidence {
            label: "synthetic".into(),
            path: "evidence.json".into(),
            sha256: "0".repeat(64),
            schema: "synthetic".into(),
            provider: "synthetic".into(),
            calculator: "synthetic".into(),
            period: "2026-07".into(),
            status: "COMPUTED".into(),
            engine: "synthetic".into(),
            calculation_sha256: "0".repeat(64),
            values: [("levy".to_owned(), huge())].into(),
            rate_tables: vec![],
            advisory_notes: vec![],
            synthetic_input: true,
            findings: vec![],
        });
        assert_eq!(as_json(&pack).unwrap_err(), CEILING);
        assert_eq!(as_markdown(&pack).unwrap_err(), CEILING);
    }

    #[test]
    fn a_client_query_difference_past_the_output_ceiling_is_refused() {
        let mut pack = pack();
        assert!(!pack.client_queries().unwrap().is_empty());
        for item in &mut pack.exceptions {
            item.difference = Some(huge());
        }
        assert_eq!(as_json(&pack).unwrap_err(), CEILING);
        assert_eq!(as_query_csv(&pack).unwrap_err(), CEILING);
    }
}
