// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::{decimal::Decimal, isodate::Date};

#[derive(Clone, Debug)]
pub struct TrialBalanceRow {
    pub report_date: Date,
    pub tenant: String,
    pub section: String,
    pub account_id: String,
    pub account_name: String,
    pub account_code: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub ytd_debit: Decimal,
    pub ytd_credit: Decimal,
}

#[derive(Clone, Debug)]
pub struct OpenItem {
    pub item_id: String,
    pub severity: String,
    pub owner: String,
    pub due_date: Date,
    pub status: String,
    pub description: String,
    pub resolution: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfReviewItem {
    pub name: String,
    pub answer: bool,
    pub covers: Vec<String>,
    pub requires_artefact: Option<String>,
}

/// BAS GST reporting method declared in a `bas` self-review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasReportingMethod {
    Simpler,
    Full,
}

/// BAS submission stage declared in a `bas` self-review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasSubmissionStage {
    Draft,
    Lodged,
}

#[derive(Clone, Debug)]
pub struct SelfReview {
    pub preparer_initials: String,
    pub prepared_on: Date,
    pub engagement_type: String,
    pub period_end: Date,
    /// The first day of the period, where a `bas` or `ias` self-review declares one.
    pub period_start: Option<Date>,
    pub assertions: Vec<(String, bool)>,
    pub items: Vec<SelfReviewItem>,
    pub schedules: Vec<String>,
    /// Trial-balance `AccountID`s that each need a verified period-end bank reconciliation.
    pub bank_accounts: Vec<String>,
    pub bank_evidence_searched: Vec<String>,
    /// BAS GST reporting method (`simpler` or `full`), when a `bas` self-review declares one.
    pub reporting_method: Option<BasReportingMethod>,
    /// BAS submission stage (`draft` or `lodged`), when a `bas` self-review declares one.
    pub submission_stage: Option<BasSubmissionStage>,
}

#[derive(Clone, Debug)]
pub struct ActivityLabel {
    pub label: String,
    pub amount: Decimal,
}

#[derive(Clone, Debug)]
pub struct GstControlRow {
    pub posted_on: Date,
    pub account_id: String,
    pub account_name: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct BankRecRow {
    pub account_id: String,
    pub statement_balance: Decimal,
    pub gl_balance: Decimal,
    pub as_at: Option<Date>,
    pub unverified: bool,
    /// The row's `Status` is `DIFFERENCE`: the preparer reports an unreconciled difference.
    pub difference: bool,
}

#[derive(Clone, Debug)]
pub struct TieOutRow {
    pub statement_line: String,
    pub statement_amount: Decimal,
    pub workpaper_ref: String,
    pub source_file: String,
    pub status: String,
}

/// One `fs_mapping.csv` row: a trial-balance account that makes up a statement line.
#[derive(Clone, Debug)]
pub struct FsMappingRow {
    pub statement_line: String,
    pub account_id: String,
    /// The line shows `YTDCredit - YTDDebit` when true, `YTDDebit - YTDCredit` when false.
    pub credit: bool,
}

#[derive(Clone, Debug)]
pub struct PriorFinding {
    pub finding_code: String,
    pub slot: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceLink {
    pub file: String,
    pub sha256: String,
    pub locator: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: String,
    pub status: String,
    pub slot: String,
    pub reason: String,
    pub reviewer_action: String,
    pub repeat: bool,
    pub evidence: Vec<EvidenceLink>,
}

impl Finding {
    pub fn new(
        code: &str,
        status: &str,
        slot: &str,
        reason: impl Into<String>,
        action: &str,
    ) -> Self {
        Self {
            code: code.into(),
            status: status.into(),
            slot: slot.into(),
            reason: reason.into(),
            reviewer_action: action.into(),
            repeat: false,
            evidence: Vec::new(),
        }
    }

    pub fn with_evidence(mut self, link: EvidenceLink) -> Self {
        self.evidence.push(link);
        self
    }
}

#[derive(Clone, Debug)]
pub struct ReviewerAcknowledgement {
    pub reviewer_initials: String,
    pub reviewed_on: Date,
    pub comment: String,
}

/// A control named by `--require-control`. `state` is `ran`, `skipped` or `failed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequiredControl {
    pub name: String,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ControlNotRun {
    pub slot: String,
    pub filename: String,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct SourceEvidence {
    pub slot: String,
    pub filename: String,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct ReadinessPack {
    pub status: String,
    pub engagement_type: String,
    pub period_end: String,
    pub preparer_initials: String,
    pub findings: Vec<Finding>,
    pub source_evidence: Vec<SourceEvidence>,
    pub tieout_tolerance: Decimal,
    pub acknowledgement: Option<ReviewerAcknowledgement>,
    /// None means a legacy pack states no control coverage.
    pub controls_not_run: Option<Vec<ControlNotRun>>,
    /// Sorted, without repeats. Empty on a pack that named none.
    pub required_controls: Vec<RequiredControl>,
    /// The build that wrote the pack. Only the command line sets it; the
    /// library leaves it unset so its output matches the frozen Python baseline.
    pub producer: Option<crate::pyjson::Json>,
    /// Number of credential-shaped input values replaced during loading.
    /// Omitted from JSON and Markdown output when zero.
    pub redacted_credentials: usize,
}
