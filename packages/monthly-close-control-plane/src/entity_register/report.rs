// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::{
    Classification, DIGEST_SCOPE_NOTICE, EntityRecord, EntityRegisterOutput, EntityResult,
    ExceptionItem, GstBasStatus, POLICY_VERSION, REVIEW_NOTICE, SCOPE_LIMITATIONS, SourceKind,
    SourceRegister, TaxConfig,
};
use crate::pyjson::{self, Json};
use std::{collections::BTreeMap, fmt::Write as _};

fn record_to_json(source_id: &str, rec: &EntityRecord) -> Json {
    let (basis, frequency) = rec.tax.labels();
    Json::object([
        ("source_id", Json::str(source_id)),
        ("entity_type", Json::str(rec.entity_type.as_str())),
        ("abn", rec.abn.output().map_or(Json::Null, Json::str)),
        ("acn", rec.acn.output().map_or(Json::Null, Json::str)),
        ("gst_basis", basis.map_or(Json::Null, Json::str)),
        ("bas_frequency", frequency.map_or(Json::Null, Json::str)),
        (
            "group_id",
            rec.group_id.as_deref().map_or(Json::Null, Json::str),
        ),
    ])
}

fn entity_to_json(e: &EntityResult<'_>) -> Json {
    let classes: Vec<Json> = e
        .classifications
        .iter()
        .map(|c| Json::str(c.as_str()))
        .collect();
    let recs: Vec<Json> = e
        .records
        .iter()
        .map(|row| record_to_json(row.source_id, row.record))
        .collect();
    Json::object([
        ("entity_id", Json::str(e.entity_id)),
        ("classification", Json::str(e.classifications[0].as_str())),
        ("classifications", Json::Array(classes)),
        ("gst_bas_status", Json::str(e.gst_bas_status.as_str())),
        (
            "present_in_sources",
            Json::Array(
                e.present_in_sources
                    .iter()
                    .copied()
                    .map(Json::str)
                    .collect(),
            ),
        ),
        (
            "missing_from_sources",
            Json::Array(
                e.missing_from_sources
                    .iter()
                    .copied()
                    .map(Json::str)
                    .collect(),
            ),
        ),
        ("records", Json::Array(recs)),
    ])
}

fn exception_to_json(ex: &ExceptionItem<'_>) -> Json {
    Json::object([
        ("classification", Json::str(ex.classification.as_str())),
        ("entity_id", Json::str(ex.entity_id)),
        (
            "source_ids",
            Json::Array(ex.source_ids.iter().copied().map(Json::str).collect()),
        ),
        ("detail", Json::str(&ex.detail)),
    ])
}

fn source_to_json(s: &SourceRegister) -> Json {
    Json::object([
        ("source_id", Json::str(&s.source_id)),
        (
            "source_kind",
            s.source_kind.map_or(Json::Null, |k| Json::str(k.as_str())),
        ),
        (
            "source_fingerprint_digest",
            s.source_fingerprint_digest
                .as_deref()
                .map_or(Json::Null, Json::str),
        ),
        ("tracks_tax_config", Json::Bool(s.tracks_tax_config)),
        ("entity_count", Json::int(s.entities.len() as i64)),
    ])
}

fn overall_gst_bas_status(total: i64, reconciled: i64, drift: i64) -> GstBasStatus {
    if drift > 0 {
        GstBasStatus::Drift
    } else if reconciled == 0 {
        GstBasStatus::NotAssessed
    } else if reconciled == total {
        GstBasStatus::Reconciled
    } else {
        GstBasStatus::PartiallyAssessed
    }
}

fn count_tax_reporting_sources(sources: &[SourceRegister]) -> usize {
    sources
        .iter()
        .filter(|s| s.entities.iter().any(|e| e.tax != TaxConfig::Unreported))
        .count()
}

