// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::{
    Classification, EntityRecord, EntityResult, EntityType, ExceptionItem, GstBasStatus,
    Identifier, REDACTED_INVALID_ID, SourceRecordRef, SourceRegister, TaxConfig,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    Entity(&'a str),
    Abn(&'a Identifier),
    Acn(&'a Identifier),
}

fn index(sources: &[SourceRegister]) -> BTreeMap<Key<'_>, Vec<SourceRecordRef<'_>>> {
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for src in sources {
        for record in &src.entities {
            let row = SourceRecordRef {
                source_id: &src.source_id,
                record,
            };
            groups
                .entry(Key::Entity(&record.entity_id))
                .or_default()
                .push(row);
            if record.abn.raw().is_some() {
                groups.entry(Key::Abn(&record.abn)).or_default().push(row);
            }
            if record.acn.raw().is_some() {
                groups.entry(Key::Acn(&record.acn)).or_default().push(row);
            }
        }
    }
    groups
}

fn duplicate<'a>(
    key: Key<'a>,
    rows: &[SourceRecordRef<'a>],
    affected: &mut BTreeSet<&'a str>,
    exceptions: &mut Vec<ExceptionItem<'a>>,
) {
    let ids: BTreeSet<_> = rows.iter().map(|r| r.record.entity_id.as_str()).collect();
    let ids: Vec<_> = ids.into_iter().collect();
    let primary = ids[0];
    affected.extend(ids.iter().copied());
    let (kind, shown) = match key {
        Key::Entity(id) => ("entity_id", id),
        Key::Abn(id) => ("abn", id.output().unwrap_or(REDACTED_INVALID_ID)),
        Key::Acn(id) => ("acn", id.output().unwrap_or(REDACTED_INVALID_ID)),
    };
    let mut sources: Vec<_> = rows.iter().map(|r| r.source_id).collect();
    sources.dedup();
    let detail = match sources.as_slice() {
        [source] if ids.len() == 1 => {
            format!("Duplicate {kind} '{shown}' within source '{source}' for entity '{primary}'.")
        }
        [source] => format!(
            "Duplicate {kind} '{shown}' within source '{source}' shared by entities: {}.",
            ids.join(", ")
        ),
        _ => format!(
            "Ambiguous {kind} '{shown}' mapped to multiple entity_id values across sources: {}.",
            ids.join(", ")
        ),
    };
    exceptions.push(ExceptionItem {
        classification: Classification::DuplicateEntityKey,
        entity_id: primary,
        source_ids: sources,
        detail,
    });
}

fn check_identifiers<'a>(
    entity_id: &'a str,
    rows: &[SourceRecordRef<'a>],
    exceptions: &mut Vec<ExceptionItem<'a>>,
) {
    use Classification::{AbnAcnMismatch, InvalidAbnAcnChecksum};
    use Identifier::{Invalid, Missing, Valid};
    for &SourceRecordRef { source_id, record } in rows {
        let mut push = |classification, detail| {
            exceptions.push(ExceptionItem {
                classification,
                entity_id,
                source_ids: vec![source_id],
                detail,
            })
        };
        if matches!(record.abn, Invalid(_)) {
            push(
                InvalidAbnAcnChecksum,
                format!(
                    "ABN in source '{source_id}' fails ATO 11-digit modulus-89 check digits ({REDACTED_INVALID_ID})."
                ),
            );
        }
        if matches!(record.acn, Invalid(_)) {
            push(
                InvalidAbnAcnChecksum,
                format!(
                    "ACN in source '{source_id}' fails ASIC 9-digit modulus-10 check digit ({REDACTED_INVALID_ID})."
                ),
            );
        }
        let detail = match (record.entity_type, &record.abn, &record.acn) {
            (_, Missing, Missing) => format!(
                "Entity in source '{source_id}' lacks both ABN and ACN (missing required identifier)."
            ),
            (EntityType::PrivateCompany, _, Missing) => {
                format!("Private company in source '{source_id}' lacks required ASIC ACN.")
            }
            (EntityType::PrivateCompany, Valid(abn), Valid(acn)) if &abn[2..] != acn => format!(
                "Company ABN trailing 9 digits in source '{source_id}' do not match its 9-digit ACN."
            ),
            _ => continue,
        };
        push(AbnAcnMismatch, detail);
    }
}

fn check_fields<'a>(
    entity_id: &'a str,
    rows: &[SourceRecordRef<'a>],
    exceptions: &mut Vec<ExceptionItem<'a>>,
) {
    use Classification::{AbnAcnMismatch, EntityTypeOrGroupDrift};
    let mut check = |classification, label: &str, field: fn(&EntityRecord) -> (&str, &str)| {
        let first = field(rows[0].record).0;
        if rows.iter().skip(1).all(|r| field(r.record).0 == first) {
            return;
        }
        let pairs = rows
            .iter()
            .map(|r| format!("{}={}", r.source_id, field(r.record).1))
            .collect::<Vec<_>>()
            .join(", ");
        exceptions.push(ExceptionItem {
            classification,
            entity_id,
            source_ids: rows.iter().map(|r| r.source_id).collect(),
            detail: format!("{label} disagrees across registers: {pairs}."),
        });
    };
    check(AbnAcnMismatch, "ABN", |r| {
        (
            r.abn.raw().unwrap_or("none"),
            r.abn.output().unwrap_or("none"),
        )
    });
    check(AbnAcnMismatch, "ACN", |r| {
        (
            r.acn.raw().unwrap_or("none"),
            r.acn.output().unwrap_or("none"),
        )
    });
    check(EntityTypeOrGroupDrift, "Entity type", |r| {
        let value = r.entity_type.as_str();
        (value, value)
    });
    check(EntityTypeOrGroupDrift, "Group membership", |r| {
        let value = r.group_id.as_deref().unwrap_or("none");
        (value, value)
    });
}

fn check_tax<'a>(
    entity_id: &'a str,
    rows: &[SourceRecordRef<'a>],
    exceptions: &mut Vec<ExceptionItem<'a>>,
) -> GstBasStatus {
    let reported = rows
        .iter()
        .filter(|r| r.record.tax != TaxConfig::Unreported);
    let Some(first) = reported.clone().next() else {
        return GstBasStatus::NotAssessed;
    };
    if reported.clone().all(|r| r.source_id == first.source_id) {
        return GstBasStatus::NotAssessed;
    }
    if reported.clone().all(|r| r.record.tax == first.record.tax) {
        return GstBasStatus::Reconciled;
    }
    let desc = reported
        .clone()
        .map(|r| {
            let (basis, freq) = r.record.tax.labels();
            format!(
                "{}=({}, {})",
                r.source_id,
                basis.unwrap_or("none"),
                freq.unwrap_or("none")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    exceptions.push(ExceptionItem {
        classification: Classification::GstBasConfigDrift,
        entity_id,
        source_ids: reported.map(|r| r.source_id).collect(),
        detail: format!("GST/BAS configuration disagrees across registers: {desc}."),
    });
    GstBasStatus::Drift
}

fn reconcile_entity<'a>(
    entity_id: &'a str,
    records: Vec<SourceRecordRef<'a>>,
    all_sources: &[&'a str],
    duplicated: bool,
    exceptions: &mut Vec<ExceptionItem<'a>>,
) -> EntityResult<'a> {
    let start = exceptions.len();
    check_identifiers(entity_id, &records, exceptions);
    check_fields(entity_id, &records, exceptions);
    let gst_bas_status = check_tax(entity_id, &records, exceptions);
    let mut present_in_sources: Vec<_> = records.iter().map(|r| r.source_id).collect();
    present_in_sources.dedup();
    let missing_from_sources: Vec<_> = all_sources
        .iter()
        .copied()
        .filter(|id| present_in_sources.binary_search(id).is_err())
        .collect();
    if !missing_from_sources.is_empty() {
        exceptions.push(ExceptionItem {
            classification: Classification::MissingInSource,
            entity_id,
            source_ids: missing_from_sources.clone(),
            detail: format!(
                "Entity '{entity_id}' present in [{}] is missing from [{}].",
                present_in_sources.join(", "),
                missing_from_sources.join(", ")
            ),
        });
    }
    let mut classifications: BTreeSet<_> = exceptions[start..]
        .iter()
        .map(|e| e.classification)
        .collect();
    if duplicated {
        classifications.insert(Classification::DuplicateEntityKey);
    }
    if classifications.is_empty() {
        classifications.insert(Classification::Matched);
    }
    EntityResult {
        entity_id,
        classifications: classifications.into_iter().collect(),
        gst_bas_status,
        present_in_sources,
        missing_from_sources,
        records,
    }
}

pub(super) fn reconcile(
    sources: &[SourceRegister],
) -> (Vec<EntityResult<'_>>, Vec<ExceptionItem<'_>>) {
    let groups = index(sources);
    let mut affected = BTreeSet::new();
    let mut exceptions = Vec::new();
    // Parsing sorts unique sources, so all rows from a source stay together in each group.
    for (&key, rows) in &groups {
        if rows.len() < 2 {
            continue;
        }
        for local in rows.chunk_by(|a, b| a.source_id == b.source_id) {
            if local.len() > 1 {
                duplicate(key, local, &mut affected, &mut exceptions);
            }
        }
        if rows[0].source_id != rows[rows.len() - 1].source_id
            && rows
                .iter()
                .any(|r| r.record.entity_id != rows[0].record.entity_id)
        {
            duplicate(key, rows, &mut affected, &mut exceptions);
        }
    }
    let source_ids: Vec<_> = sources.iter().map(|s| s.source_id.as_str()).collect();
    let mut entities = Vec::new();
    for (key, rows) in groups {
        if let Key::Entity(id) = key {
            entities.push(reconcile_entity(
                id,
                rows,
                &source_ids,
                affected.contains(id),
                &mut exceptions,
            ));
        }
    }
    exceptions.sort();
    (entities, exceptions)
}
