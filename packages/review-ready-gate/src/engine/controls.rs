// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Additional readiness controls: self-review contradictions, declared bank
//! account reconciliation coverage, schedule-required evidence and pack file hygiene.
use super::{BANK_PRECISION, Loaded, exact_sub};
use crate::{
    Result, decimal::Decimal, loader::SourceSnapshot, models::*, profiles::Slot, pypath, pytext,
};
use std::{collections::BTreeSet, fs, path::Path};

#[cfg(test)]
mod tests;

const SCHEDULES: [(&str, &str); 5] = [
    ("fixed_assets", "fixed_asset_register.csv"),
    ("depreciation", "depreciation_schedule.csv"),
    ("loans", "loan_schedule.csv"),
    ("inventory", "stock_valuation.csv"),
    ("prepayments", "prepayments_schedule.csv"),
];

pub fn schedule_evidence_file(schedule: &str) -> Option<&'static str> {
    SCHEDULES
        .iter()
        .find_map(|&(name, file)| (name == schedule).then_some(file))
}

fn evidence_digest(evidence: &[SourceEvidence], filename: &str) -> Option<String> {
    evidence
        .iter()
        .find(|e| e.filename == filename)
        .map(|e| e.sha256.clone())
}

fn mapped_figures(loaded: &Loaded, covers: &[String]) -> Result<Vec<(String, Decimal)>> {
    let mut found = Vec::new();
    for code in covers {
        for row in loaded.activity_statement.iter().flatten() {
            if row.label == *code && !row.amount.is_zero() {
                found.push((code.clone(), row.amount.clone()));
            }
        }
        for row in loaded.trial_balance.iter().flatten() {
            if row.account_code == *code || row.account_id == *code {
                let ytd = exact_sub(&row.ytd_debit, &row.ytd_credit, BANK_PRECISION)?;
                let mov = exact_sub(&row.debit, &row.credit, BANK_PRECISION)?;
                if !ytd.is_zero() {
                    found.push((code.clone(), ytd));
                } else if !mov.is_zero() {
                    found.push((code.clone(), mov));
                }
            }
        }
    }
    Ok(found)
}