fn build_summary(
    sources: &[SourceRegister],
    entities: &[EntityResult<'_>],
    exceptions: &[ExceptionItem<'_>],
) -> (GstBasStatus, Json) {
    use Classification::{
        AbnAcnMismatch, DuplicateEntityKey, EntityTypeOrGroupDrift, GstBasConfigDrift,
        InvalidAbnAcnChecksum, Matched, MissingInSource,
    };
    use GstBasStatus::{Drift, NotAssessed, Reconciled};
    let mut classes: BTreeMap<_, i64> = BTreeMap::new();
    let mut statuses: BTreeMap<_, i64> = BTreeMap::new();
    for entity in entities {
        for &class in &entity.classifications {
            *classes.entry(class).or_default() += 1;
        }
        *statuses.entry(entity.gst_bas_status).or_default() += 1;
    }
    let count = |key| classes.get(&key).copied().unwrap_or(0);
    let gst = |key| statuses.get(&key).copied().unwrap_or(0);
    let total = entities.len() as i64;
    let status = overall_gst_bas_status(total, gst(Reconciled), gst(Drift));
    let class_cnt = |key| Json::int(count(key));
    let summary = Json::object([
        ("source_count", Json::int(sources.len() as i64)),
        ("entity_count", Json::int(total)),
        ("matched_count", class_cnt(Matched)),
        ("exception_entity_count", Json::int(total - count(Matched))),
        ("exception_count", Json::int(exceptions.len() as i64)),
        ("gst_bas_status", Json::str(status.as_str())),
        ("gst_bas_reconciled_count", Json::int(gst(Reconciled))),
        ("gst_bas_drift_count", Json::int(gst(Drift))),
        ("gst_bas_not_assessed_count", Json::int(gst(NotAssessed))),
        ("missing_in_source_count", class_cnt(MissingInSource)),
        ("abn_acn_mismatch_count", class_cnt(AbnAcnMismatch)),
        (
            "invalid_abn_acn_checksum_count",
            class_cnt(InvalidAbnAcnChecksum),
        ),
        ("gst_bas_config_drift_count", class_cnt(GstBasConfigDrift)),
        (
            "entity_type_or_group_drift_count",
            class_cnt(EntityTypeOrGroupDrift),
        ),
        ("duplicate_entity_key_count", class_cnt(DuplicateEntityKey)),
    ]);
    (status, summary)
}

fn build_evidence_payload(
    as_of: &str,
    input_sha256: &str,
    gst_bas_status: GstBasStatus,
    sources: &[SourceRegister],
    summary: Json,
    entities: &[EntityResult<'_>],
    exceptions: &[ExceptionItem<'_>],
) -> Json {
    Json::object([
        ("schema_version", Json::int(1)),
        ("engine_version", Json::str(env!("CARGO_PKG_VERSION"))),
        ("policy_version", Json::str(POLICY_VERSION)),
        ("as_of", Json::str(as_of)),
        ("gst_bas_status", Json::str(gst_bas_status.as_str())),
        ("input_sha256", Json::str(input_sha256)),
        (
            "sources",
            Json::Array(sources.iter().map(source_to_json).collect()),
        ),
        ("summary", summary),
        (
            "entities",
            Json::Array(entities.iter().map(entity_to_json).collect()),
        ),
        (
            "exceptions",
            Json::Array(exceptions.iter().map(exception_to_json).collect()),
        ),
        (
            "scope_limitations",
            Json::Array(SCOPE_LIMITATIONS.iter().map(|s| Json::str(s)).collect()),
        ),
    ])
}

fn render_sources_and_matrix(
    md: &mut String,
    sources: &[SourceRegister],
    entities: &[EntityResult<'_>],
) {
    let _ = writeln!(md, "## Source Registers\n");
    let _ = writeln!(
        md,
        "| Source ID | Kind | Tracks Tax Config | Entities | Fingerprint Digest |"
    );
    let _ = writeln!(md, "| --- | --- | --- | ---: | --- |");
    for s in sources {
        let kind = s.source_kind.map_or("unspecified", SourceKind::as_str);
        let fp = s.source_fingerprint_digest.as_deref().unwrap_or("none");
        let _ = writeln!(
            md,
            "| `{}` | `{kind}` | `{}` | {} | `{fp}` |",
            s.source_id,
            s.tracks_tax_config,
            s.entities.len()
        );
    }
    let _ = writeln!(md, "\n## Entity Comparison Matrix\n");
    let _ = writeln!(
        md,
        "| Entity ID | Classification | All Findings | GST/BAS | Sources Present | Sources Missing |"
    );
    let _ = writeln!(md, "| --- | --- | --- | --- | --- | --- |");
    for e in entities {
        let all: Vec<&str> = e.classifications.iter().map(|c| c.as_str()).collect();
        let missing = if e.missing_from_sources.is_empty() {
            "none".to_string()
        } else {
            e.missing_from_sources.join(", ")
        };
        let _ = writeln!(
            md,
            "| `{}` | `{}` | `{}` | `{}` | `{}` | `{missing}` |",
            e.entity_id,
            e.classifications[0].as_str(),
            all.join(", "),
            e.gst_bas_status.as_str(),
            e.present_in_sources.join(", "),
        );
    }
}

fn gst_bas_summary_line(status: GstBasStatus, tax_sources: usize) -> &'static str {
    match (status, tax_sources) {
        (GstBasStatus::Reconciled, _) => {
            "GST/BAS configuration: reconciled (all entities reconciled across 2+ distinct reporting sources)"
        }
        (GstBasStatus::Drift, _) => {
            "GST/BAS configuration: drift (GST basis or BAS frequency disagrees across reporting sources)"
        }
        (GstBasStatus::PartiallyAssessed, _) => {
            "GST/BAS configuration: partially assessed (some entities were reconciled whilst others lacked GST/BAS fields from 2+ distinct sources)"
        }
        (GstBasStatus::NotAssessed, 0) => {
            "GST/BAS configuration: not assessed (no source provided GST/BAS fields)"
        }
        (GstBasStatus::NotAssessed, 1) => {
            "GST/BAS configuration: not assessed (only 1 source provided GST/BAS fields; at least 2 distinct sources are required to reconcile)"
        }
        (GstBasStatus::NotAssessed, _) => {
            "GST/BAS configuration: not assessed (no entity had GST/BAS fields in 2+ distinct sources)"
        }
    }
}

fn render_exceptions(
    md: &mut String,
    status: GstBasStatus,
    gst_line: &str,
    exceptions: &[ExceptionItem<'_>],
) {
    let _ = writeln!(md, "\n## Exceptions Requiring Review\n");
    if exceptions.is_empty() {
        let msg = match status {
            GstBasStatus::Reconciled => {
                "None. Core entity attributes and GST/BAS configuration reconciled across 2+ distinct sources with valid ABN/ACN check digits.".to_string()
            }
            _ => format!(
                "None. Supplied entity identity, entity type and group attributes matched with valid ABN/ACN check digits. {gst_line}."
            ),
        };
        let _ = writeln!(md, "{msg}");
    } else {
        for ex in exceptions {
            let _ = writeln!(
                md,
                "- `{}` (`{}`): {}",
                ex.classification.as_str(),
                ex.entity_id,
                ex.detail
            );
        }
    }
}

fn review_status(exceptions: &[ExceptionItem<'_>]) -> (&'static str, bool) {
    if exceptions.is_empty() {
        ("PASS", false)
    } else {
        ("REVIEW", true)
    }
}

fn render_markdown(
    as_of: &str,
    input_sha256: &str,
    evidence_sha256: &str,
    gst_bas_status: GstBasStatus,
    sources: &[SourceRegister],
    entities: &[EntityResult<'_>],
    exceptions: &[ExceptionItem<'_>],
) -> String {
    let (status, signoff) = review_status(exceptions);
    let mut md = String::new();
    let _ = writeln!(md, "# Entity Register Reconciliation Workpaper\n");
    let _ = writeln!(
        md,
        "**Overall status: {} | Manager sign-off required: {}**\n",
        status, signoff
    );
    let _ = writeln!(md, "{REVIEW_NOTICE}\n");
    let _ = writeln!(md, "## Scope and Evidence Digests\n");
    let _ = writeln!(md, "- As-of date: `{}` | Policy: `{POLICY_VERSION}`", as_of);
    let gst_line = gst_bas_summary_line(gst_bas_status, count_tax_reporting_sources(sources));
    let _ = writeln!(md, "- {gst_line}");
    let _ = writeln!(md, "- Input SHA-256: `{}`", input_sha256);
    let _ = writeln!(md, "- Evidence SHA-256: `{}`", evidence_sha256);
    let _ = writeln!(md, "- Digest scope: {DIGEST_SCOPE_NOTICE}\n");
    render_sources_and_matrix(&mut md, sources, entities);
    render_exceptions(&mut md, gst_bas_status, gst_line, exceptions);
    let _ = writeln!(md, "\n## Scope Limitations\n");
    for lim in SCOPE_LIMITATIONS {
        let _ = writeln!(md, "- {lim}");
    }
    md
}

pub(super) fn build(
    as_of: &str,
    raw: &str,
    sources: &[SourceRegister],
    entities: &[EntityResult<'_>],
    exceptions: &[ExceptionItem<'_>],
) -> EntityRegisterOutput {
    let input_sha256 = crate::sha256(raw.as_bytes());
    let (status, signoff) = review_status(exceptions);
    let (gst_bas_status, summary) = build_summary(sources, entities, exceptions);
    let payload = build_evidence_payload(
        as_of,
        &input_sha256,
        gst_bas_status,
        sources,
        summary,
        entities,
        exceptions,
    );
    let evidence_sha256 = crate::sha256(pyjson::dumps(&payload, true).as_bytes());
    let markdown = render_markdown(
        as_of,
        &input_sha256,
        &evidence_sha256,
        gst_bas_status,
        sources,
        entities,
        exceptions,
    );
    let json = Json::object([
        ("schema_version", Json::int(1)),
        ("status", Json::str(status)),
        ("requires_manager_signoff", Json::Bool(signoff)),
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("evidence_sha256", Json::str(&evidence_sha256)),
        ("digest_scope_notice", Json::str(DIGEST_SCOPE_NOTICE)),
        ("evidence_payload", payload),
    ]);
    EntityRegisterOutput { json, markdown }
}