fn non_empty_pack_file(pack_dir: &Path, filename: &str) -> bool {
    fs::metadata(pack_dir.join(filename)).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn contradiction_finding(reason: String, link: Option<&EvidenceLink>) -> Finding {
    let mut finding = Finding::new(
        "SELF_REVIEW_CONTRADICTION",
        "NOT_READY",
        "self_review",
        reason,
        "Return the pack. Reconcile the self-review answer against the posted figures and supporting artefacts.",
    );
    finding.evidence.extend(link.cloned());
    finding
}

fn format_posted_figures(figures: &[(String, Decimal)]) -> String {
    figures
        .iter()
        .map(|(code, amt)| format!("{code}={}", amt.to_sci_string()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn check_self_review_item(
    item: &SelfReviewItem,
    loaded: &Loaded,
    pack_dir: &Path,
    digest: Option<&str>,
    findings: &mut Vec<Finding>,
) -> Result<()> {
    let figures = mapped_figures(loaded, &item.covers)?;
    let link = digest.map(|sha| EvidenceLink {
        file: "self_review.json".into(),
        sha256: sha.to_owned(),
        locator: format!("item:{}", item.name),
    });
    if !item.answer && !figures.is_empty() {
        let detail = format_posted_figures(&figures);
        findings.push(contradiction_finding(
            format!(
                "Self-review item '{}' is answered No, but posted figures exist on covered codes: {detail}.",
                item.name
            ),
            link.as_ref(),
        ));
    } else if item.answer && figures.is_empty() {
        findings.push(contradiction_finding(
            format!(
                "Self-review item '{}' is answered Yes, but no non-zero figure was posted on covered codes: {}.",
                item.name,
                item.covers.join(", ")
            ),
            link.as_ref(),
        ));
    }
    if item.answer
        && let Some(artefact) = &item.requires_artefact
        && !non_empty_pack_file(pack_dir, artefact)
    {
        findings.push(contradiction_finding(
            format!(
                "Self-review item '{}' is answered Yes, which requires supporting artefact '{artefact}', but it is missing or empty.",
                item.name
            ),
            link.as_ref(),
        ));
    }
    Ok(())
}

pub(super) fn apply_self_review_contradictions(
    loaded: &Loaded,
    pack_dir: &Path,
    evidence: &[SourceEvidence],
    findings: &mut Vec<Finding>,
) -> Result<()> {
    let Some(review) = &loaded.self_review else {
        return Ok(());
    };
    let digest = evidence_digest(evidence, "self_review.json");
    for item in &review.items {
        check_self_review_item(item, loaded, pack_dir, digest.as_deref(), findings)?;
    }
    Ok(())
}

/// Why a bank account lacks a verified period-end reconciliation, if it does. A
/// row for an account the trial balance lacks, and amount breaks, stay with
/// `apply_bank_rec`'s `BANK_REC_BREAK`.
fn unverified_reason(loaded: &Loaded, account_id: &str) -> Option<String> {
    let Some(row) = loaded
        .bank_rec
        .iter()
        .flatten()
        .find(|row| row.account_id == account_id)
    else {
        let in_tb = (loaded.trial_balance.iter().flatten()).any(|row| row.account_id == account_id);
        return Some(if in_tb {
            "no bank reconciliation row was supplied for it".into()
        } else {
            "the trial balance holds no such AccountID".into()
        });
    };
    if row.unverified {
        return Some("its bank reconciliation row is marked UNVERIFIED".into());
    }
    if row.difference {
        return Some("its bank reconciliation row is marked DIFFERENCE".into());
    }
    let period_end = loaded.self_review.as_ref().map(|s| s.period_end);
    match (row.as_at, period_end) {
        (Some(as_at), Some(end)) if as_at != end => Some(format!(
            "its bank reconciliation is dated {}, not period_end {}",
            as_at.iso(),
            end.iso()
        )),
        _ => None,
    }
}

/// The trial balance does not mark bank accounts, so a pack whose self-review
/// lists none cannot show that each is reconciled.
fn no_declared_bank_accounts(status: &str, evidence: &[SourceEvidence]) -> Finding {
    let mut finding = Finding::new(
        "BANK_REC_UNVERIFIED",
        status,
        "bank_rec",
        "The self-review declares no bank_accounts, so no bank account can be confirmed reconciled at period end.",
        "Return the pack. List every bank account's AccountID under bank_accounts; an entity without a bank account is outside the year_end, month_end and bas profiles.",
    );
    finding
        .evidence
        .extend(self_review_link(evidence, "key:bank_accounts"));
    finding
}

fn self_review_link(evidence: &[SourceEvidence], locator: &str) -> Option<EvidenceLink> {
    evidence_digest(evidence, "self_review.json").map(|sha| EvidenceLink {
        file: "self_review.json".into(),
        sha256: sha,
        locator: locator.into(),
    })
}

fn bas_method_conflict(
    reason: String,
    action: &str,
    evidence: &[SourceEvidence],
    statement_locator: String,
) -> Finding {
    let mut finding = Finding::new(
        "BAS_REPORTING_METHOD_CONFLICT",
        "NOT_READY",
        "activity_statement",
        reason,
        action,
    );
    finding
        .evidence
        .extend(self_review_link(evidence, "key:reporting_method"));
    finding.evidence.extend(
        evidence_digest(evidence, "activity_statement.csv").map(|sha| EvidenceLink {
            file: "activity_statement.csv".into(),
            sha256: sha,
            locator: statement_locator,
        }),
    );
    finding
}

fn check_bas_method_conflict(
    method: BasReportingMethod,
    activity: &[ActivityLabel],
    evidence: &[SourceEvidence],
    findings: &mut Vec<Finding>,
) {
    const FULL_ONLY: [&str; 4] = ["G2", "G3", "G10", "G11"];
    const FULL_REQUIRED: [&str; 3] = ["G1", "G10", "G11"];
    let present: BTreeSet<&str> = activity.iter().map(|row| row.label.as_str()).collect();
    match method {
        BasReportingMethod::Simpler => {
            let extra: Vec<&str> = FULL_ONLY
                .into_iter()
                .filter(|label| present.contains(label))
                .collect();
            if let Some(&first) = extra.first() {
                findings.push(bas_method_conflict(
                    format!(
                        "Self-review declares reporting_method 'simpler', but activity_statement.csv contains Full-BAS-only label(s): {}.",
                        extra.join(", ")
                    ),
                    "Return the pack. Reconcile reporting_method against the supplied activity statement labels before review.",
                    evidence,
                    format!("label:{first}"),
                ));
            }
        }
        BasReportingMethod::Full => {
            let missing: Vec<&str> = FULL_REQUIRED
                .into_iter()
                .filter(|label| !present.contains(label))
                .collect();
            if !missing.is_empty() {
                findings.push(bas_method_conflict(
                    format!(
                        "Self-review declares reporting_method 'full', but activity_statement.csv is missing Full BAS label(s): {}.",
                        missing.join(", ")
                    ),
                    "Return the pack. Supply the Full BAS labels or confirm reporting_method before review.",
                    evidence,
                    "file".into(),
                ));
            }
        }
    }
}

fn bas_metadata_finding(
    code: &str,
    reason: &str,
    action: &str,
    locator: &str,
    evidence: &[SourceEvidence],
) -> Finding {
    let mut finding = Finding::new(code, "NOT_READY", "self_review", reason, action);
    finding.evidence.extend(self_review_link(evidence, locator));
    finding
}

/// BAS packs cannot infer reporting method (Simpler vs Full) or submission stage
/// (draft vs lodged) from the supplied statement alone, so missing declarations
/// and conflicting values are reported separately.
pub(super) fn apply_bas_metadata(
    profile: &str,
    loaded: &Loaded,
    evidence: &[SourceEvidence],
    findings: &mut Vec<Finding>,
) {
    let Some(review) = &loaded.self_review else {
        return;
    };
    if profile != "bas" {
        return;
    }
    if review.reporting_method.is_none() {
        findings.push(bas_metadata_finding(
            "BAS_METADATA_MISSING",
            "The self-review declares no reporting_method, so the gate cannot infer whether the supplied statement uses Simpler BAS or Full BAS.",
            "Return the pack. Declare reporting_method ('simpler' or 'full') in self_review.json before review.",
            "key:reporting_method",
            evidence,
        ));
    }
    if review.submission_stage.is_none() {
        findings.push(bas_metadata_finding(
            "BAS_METADATA_MISSING",
            "The self-review declares no submission_stage, so the gate cannot infer whether the supplied statement is a pre-lodgement draft or a lodged copy.",
            "Return the pack. Declare submission_stage ('draft' or 'lodged') in self_review.json before review.",
            "key:submission_stage",
            evidence,
        ));
    }
    if let (Some(method), Some(activity)) = (
        review.reporting_method,
        loaded.activity_statement.as_deref(),
    ) {
        check_bas_method_conflict(method, activity, evidence, findings);
    }
    if review.submission_stage == Some(BasSubmissionStage::Lodged) {
        findings.push(bas_metadata_finding(
            "BAS_SUBMISSION_STAGE_CONFLICT",
            "Self-review declares submission_stage 'lodged', which conflicts with pre-lodgement review gating: a lodged BAS copy cannot pass as a pre-lodgement review pack.",
            "Return the pack. Supply the pre-lodgement draft BAS (submission_stage 'draft') for review-ready gating; post-lodgement amendments are outside pre-lodgement readiness.",
            "key:submission_stage",
            evidence,
        ));
    }
}

/// Each bank account the self-review declares, and each account `bank_rec.csv`
/// lists, needs a verified reconciliation at period end: `BLOCKED` in
/// `year_end`, `NOT_READY` otherwise. Every profile but `ias` needs the
/// declaration.
pub(super) fn apply_bank_coverage(
    profile: &str,
    loaded: &Loaded,
    evidence: &[SourceEvidence],
    findings: &mut Vec<Finding>,
) {
    let Some(review) = &loaded.self_review else {
        return;
    };
    let status = if profile == "year_end" {
        "BLOCKED"
    } else {
        "NOT_READY"
    };
    if profile != "ias" && review.bank_accounts.is_empty() {
        findings.push(no_declared_bank_accounts(status, evidence));
    }
    let tb_sha = evidence_digest(evidence, "trial_balance.csv");
    let accounts: BTreeSet<&String> = review
        .bank_accounts
        .iter()
        .chain(loaded.bank_rec.iter().flatten().map(|row| &row.account_id))
        .collect();
    for account_id in accounts {
        let Some(reason) = unverified_reason(loaded, account_id) else {
            continue;
        };
        let query = if review.bank_evidence_searched.is_empty() {
            " No evidence sources were declared searched, so no client statement request was raised."
                .into()
        } else {
            format!(
                " Client query: please supply the period-end bank statement for account {account_id}; searched {}.",
                review.bank_evidence_searched.join(", ")
            )
        };
        let mut finding = Finding::new(
            "BANK_REC_UNVERIFIED",
            status,
            "bank_rec",
            format!("Bank account {account_id} is unverified at period end: {reason}.{query}"),
            "Return the pack. Supply a verified period-end bank reconciliation for every declared bank account.",
        );
        if let Some(sha) = &tb_sha {
            finding = finding.with_evidence(EvidenceLink {
                file: "trial_balance.csv".into(),
                sha256: sha.clone(),
                locator: format!("account:{account_id}"),
            });
        }
        findings.push(finding);
    }
}

pub fn pdf_intact(bytes: &[u8]) -> bool {
    let tail_start = bytes.len().saturating_sub(1024);
    bytes.starts_with(b"%PDF-") && bytes[tail_start..].windows(5).any(|w| w == b"%%EOF")
}

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

pub fn xlsx_has_worksheets(bytes: &[u8]) -> bool {
    if bytes.len() < 22 || !bytes.starts_with(b"PK\x03\x04") {
        return false;
    }
    let min_eocd = bytes.len().saturating_sub(65_557);
    let Some(eocd) = (min_eocd..=bytes.len() - 22)
        .rev()
        .find(|&pos| &bytes[pos..pos + 4] == b"PK\x05\x06")
    else {
        return false;
    };
    let count = usize::from(read_u16_le(bytes, eocd + 10));
    let mut cursor = read_u32_le(bytes, eocd + 16) as usize;
    let (mut has_workbook, mut has_sheet) = (false, false);
    for _ in 0..count {
        if cursor + 46 > bytes.len() || &bytes[cursor..cursor + 4] != b"PK\x01\x02" {
            return false;
        }
        let name_len = usize::from(read_u16_le(bytes, cursor + 28));
        let extra_len = usize::from(read_u16_le(bytes, cursor + 30));
        let comment_len = usize::from(read_u16_le(bytes, cursor + 32));
        let name_end = cursor + 46 + name_len;
        let next = name_end + extra_len + comment_len;
        if next > bytes.len() {
            return false;
        }
        let name = String::from_utf8_lossy(&bytes[cursor + 46..name_end]).to_ascii_lowercase();
        has_workbook |= name == "xl/workbook.xml";
        has_sheet |= name.starts_with("xl/worksheets/") && name.ends_with(".xml");
        cursor = next;
    }
    has_workbook && has_sheet
}

fn apply_schedule_requirements(
    loaded: &Loaded,
    pack_dir: &Path,
    evidence: &[SourceEvidence],
    findings: &mut Vec<Finding>,
) -> BTreeSet<String> {
    let mut required_files = BTreeSet::new();
    let Some(review) = &loaded.self_review else {
        return required_files;
    };
    let self_sha = evidence_digest(evidence, "self_review.json");
    for schedule in &review.schedules {
        let file = schedule_evidence_file(schedule).expect("validated schedule name");
        if !required_files.insert(file.to_owned()) {
            continue;
        }
        let (code, reason) = match fs::metadata(pack_dir.join(file)) {
            Ok(meta) if meta.is_file() && meta.len() > 0 => continue,
            Ok(_) => (
                "EMPTY_ARTEFACT",
                format!("Schedule '{schedule}' requires evidence file '{file}', which is empty."),
            ),
            Err(_) => (
                "MISSING_ARTEFACT",
                format!(
                    "Schedule '{schedule}' requires evidence file '{file}', which is not in the pack directory."
                ),
            ),
        };
        let mut finding = Finding::new(
            code,
            "NOT_READY",
            schedule,
            reason,
            "Return the pack. Supply the supporting evidence required by the schedules present.",
        );
        let link = self_sha.as_ref().map(|sha| EvidenceLink {
            file: "self_review.json".into(),
            sha256: sha.clone(),
            locator: format!("schedule:{schedule}"),
        });
        finding.evidence.extend(link);
        findings.push(finding);
    }
    required_files
}

fn referenced_pack_files(
    slots: &[Slot],
    loaded: &Loaded,
    schedule_files: &BTreeSet<String>,
    acknowledgement_path: Option<&Path>,
    pack_dir: &Path,
) -> BTreeSet<String> {
    let mut referenced: BTreeSet<String> =
        slots.iter().map(|slot| slot.filename.to_owned()).collect();
    referenced.extend(schedule_files.iter().cloned());
    referenced.insert(super::manifest::FILENAME.to_owned());
    for row in loaded.tie_out_matrix.iter().flatten() {
        if !row.source_file.is_empty() {
            referenced.insert(row.source_file.clone());
        }
    }
    for item in loaded.self_review.iter().flat_map(|s| &s.items) {
        if let Some(file) = &item.requires_artefact {
            referenced.insert(file.clone());
        }
    }
    if let Some(ack) = acknowledgement_path
        && ack.parent().is_some_and(|p| pypath::same_path(p, pack_dir))
        && let Some(name) = ack.file_name()
    {
        referenced.insert(pypath::decode_os(name));
    }
    referenced
}

fn check_artefact_integrity(
    name: &str,
    is_pdf: bool,
    is_xlsx: bool,
    snapshot: &SourceSnapshot,
    findings: &mut Vec<Finding>,
) {
    let damaged = if is_pdf && !pdf_intact(&snapshot.content) {
        Some((
            format!("PDF artefact '{name}' is damaged: missing %PDF- header or %%EOF trailer."),
            "Return the pack. Replace the damaged PDF artefact with an intact copy.",
            "pdf:structure",
        ))
    } else if is_xlsx && !xlsx_has_worksheets(&snapshot.content) {
        Some((
            format!("XLSX artefact '{name}' is damaged or holds zero worksheets."),
            "Return the pack. Replace the damaged workbook with a readable copy containing at least one worksheet.",
            "xlsx:worksheets",
        ))
    } else {
        None
    };
    if let Some((reason, action, locator)) = damaged {
        findings.push(
            Finding::new(
                "DAMAGED_ARTEFACT",
                "NOT_READY",
                "pack_evidence",
                reason,
                action,
            )
            .with_evidence(EvidenceLink {
                file: name.to_owned(),
                sha256: snapshot.sha256.clone(),
                locator: locator.into(),
            }),
        );
    }
}

fn inspect_pack_file(
    pack_dir: &Path,
    name: &str,
    unreferenced: bool,
    findings: &mut Vec<Finding>,
) -> Result<()> {
    let lower = name.to_ascii_lowercase();
    let is_pdf = lower.ends_with(".pdf");
    let is_xlsx = lower.ends_with(".xlsx");
    if !is_pdf && !is_xlsx && !unreferenced {
        return Ok(());
    }
    // An evidence entry must pass the check `view`, `queue` and `compare` apply.
    crate::report::validate_evidence_file(name).map_err(|reason| {
        format!(
            "pack file {} cannot be cited as evidence: it {reason} Rename it.",
            pytext::repr(name)
        )
    })?;
    let snapshot = SourceSnapshot::capture(&pack_dir.join(name), "pack evidence file")?;
    check_artefact_integrity(name, is_pdf, is_xlsx, &snapshot, findings);
    if unreferenced {
        findings.push(
            Finding::new(
                "UNREFERENCED_EVIDENCE",
                "NOT_READY",
                "pack_evidence",
                format!("Pack file '{name}' is not cited by any profile slot, tie-out, self-review item or schedule."),
                "Return the pack. Reference the file from the workpaper or remove stray files before review.",
            )
            .with_evidence(EvidenceLink {
                file: name.to_owned(),
                sha256: snapshot.sha256,
                locator: "file".into(),
            }),
        );
    }
    Ok(())
}

pub(super) fn apply_pack_evidence_controls(
    slots: &[Slot],
    loaded: &Loaded,
    pack_dir: &Path,
    acknowledgement_path: Option<&Path>,
    evidence: &[SourceEvidence],
    findings: &mut Vec<Finding>,
) -> Result<()> {
    let schedule_files = apply_schedule_requirements(loaded, pack_dir, evidence, findings);
    let referenced = referenced_pack_files(
        slots,
        loaded,
        &schedule_files,
        acknowledgement_path,
        pack_dir,
    );
    let listing_error = |e: std::io::Error| {
        format!(
            "pack directory could not be listed: {} ({e}).",
            pypath::text(pack_dir)
        )
    };
    let mut names = Vec::new();
    for entry in fs::read_dir(pack_dir).map_err(listing_error)? {
        let entry = entry.map_err(listing_error)?;
        // `Path::is_file` follows symlinks, as the slot files are read.
        if entry.path().is_file() {
            names.push(pypath::decode_os(&entry.file_name()));
        }
    }
    names.sort();
    for name in names {
        inspect_pack_file(pack_dir, &name, !referenced.contains(&name), findings)?;
    }
    Ok(())
}
