// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic quarterly and year-end clearing-account tie-out for Australian
//! public practice (exact `i64` cents, structured identifiers and heuristic PII
//! screening; callers must sanitise all supplied identifiers and descriptions upstream).
//!
//! Initial-release contract: `clearing_tieout` was introduced after
//! `monthly-close-control-plane/v1.3.0` (`git tag --contains 9ca4f2cc` is empty)
//! and first ships in `v1.4.0`. `schema_version: 1` is therefore the initial
//! released schema with zero v1.3.x consumers, matching the
//! `au-clearing-account-tieout` skill contract.

use crate::{Result, audit_log, isodate, pyjson, pyjson::Json};
use num_traits::ToPrimitive;
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

pub const STP_NOTICE: &str =
    "STP YTD PAYGW is ATO reporting evidence only and is not proof of payment to the ATO.";
const REVIEW_NOTICE: &str = "This workpaper is a review aid only. It does not approve a close, lodge a return or confirm ATO payment.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AccountKind {
    GstControl,
    PaygwPayable,
    SuperPayable,
    WagesPayable,
    AtoIca,
}

impl AccountKind {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "gst_control" => Ok(Self::GstControl),
            "paygw_payable" => Ok(Self::PaygwPayable),
            "super_payable" => Ok(Self::SuperPayable),
            "wages_payable" => Ok(Self::WagesPayable),
            "ato_ica" => Ok(Self::AtoIca),
            _ => Err(format!("unsupported account_kind '{s}'")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::GstControl => "gst_control",
            Self::PaygwPayable => "paygw_payable",
            Self::SuperPayable => "super_payable",
            Self::WagesPayable => "wages_payable",
            Self::AtoIca => "ato_ica",
        }
    }

    fn rule_basis(self) -> &'static str {
        match self {
            Self::GstControl => {
                "GL GST control balance reconciled to lodged BAS net GST payable/refundable plus documented timing and cash-vs-accrual basis items."
            }
            Self::PaygwPayable => {
                "GL PAYG withholding payable reconciled to lodged BAS/IAS W2 liability plus documented timing items; STP YTD PAYGW is displayed with STP notice for reviewer cross-check."
            }
            Self::SuperPayable => {
                "GL superannuation payable reconciled to SG accrued/cleared obligations plus clearing-house fund-receipt timing items."
            }
            Self::WagesPayable => {
                "GL wages payable reconciled to net payroll clearing plus unpaid pay-run timing items."
            }
            Self::AtoIca => {
                "GL ATO Integrated Client Account reconciled to ATO ICA statement balance plus unallocated payments, GIC/SIC and lodgment timing items."
            }
        }
    }

    fn allowed_categories(self) -> &'static [&'static str] {
        match self {
            Self::GstControl => &[
                "timing",
                "cash_vs_accrual_basis",
                "prior_period_adjustment",
                "rounding",
            ],
            Self::PaygwPayable => &[
                "timing",
                "pay_run_cutoff",
                "prior_period_adjustment",
                "rounding",
            ],
            Self::SuperPayable => &[
                "clearing_house_timing",
                "timing",
                "salary_sacrifice_cutoff",
                "prior_period_adjustment",
                "rounding",
            ],
            Self::WagesPayable => &[
                "unpaid_pay_run",
                "timing",
                "payroll_cutoff",
                "prior_period_adjustment",
                "rounding",
            ],
            Self::AtoIca => &[
                "unallocated_payment",
                "gic_sic",
                "lodgment_timing",
                "timing",
                "prior_period_adjustment",
                "rounding",
            ],
        }
    }
}

const EVIDENCE_REF_PREFIXES: &[&str] = &["REF", "BAS", "JNL", "PAY", "SG", "ATO", "INV", "DOC"];

struct ReconcilingItem {
    item_id: String,
    category: String,
    description: String,
    evidence_ref: Option<String>,
    amount_cents: i64,
}

impl ReconcilingItem {
    fn review_reason(&self) -> Option<&'static str> {
        if self.category == "rounding" {
            return Some(
                "Caller-coded 'rounding' plug cannot auto-pass; requires manager review and sign-off.",
            );
        }
        if self.evidence_ref.is_none() {
            return Some(
                "Reconciling item lacks caller-supplied evidence_ref; requires manager review and sign-off.",
            );
        }
        None
    }
}

struct AccountResult {
    kind: AccountKind,
    account_code: String,
    gl_balance_cents: i64,
    source_balance_cents: i64,
    raw_variance_cents: i64,
    explained_variance_cents: i64,
    unexplained_variance_cents: i64,
    gst_basis: Option<String>,
    stp_ytd_paygw_cents: Option<i64>,
    items: Vec<ReconcilingItem>,
    notices: Vec<&'static str>,
}

impl AccountResult {
    fn arithmetic_status(&self) -> &'static str {
        if self.unexplained_variance_cents == 0 {
            "TIED"
        } else {
            "UNRECONCILED"
        }
    }

    fn has_review_items(&self) -> bool {
        self.items.iter().any(|it| it.review_reason().is_some())
    }

    fn requires_manager_signoff(&self) -> bool {
        self.unexplained_variance_cents != 0 || self.has_review_items()
    }

    fn status_str(&self) -> &'static str {
        if self.unexplained_variance_cents != 0 {
            "EXCEPTION"
        } else if self.has_review_items() {
            "REVIEW"
        } else {
            "TIED"
        }
    }
}

pub struct ClearingTieoutOutput {
    pub json: Json,
    pub markdown: String,
}

pub(crate) fn to_utf8_str(v: &Json) -> Option<String> {
    v.as_pystr().and_then(pyjson::PyStr::to_utf8)
}

pub(crate) fn req_str_for(obj: &Json, key: &str, scope: &str) -> Result<String> {
    obj.get(key)
        .and_then(to_utf8_str)
        .ok_or_else(|| format!("{scope} input missing string '{key}'"))
}

pub(crate) fn req_i64_for(obj: &Json, key: &str, scope: &str) -> Result<i64> {
    obj.get(key)
        .and_then(Json::as_plain_int)
        .and_then(ToPrimitive::to_i64)
        .ok_or_else(|| format!("{scope} input missing i64 integer '{key}'"))
}

fn req_str(obj: &Json, key: &str) -> Result<String> {
    req_str_for(obj, key, "clearing-tieout")
}

fn req_i64(obj: &Json, key: &str) -> Result<i64> {
    req_i64_for(obj, key, "clearing-tieout")
}

fn opt_i64(obj: &Json, key: &str) -> Result<Option<i64>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => v
            .as_plain_int()
            .and_then(ToPrimitive::to_i64)
            .map(Some)
            .ok_or_else(|| format!("clearing-tieout field '{key}' must be an i64 integer")),
    }
}

const PII_WORDS: &[&str] = &[
    "mobile", "phone", "tfn", "abn", "bsb", "dob", "alice", "bob", "john", "jane", "smith", "doe",
    "jones",
];

pub(crate) fn has_digit_run_pii(value: &str) -> bool {
    let mut digits = 0usize;
    for b in value.bytes() {
        if b.is_ascii_digit() {
            digits += 1;
            if digits >= 8 {
                return true;
            }
        } else if b.is_ascii_alphabetic() {
            digits = 0;
        }
    }
    false
}

fn has_name_or_pii_token(value: &str) -> bool {
    for raw in value.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))) {
        let lower = raw.to_ascii_lowercase();
        if PII_WORDS.contains(&lower.as_str()) {
            return true;
        }
        if raw.contains('_') {
            let parts: Vec<&str> = raw.split('_').collect();
            if parts.len() >= 2
                && parts
                    .iter()
                    .all(|p| p.len() >= 2 && p.bytes().all(|b| b.is_ascii_alphabetic()))
            {
                return true;
            }
        }
    }
    false
}

fn reject_description_pii(value: &str) -> Result<()> {
    audit_log::reject_text_pii(value, "description")?;
    if has_digit_run_pii(value) || has_name_or_pii_token(value) {
        return Err(
            "field 'description' failed heuristic PII screening (personal name or numeric identifier)"
                .into(),
        );
    }
    Ok(())
}

const ITEM_ID_PREFIXES: &[&str] = &["GST", "PAYGW", "SG", "ATO", "PAY", "ITEM"];

fn format_markdown_code_span(text: &str) -> String {
    let (mut max_run, mut cur_run) = (0usize, 0usize);
    for b in text.bytes() {
        if b == b'`' {
            cur_run += 1;
            max_run = max_run.max(cur_run);
        } else {
            cur_run = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    if text.starts_with('`') || text.ends_with('`') || text.starts_with(' ') || text.ends_with(' ')
    {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

pub(crate) fn is_item_id_segment(seg: &str) -> bool {
    if (1..=6).contains(&seg.len()) && seg.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if matches!(seg, "Q1" | "Q2" | "Q3" | "Q4" | "H1" | "H2") {
        return true;
    }
    if let Some(m) = seg.strip_prefix('M') {
        return matches!(
            m,
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
        );
    }
    if let Some(fy) = seg.strip_prefix("FY") {
        return matches!(fy.len(), 2 | 4) && fy.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn validate_item_id(value: &str) -> Result<()> {
    let ok = value.split_once('-').is_some_and(|(prefix, rest)| {
        ITEM_ID_PREFIXES.contains(&prefix)
            && (1..=40).contains(&rest.len())
            && rest.split('-').all(is_item_id_segment)
            && rest.bytes().any(|b| b.is_ascii_digit())
    }) && !has_digit_run_pii(value);
    if !ok {
        return Err(
            "field 'item_id' must use a controlled prefix (GST/PAYGW/SG/ATO/PAY/ITEM) and coded numeric/period suffix"
                .into(),
        );
    }
    Ok(())
}

pub(crate) fn validate_account_code(value: &str) -> Result<()> {
    let (body, max_len) = match value.strip_prefix("GL-") {
        Some(rest) => (rest, 13),
        None => (value, 16),
    };
    let digit_count = body.bytes().filter(u8::is_ascii_digit).count();
    let ok = (1..=max_len).contains(&body.len())
        && body.bytes().next().is_some_and(|b| b.is_ascii_digit())
        && body.bytes().last().is_some_and(|b| b.is_ascii_digit())
        && !body.contains("--")
        && body.bytes().all(|b| b.is_ascii_digit() || b == b'-')
        && digit_count < 8;
    if !ok {
        return Err(
            "field 'account_code' must be a numeric GL code (e.g. '820', '2-1100' or 'GL-826') with fewer than 8 digits"
                .into(),
        );
    }
    Ok(())
}

fn parse_evidence_ref(raw: &Json) -> Result<Option<String>> {
    match raw.get("evidence_ref") {
        None | Some(Json::Null) => Ok(None),
        Some(v) => {
            let s = to_utf8_str(v).ok_or("field 'evidence_ref' must be a string or null")?;
            let ok = s.split_once('-').is_some_and(|(prefix, rest)| {
                EVIDENCE_REF_PREFIXES.contains(&prefix)
                    && (1..=32).contains(&rest.len())
                    && rest.split('-').all(is_item_id_segment)
                    && rest.bytes().any(|b| b.is_ascii_digit())
            }) && !has_digit_run_pii(&s);
            if !ok {
                return Err(
                    "field 'evidence_ref' must use a controlled prefix (REF/BAS/JNL/PAY/SG/ATO/INV/DOC) and coded numeric/period suffix"
                        .into(),
                );
            }
            Ok(Some(s))
        }
    }
}

fn parse_items(account: &Json, kind: AccountKind) -> Result<(Vec<ReconcilingItem>, i64)> {
    let raw_items = match account.get("reconciling_items") {
        None => &[][..],
        Some(v) => v
            .as_array()
            .ok_or("field 'reconciling_items' must be an array")?,
    };
    let mut items = Vec::with_capacity(raw_items.len());
    let mut seen_ids = BTreeSet::new();
    let mut explained: i64 = 0;
    for raw in raw_items {
        let item_id = req_str(raw, "item_id")?;
        validate_item_id(&item_id)?;
        if !seen_ids.insert(item_id.clone()) {
            return Err(format!(
                "duplicate item_id '{item_id}' in '{}'",
                kind.as_str()
            ));
        }
        let category = req_str(raw, "category")?;
        if !kind.allowed_categories().contains(&category.as_str()) {
            return Err(format!(
                "category '{category}' is not permitted for '{}'",
                kind.as_str()
            ));
        }
        let description = req_str(raw, "description")?;
        if description.trim().is_empty() || description.len() > 240 {
            return Err("field 'description' must be 1..=240 non-blank characters".into());
        }
        reject_description_pii(&description)?;
        let evidence_ref = parse_evidence_ref(raw)?;
        let amount_cents = req_i64(raw, "amount_cents")?;
        explained = explained
            .checked_add(amount_cents)
            .ok_or("reconciling_items sum overflowed i64 cents")?;
        items.push(ReconcilingItem {
            item_id,
            category,
            description,
            evidence_ref,
            amount_cents,
        });
    }
    Ok((items, explained))
}

fn parse_gst_basis(account: &Json, kind: AccountKind) -> Result<Option<String>> {
    if kind != AccountKind::GstControl {
        if account.get("gst_basis").is_some() {
            return Err("gst_basis is only permitted on 'gst_control'".into());
        }
        return Ok(None);
    }
    let basis = match account.get("gst_basis") {
        None => {
            return Err("gst_control requires explicit 'gst_basis' ('accrual' or 'cash')".into());
        }
        Some(v) => to_utf8_str(v).ok_or("gst_basis must be a string ('accrual' or 'cash')")?,
    };
    if !matches!(basis.as_str(), "accrual" | "cash") {
        return Err(format!(
            "gst_basis must be 'accrual' or 'cash', got '{basis}'"
        ));
    }
    Ok(Some(basis))
}

fn parse_stp_ytd(account: &Json, kind: AccountKind) -> Result<Option<i64>> {
    if kind != AccountKind::PaygwPayable {
        if account.get("stp_ytd_paygw_cents").is_some() {
            return Err("stp_ytd_paygw_cents is only permitted on 'paygw_payable'".into());
        }
        return Ok(None);
    }
    opt_i64(account, "stp_ytd_paygw_cents")
}

fn eval_account(
    account: &Json,
    seen_kinds: &mut BTreeSet<AccountKind>,
    seen_codes: &mut BTreeSet<String>,
) -> Result<AccountResult> {
    let kind = AccountKind::parse(&req_str(account, "account_kind")?)?;
    if !seen_kinds.insert(kind) {
        return Err(format!("duplicate account_kind '{}'", kind.as_str()));
    }
    let account_code = req_str(account, "account_code")?;
    validate_account_code(&account_code)?;
    if !seen_codes.insert(account_code.clone()) {
        return Err(format!("duplicate account_code '{account_code}'"));
    }
    let gl_balance_cents = req_i64(account, "gl_balance_cents")?;
    let source_balance_cents = req_i64(account, "source_balance_cents")?;
    let (items, explained_variance_cents) = parse_items(account, kind)?;
    let expected_gl = source_balance_cents
        .checked_add(explained_variance_cents)
        .ok_or("expected GL balance overflowed i64 cents")?;
    let raw_variance_cents = gl_balance_cents
        .checked_sub(source_balance_cents)
        .ok_or("raw variance overflowed i64 cents")?;
    let unexplained_variance_cents = gl_balance_cents
        .checked_sub(expected_gl)
        .ok_or("unexplained variance overflowed i64 cents")?;
    let gst_basis = parse_gst_basis(account, kind)?;
    let stp_ytd_paygw_cents = parse_stp_ytd(account, kind)?;
    let notices = if kind == AccountKind::PaygwPayable {
        vec![STP_NOTICE]
    } else {
        Vec::new()
    };
    Ok(AccountResult {
        kind,
        account_code,
        gl_balance_cents,
        source_balance_cents,
        raw_variance_cents,
        explained_variance_cents,
        unexplained_variance_cents,
        gst_basis,
        stp_ytd_paygw_cents,
        items,
        notices,
    })
}

pub fn format_cents(cents: i64) -> String {
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let dollars = abs / 100;
    let rem = abs % 100;
    if neg {
        format!("-${dollars}.{rem:02}")
    } else {
        format!("${dollars}.{rem:02}")
    }
}

fn item_to_json(it: &ReconcilingItem) -> Json {
    Json::object([
        ("item_id", Json::str(&it.item_id)),
        ("category", Json::str(&it.category)),
        ("description", Json::str(&it.description)),
        (
            "evidence_ref",
            it.evidence_ref.as_deref().map_or(Json::Null, Json::str),
        ),
        ("amount_cents", Json::int(it.amount_cents)),
        (
            "requires_manager_signoff",
            Json::Bool(it.review_reason().is_some()),
        ),
    ])
}

fn account_to_json(a: &AccountResult) -> Json {
    let items_json: Vec<Json> = a.items.iter().map(item_to_json).collect();
    let signoff = a.requires_manager_signoff();
    let mut obj = Json::object([
        ("account_kind", Json::str(a.kind.as_str())),
        ("account_code", Json::str(&a.account_code)),
        ("rule_basis", Json::str(a.kind.rule_basis())),
        ("arithmetic_status", Json::str(a.arithmetic_status())),
        ("status", Json::str(a.status_str())),
        ("gl_balance_cents", Json::int(a.gl_balance_cents)),
        ("source_balance_cents", Json::int(a.source_balance_cents)),
        ("raw_variance_cents", Json::int(a.raw_variance_cents)),
        (
            "explained_variance_cents",
            Json::int(a.explained_variance_cents),
        ),
        (
            "unexplained_variance_cents",
            Json::int(a.unexplained_variance_cents),
        ),
        ("reviewer_signoff_required", Json::Bool(signoff)),
        ("requires_manager_signoff", Json::Bool(signoff)),
        ("reconciling_items", Json::Array(items_json)),
        (
            "notices",
            Json::Array(a.notices.iter().map(|n| Json::str(n)).collect()),
        ),
    ]);
    if let Some(basis) = &a.gst_basis {
        obj.set("gst_basis", Json::str(basis));
    }
    if let Some(stp) = a.stp_ytd_paygw_cents {
        obj.set("stp_ytd_paygw_cents", Json::int(stp));
        obj.set(
            "stp_ytd_paygw_role",
            Json::str("evidence_only: not_numerically_cross_checked_and_not_payment_proof"),
        );
    }
    obj
}

struct WorkpaperMeta<'a> {
    entity_id: &'a str,
    period_end: &'a str,
    basis: &'a str,
    status: &'a str,
    arithmetic_status: &'a str,
    requires_manager_signoff: bool,
    input_sha256: &'a str,
    result_sha256: &'a str,
}

fn render_account_details(md: &mut String, results: &[AccountResult]) {
    let _ = writeln!(md, "\n## Per-Account Rule Basis and Explained Items\n");
    for r in results {
        let _ = writeln!(md, "### `{}` (`{}`)\n", r.kind.as_str(), r.account_code);
        let _ = writeln!(md, "- Rule basis: {}", r.kind.rule_basis());
        if let Some(gb) = &r.gst_basis {
            let _ = writeln!(md, "- GST accounting basis: `{gb}`");
        }
        if let Some(stp) = r.stp_ytd_paygw_cents {
            let _ = writeln!(
                md,
                "- STP YTD PAYGW reported (`evidence_only` / `not_numerically_cross_checked_and_not_payment_proof`): {}",
                format_cents(stp)
            );
        }
        for notice in &r.notices {
            let _ = writeln!(md, "- **Notice:** {notice}");
        }
        for it in &r.items {
            let ref_note = match it.evidence_ref.as_deref() {
                Some(r) => format!(
                    "ref `{r}` (caller-supplied reference syntax validated; underlying evidence authenticity and relevance must be verified by the practitioner)"
                ),
                None => "ref `none` (missing caller-supplied reference)".to_string(),
            };
            let _ = writeln!(
                md,
                "- Explained item `{}` (`{}`, {ref_note}): {} ({})",
                it.item_id,
                it.category,
                format_cents(it.amount_cents),
                format_markdown_code_span(&it.description)
            );
        }
        let _ = writeln!(md);
    }
}

fn render_exceptions(md: &mut String, results: &[AccountResult]) {
    let _ = writeln!(md, "## Exceptions and Manager Sign-Off Items\n");
    let mut any = false;
    for r in results {
        if r.unexplained_variance_cents != 0 {
            any = true;
            let _ = writeln!(
                md,
                "- `{}` (`{}`): unexplained variance of {} requires reviewer investigation and sign-off.",
                r.kind.as_str(),
                r.account_code,
                format_cents(r.unexplained_variance_cents)
            );
        }
        for it in &r.items {
            if let Some(reason) = it.review_reason() {
                any = true;
                let _ = writeln!(
                    md,
                    "- `{}` (`{}`) item `{}` ({}, {}): {reason}",
                    r.kind.as_str(),
                    r.account_code,
                    it.item_id,
                    it.category,
                    format_cents(it.amount_cents)
                );
            }
        }
    }
    if !any {
        let _ = writeln!(
            md,
            "None. All clearing accounts tied to zero unexplained variance; every reconciling item carries a caller-supplied reference whose syntax was validated (underlying evidence authenticity and relevance must be verified by the practitioner)."
        );
    }
}

fn render_markdown(
    meta: &WorkpaperMeta<'_>,
    assumptions: &[String],
    results: &[AccountResult],
) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# Clearing-Account Tie-Out Workpaper\n");
    let _ = writeln!(
        md,
        "**Overall status: {} | Arithmetic status: {} | Manager sign-off required: {}**\n",
        meta.status, meta.arithmetic_status, meta.requires_manager_signoff
    );
    let _ = writeln!(md, "{REVIEW_NOTICE}\n");
    let _ = writeln!(md, "## Scope and Evidence Digests\n");
    let _ = writeln!(md, "- Entity ID: `{}`", meta.entity_id);
    let _ = writeln!(md, "- Period end: `{}` ({})", meta.period_end, meta.basis);
    let _ = writeln!(md, "- Input SHA-256: `{}`", meta.input_sha256);
    let _ = writeln!(
        md,
        "- Result SHA-256 (deterministic output integrity only, not underlying evidence authenticity): `{}`\n",
        meta.result_sha256
    );
    let _ = writeln!(md, "## Assumptions\n");
    for a in assumptions {
        let _ = writeln!(md, "- {a}");
    }
    let _ = writeln!(md, "\n## Account Reconciliation Summary\n");
    let _ = writeln!(
        md,
        "| Account | Code | GL Balance | Source Balance | Explained Variance | Unexplained Variance | Arithmetic | Status |"
    );
    let _ = writeln!(md, "| --- | --- | ---: | ---: | ---: | ---: | --- | --- |");
    for r in results {
        let _ = writeln!(
            md,
            "| `{}` | `{}` | {} | {} | {} | {} | {} | {} |",
            r.kind.as_str(),
            r.account_code,
            format_cents(r.gl_balance_cents),
            format_cents(r.source_balance_cents),
            format_cents(r.explained_variance_cents),
            format_cents(r.unexplained_variance_cents),
            r.arithmetic_status(),
            r.status_str(),
        );
    }
    render_account_details(&mut md, results);
    render_exceptions(&mut md, results);
    md
}

struct Totals {
    explained: i64,
    unexplained: i64,
    arithmetically_tied: i64,
    review_clean: i64,
    exceptions: Vec<Json>,
}

fn push_account_exceptions(r: &AccountResult, exceptions: &mut Vec<Json>) {
    if r.unexplained_variance_cents != 0 {
        exceptions.push(Json::object([
            ("kind", Json::str("unexplained_variance")),
            ("account_kind", Json::str(r.kind.as_str())),
            ("account_code", Json::str(&r.account_code)),
            (
                "unexplained_variance_cents",
                Json::int(r.unexplained_variance_cents),
            ),
            (
                "action_required",
                Json::str(
                    "Investigate unexplained clearing variance and obtain reviewer sign-off.",
                ),
            ),
        ]));
    }
    for it in &r.items {
        if let Some(reason) = it.review_reason() {
            exceptions.push(Json::object([
                ("kind", Json::str("reconciling_item_review_required")),
                ("account_kind", Json::str(r.kind.as_str())),
                ("account_code", Json::str(&r.account_code)),
                ("item_id", Json::str(&it.item_id)),
                ("category", Json::str(&it.category)),
                ("amount_cents", Json::int(it.amount_cents)),
                ("action_required", Json::str(reason)),
            ]));
        }
    }
}

fn aggregate_totals(results: &[AccountResult]) -> Result<Totals> {
    let mut explained: i64 = 0;
    let mut unexplained: i64 = 0;
    let mut arithmetically_tied: i64 = 0;
    let mut review_clean: i64 = 0;
    let mut exceptions = Vec::new();
    for r in results {
        explained = explained
            .checked_add(r.explained_variance_cents)
            .ok_or("total explained variance overflowed i64 cents")?;
        unexplained = unexplained
            .checked_add(r.unexplained_variance_cents)
            .ok_or("total unexplained variance overflowed i64 cents")?;
        if r.unexplained_variance_cents == 0 {
            arithmetically_tied += 1;
        }
        if !r.requires_manager_signoff() {
            review_clean += 1;
        }
        push_account_exceptions(r, &mut exceptions);
    }
    Ok(Totals {
        explained,
        unexplained,
        arithmetically_tied,
        review_clean,
        exceptions,
    })
}

fn build_assumptions(results: &[AccountResult]) -> Vec<String> {
    let mut assumptions = vec![
        "All amounts are computed in exact integer cents (i64) with checked arithmetic and zero floating-point drift.".to_string(),
        "Sign convention: liability-positive (credit clearing balances and liabilities are positive integer cents; debit/refundable balances are negative).".to_string(),
        "Equation: unexplained_variance_cents = gl_balance_cents - (source_balance_cents + sum(reconciling_items)).".to_string(),
        "Arithmetic tie-out (arithmetic_status='TIED') is distinct from sign-off status: caller-coded 'rounding' plugs or reconciling items without an evidence_ref require manager sign-off (status='REVIEW').".to_string(),
        "Reconciling-item evidence_ref values are caller-supplied reference syntax validated (underlying evidence authenticity and relevance must be verified by the practitioner). result_sha256 establishes deterministic output integrity, not underlying evidence authenticity.".to_string(),
        "All caller-supplied identifiers and free-text descriptions undergo format and heuristic PII screening only; callers must sanitise source inputs upstream.".to_string(),
    ];
    if results.iter().any(|r| r.kind == AccountKind::PaygwPayable) {
        assumptions.push(STP_NOTICE.to_string());
    }
    assumptions
}

fn build_summary(count: usize, totals: &Totals) -> Json {
    Json::object([
        ("accounts_reconciled", Json::int(count as i64)),
        ("accounts_tied", Json::int(totals.arithmetically_tied)),
        ("accounts_review_clean", Json::int(totals.review_clean)),
        ("exception_count", Json::int(totals.exceptions.len() as i64)),
        (
            "total_explained_variance_cents",
            Json::int(totals.explained),
        ),
        (
            "total_unexplained_variance_cents",
            Json::int(totals.unexplained),
        ),
    ])
}

fn build_output_json(
    meta: &WorkpaperMeta<'_>,
    assumptions: &[String],
    summary_json: Json,
    accounts_json: Json,
    exceptions: Vec<Json>,
) -> Json {
    Json::object([
        ("schema_version", Json::int(1)),
        ("arithmetic_status", Json::str(meta.arithmetic_status)),
        ("status", Json::str(meta.status)),
        (
            "requires_manager_signoff",
            Json::Bool(meta.requires_manager_signoff),
        ),
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("entity_id", Json::str(meta.entity_id)),
        ("period_end", Json::str(meta.period_end)),
        ("basis", Json::str(meta.basis)),
        ("input_sha256", Json::str(meta.input_sha256)),
        ("result_sha256", Json::str(meta.result_sha256)),
        (
            "assumptions",
            Json::Array(assumptions.iter().map(|s| Json::str(s)).collect()),
        ),
        ("summary", summary_json),
        ("accounts", accounts_json),
        ("exceptions", Json::Array(exceptions)),
    ])
}

fn build_output(
    entity_id: &str,
    period_end: &str,
    basis: &str,
    input_sha256: &str,
    results: &[AccountResult],
    totals: Totals,
) -> ClearingTieoutOutput {
    let arithmetic_status = if totals.arithmetically_tied as usize == results.len() {
        "TIED"
    } else {
        "UNRECONCILED"
    };
    let requires_manager_signoff = !totals.exceptions.is_empty();
    let status = if requires_manager_signoff {
        "REVIEW"
    } else {
        "PASS"
    };
    let assumptions = build_assumptions(results);
    let accounts_json = Json::Array(results.iter().map(account_to_json).collect());
    let summary_json = build_summary(results.len(), &totals);
    let core_payload = Json::object([
        ("entity_id", Json::str(entity_id)),
        ("period_end", Json::str(period_end)),
        ("basis", Json::str(basis)),
        ("arithmetic_status", Json::str(arithmetic_status)),
        ("status", Json::str(status)),
        (
            "requires_manager_signoff",
            Json::Bool(requires_manager_signoff),
        ),
        ("summary", summary_json.clone()),
        ("accounts", accounts_json.clone()),
        ("exceptions", Json::Array(totals.exceptions.clone())),
    ]);
    let result_sha256 = crate::sha256(pyjson::dumps(&core_payload, true).as_bytes());
    let meta = WorkpaperMeta {
        entity_id,
        period_end,
        basis,
        status,
        arithmetic_status,
        requires_manager_signoff,
        input_sha256,
        result_sha256: &result_sha256,
    };
    let markdown = render_markdown(&meta, &assumptions, results);
    let json = build_output_json(
        &meta,
        &assumptions,
        summary_json,
        accounts_json,
        totals.exceptions,
    );
    ClearingTieoutOutput { json, markdown }
}

pub fn run_from_str(raw: &str) -> Result<ClearingTieoutOutput> {
    let doc = pyjson::loads(raw).map_err(|e| format!("invalid clearing-tieout JSON: {e:?}"))?;
    let entity_id = req_str(&doc, "entity_id")?;
    audit_log::validate_prefixed_opaque(&entity_id, "ent_", "entity_id")?;
    let period_end = req_str(&doc, "period_end")?;
    isodate::date_fromisoformat(&period_end)
        .ok_or_else(|| format!("invalid ISO date '{period_end}' for period_end"))?;
    let basis = req_str(&doc, "basis")?;
    if !matches!(basis.as_str(), "quarterly" | "year_end") {
        return Err(format!(
            "basis must be 'quarterly' or 'year_end', got '{basis}'"
        ));
    }
    let accounts_arr = doc
        .get("accounts")
        .and_then(Json::as_array)
        .ok_or("clearing-tieout input missing 'accounts' array")?;
    if accounts_arr.is_empty() {
        return Err("clearing-tieout input requires at least 1 account".into());
    }
    let mut seen_kinds = BTreeSet::new();
    let mut seen_codes = BTreeSet::new();
    let mut results = Vec::with_capacity(accounts_arr.len());
    for acc in accounts_arr {
        results.push(eval_account(acc, &mut seen_kinds, &mut seen_codes)?);
    }
    let totals = aggregate_totals(&results)?;
    let input_sha256 = crate::sha256(raw.as_bytes());
    Ok(build_output(
        &entity_id,
        &period_end,
        &basis,
        &input_sha256,
        &results,
        totals,
    ))
}

fn reject_symlink(path: &Path, label: &str) -> Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{label} must not be a symlink"));
    }
    Ok(())
}

pub(crate) fn read_input_no_follow(path: &Path) -> Result<String> {
    let io_err = |e: std::io::Error| format!("cannot read clearing-tieout input: {e}");
    if let Some(result) = crate::beneath::read_if_active(path) {
        let bytes = result.map_err(io_err)?;
        return String::from_utf8(bytes)
            .map_err(|e| format!("cannot read clearing-tieout input: {e}"));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(path).map_err(io_err)?;
    let meta = file.metadata().map_err(io_err)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("clearing-tieout input must be a regular non-symlink file".into());
    }
    let mut raw = String::new();
    file.read_to_string(&mut raw).map_err(io_err)?;
    Ok(raw)
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

pub(crate) struct ResolvedPath {
    canon_parent: PathBuf,
    file_name: std::ffi::OsString,
    key: (PathBuf, String),
}

impl ResolvedPath {
    fn target(&self) -> PathBuf {
        self.canon_parent.join(&self.file_name)
    }
}

fn validate_output_filename(file_name: &std::ffi::OsStr) -> Result<()> {
    let ok = file_name.to_str().is_some_and(|s| {
        !s.is_empty()
            && !matches!(s, "." | "..")
            && !s.ends_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    });
    if !ok {
        return Err(
            "output filename must be ASCII alphanumeric/'.'/'_'/'-' and not end with '.'".into(),
        );
    }
    Ok(())
}

fn resolve_path_identity(path: &Path) -> Result<ResolvedPath> {
    let raw = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let file_name = raw
        .file_name()
        .ok_or_else(|| format!("invalid path '{}'", path.display()))?
        .to_os_string();
    let parent = raw
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let canon_parent = fs::canonicalize(parent)
        .map_err(|e| format!("cannot resolve parent of '{}': {e}", path.display()))?;
    let folded = file_name
        .to_string_lossy()
        .to_lowercase()
        .replace('\u{017F}', "s");
    let key = (canon_parent.clone(), folded);
    Ok(ResolvedPath {
        canon_parent,
        file_name,
        key,
    })
}

fn same_existing_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!(
            (fs::metadata(a), fs::metadata(b)),
            (Ok(m1), Ok(m2)) if (m1.dev(), m1.ino()) == (m2.dev(), m2.ino())
        )
    }
    #[cfg(not(unix))]
    {
        matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(c1), Ok(c2)) if c1 == c2
        )
    }
}

fn same_resolved_target(a: &ResolvedPath, b: &ResolvedPath) -> bool {
    a.key == b.key
        || same_existing_file(&a.target(), &b.target())
        || (a.key.1 == b.key.1 && same_existing_file(&a.canon_parent, &b.canon_parent))
}

pub(crate) fn resolve_output_paths(
    input_path: &Path,
    out_json: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<(Option<ResolvedPath>, Option<ResolvedPath>)> {
    if let Some(p) = out_json {
        reject_symlink(p, "clearing-tieout JSON workpaper")?;
    }
    if let Some(p) = out_md {
        reject_symlink(p, "clearing-tieout Markdown workpaper")?;
    }
    let in_id = resolve_path_identity(input_path)?;
    let json_id = out_json.map(resolve_path_identity).transpose()?;
    let md_id = out_md.map(resolve_path_identity).transpose()?;
    if let Some(r) = &json_id {
        validate_output_filename(&r.file_name)?;
    }
    if let Some(r) = &md_id {
        validate_output_filename(&r.file_name)?;
    }
    if json_id
        .as_ref()
        .is_some_and(|r| same_resolved_target(r, &in_id))
        || md_id
            .as_ref()
            .is_some_and(|r| same_resolved_target(r, &in_id))
    {
        return Err("output path must not equal input path".into());
    }
    if let (Some(j), Some(m)) = (&json_id, &md_id)
        && same_resolved_target(j, m)
    {
        return Err("out_json and out_md must be distinct paths".into());
    }
    Ok((json_id, md_id))
}

pub(crate) fn write_atomic(resolved: &ResolvedPath, content: &str, label: &str) -> Result<()> {
    let target = resolved.target();
    reject_symlink(&target, label)?;
    let io_err = |e: std::io::Error| format!("cannot write {label}: {e}");
    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes)
        .map_err(std::io::Error::other)
        .map_err(io_err)?;
    let suffix: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let tmp = resolved.canon_parent.join(format!(
        "{}.tmp.{suffix}",
        resolved.file_name.to_string_lossy()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(io_err)?;
    let mut guard = TempFileGuard(Some(tmp.clone()));
    file.write_all(content.as_bytes()).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    drop(file);
    fs::rename(&tmp, &target).map_err(io_err)?;
    guard.disarm();
    Ok(())
}

pub fn run_file(
    input_path: &Path,
    out_json: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<ClearingTieoutOutput> {
    let raw = read_input_no_follow(input_path)?;
    let (json_dest, md_dest) = resolve_output_paths(input_path, out_json, out_md)?;
    let output = run_from_str(&raw)?;
    if let Some(dest) = &json_dest {
        write_atomic(
            dest,
            &(pyjson::pretty(&output.json) + "\n"),
            "clearing-tieout JSON workpaper",
        )?;
    }
    if let Some(dest) = &md_dest {
        write_atomic(dest, &output.markdown, "clearing-tieout Markdown workpaper")?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn sample_five_accounts(ato_gl: i64) -> String {
        format!(
            concat!(
                r#"{{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"year_end","accounts":["#,
                r#"{{"account_kind":"gst_control","account_code":"820","gl_balance_cents":125000,"source_balance_cents":110000,"gst_basis":"cash","reconciling_items":[{{"item_id":"GST-001","category":"cash_vs_accrual_basis","description":"unpaid debtor GST on cash basis","amount_cents":15000,"evidence_ref":"BAS-2026-Q4"}}]}},"#,
                r#"{{"account_kind":"paygw_payable","account_code":"2-1100","gl_balance_cents":450000,"source_balance_cents":450000,"stp_ytd_paygw_cents":1800000,"reconciling_items":[{{"item_id":"PAYGW-2026-Q2","category":"pay_run_cutoff","description":"zero net pay run cutoff timing","amount_cents":0,"evidence_ref":"PAY-2026-06"}}]}},"#,
                r#"{{"account_kind":"super_payable","account_code":"GL-826","gl_balance_cents":320000,"source_balance_cents":270000,"reconciling_items":[{{"item_id":"SG-01","category":"clearing_house_timing","description":"june SG batch awaiting fund receipt","amount_cents":50000,"evidence_ref":"SG-2026-06"}}]}},"#,
                r#"{{"account_kind":"wages_payable","account_code":"804","gl_balance_cents":95000,"source_balance_cents":0,"reconciling_items":[{{"item_id":"PAY-01","category":"unpaid_pay_run","description":"fortnightly pay run settling 1 july","amount_cents":95000,"evidence_ref":"PAY-2026-07"}}]}},"#,
                r#"{{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":{},"source_balance_cents":500000,"reconciling_items":[{{"item_id":"ATO-01","category":"unallocated_payment","description":"bpay remittance in transit","amount_cents":-50000,"evidence_ref":"ATO-2026-06"}}]}}]}}"#
            ),
            ato_gl
        )
    }

    fn summary_i64(out: &ClearingTieoutOutput, key: &str) -> Option<i64> {
        out.json
            .at("summary")
            .at(key)
            .as_plain_int()
            .and_then(ToPrimitive::to_i64)
    }

    #[test]
    fn reconciles_all_five_accounts_tied_and_flags_unexplained_exception() {
        let pass = run_from_str(&sample_five_accounts(450000)).unwrap();
        assert!(pass.json.at("arithmetic_status").is_str("TIED"));
        assert!(pass.json.at("status").is_str("PASS"));
        assert_eq!(
            pass.json.at("requires_manager_signoff").as_bool(),
            Some(false)
        );
        assert!(
            pass.json.at("accounts").as_array().unwrap()[1]
                .at("stp_ytd_paygw_role")
                .is_str("evidence_only: not_numerically_cross_checked_and_not_payment_proof")
        );
        assert_eq!(summary_i64(&pass, "exception_count"), Some(0));
        assert_eq!(
            summary_i64(&pass, "total_explained_variance_cents"),
            Some(110000)
        );
        assert!(pass.markdown.contains(STP_NOTICE));
        assert!(
            pass.markdown.contains(
                "`evidence_only` / `not_numerically_cross_checked_and_not_payment_proof`"
            )
        );
        assert!(pass.markdown.contains("None. All clearing accounts tied"));
        assert!(pass.markdown.contains("-$500.00"));
        assert_eq!(to_utf8_str(pass.json.at("input_sha256")).unwrap().len(), 64);
        assert_eq!(
            to_utf8_str(pass.json.at("result_sha256")).unwrap().len(),
            64
        );

        let rev = run_from_str(&sample_five_accounts(462500)).unwrap();
        assert!(rev.json.at("arithmetic_status").is_str("UNRECONCILED"));
        assert!(rev.json.at("status").is_str("REVIEW"));
        assert_eq!(
            rev.json.at("requires_manager_signoff").as_bool(),
            Some(true)
        );
        assert_eq!(summary_i64(&rev, "exception_count"), Some(1));
        assert_eq!(
            summary_i64(&rev, "total_unexplained_variance_cents"),
            Some(12500)
        );
        assert!(
            rev.markdown
                .contains("$125.00 requires reviewer investigation")
        );
        assert!(rev.markdown.contains("| EXCEPTION |"));
    }

    #[test]
    fn requires_review_for_rounding_plug_and_unevidenced_reconciling_items() {
        let rounding_doc = concat!(
            r#"{"entity_id":"ent_000000000000000b","period_end":"2026-09-30","basis":"quarterly","accounts":["#,
            r#"{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","#,
            r#""gl_balance_cents":1450000,"source_balance_cents":1320000,"reconciling_items":["#,
            r#"{"item_id":"GST-001","category":"timing","description":"bas timing adjustment","amount_cents":80000,"evidence_ref":"BAS-2026-Q3"},"#,
            r#"{"item_id":"GST-002","category":"rounding","description":"unverified balance plug","amount_cents":50000}"#,
            r#"]}]}"#
        );
        let out = run_from_str(rounding_doc).unwrap();
        assert!(out.json.at("arithmetic_status").is_str("TIED"));
        assert!(out.json.at("status").is_str("REVIEW"));
        assert_eq!(
            out.json.at("requires_manager_signoff").as_bool(),
            Some(true)
        );
        let acc = &out.json.at("accounts").as_array().unwrap()[0];
        assert!(acc.at("arithmetic_status").is_str("TIED"));
        assert!(acc.at("status").is_str("REVIEW"));
        assert_eq!(acc.at("requires_manager_signoff").as_bool(), Some(true));
        let excs = out.json.at("exceptions").as_array().unwrap();
        assert_eq!(excs.len(), 1);
        assert!(
            to_utf8_str(excs[0].at("action_required"))
                .unwrap()
                .contains("rounding")
        );
        assert!(out.markdown.contains("Arithmetic status: TIED"));
        assert!(out.markdown.contains("Manager sign-off required: true"));
        assert!(out.markdown.contains("| REVIEW |"));

        let missing_ref = concat!(
            r#"{"entity_id":"ent_000000000000000b","period_end":"2026-09-30","basis":"quarterly","accounts":["#,
            r#"{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","#,
            r#""gl_balance_cents":1400000,"source_balance_cents":1320000,"reconciling_items":["#,
            r#"{"item_id":"GST-001","category":"timing","description":"timing without ref","amount_cents":80000}"#,
            r#"]}]}"#
        );
        let out_missing = run_from_str(missing_ref).unwrap();
        assert!(out_missing.json.at("arithmetic_status").is_str("TIED"));
        assert!(out_missing.json.at("status").is_str("REVIEW"));
        assert_eq!(
            out_missing.json.at("requires_manager_signoff").as_bool(),
            Some(true)
        );
        assert!(
            out_missing
                .markdown
                .contains("lacks caller-supplied evidence_ref")
        );
    }

    #[test]
    fn rounding_plug_with_valid_evidence_ref_still_requires_review() {
        let doc = concat!(
            r#"{"entity_id":"ent_000000000000000b","period_end":"2026-09-30","basis":"quarterly","accounts":["#,
            r#"{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","#,
            r#""gl_balance_cents":1450000,"source_balance_cents":1400000,"reconciling_items":["#,
            r#"{"item_id":"GST-002","category":"rounding","description":"caller coded rounding plug","amount_cents":50000,"evidence_ref":"REF-2026-01"}"#,
            r#"]}]}"#
        );
        let out = run_from_str(doc).unwrap();
        assert!(out.json.at("arithmetic_status").is_str("TIED"));
        assert!(out.json.at("status").is_str("REVIEW"));
        assert_eq!(
            out.json.at("requires_manager_signoff").as_bool(),
            Some(true)
        );
        assert!(
            out.markdown
                .contains("caller-supplied reference syntax validated")
        );
        assert!(out.markdown.contains("deterministic output integrity"));
    }

    #[test]
    fn validates_inputs_categories_pii_and_overflow() {
        let bad_cases = [
            "not json",
            r#"{"period_end":"2026-06-30","basis":"quarterly","accounts":[]}"#,
            r#"{"entity_id":"alice","period_end":"2026-06-30","basis":"quarterly","accounts":[]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-99-99","basis":"quarterly","accounts":[]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"monthly","accounts":[]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly"}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"unknown","account_code":"1","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0},{"account_kind":"gst_control","account_code":"821","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0},{"account_kind":"ato_ica","account_code":"820","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"bad code!","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"EMILY-BROWN-1","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"alice_smith","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"0412345678","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":"bad","source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gl_balance_cents":0,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gl_balance_cents":0,"source_balance_cents":0,"gst_basis":"hybrid"}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gl_balance_cents":0,"source_balance_cents":0,"gst_basis":null}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":0,"source_balance_cents":0,"gst_basis":"cash"}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"stp_ytd_paygw_cents":100}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":1},{"item_id":"ITEM-01","category":"timing","description":"b","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"   ","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"line1\nline2","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"paygw_payable","account_code":"825","gl_balance_cents":0,"source_balance_cents":0,"stp_ytd_paygw_cents":"bad"}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":"bad"}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"clearing_house_timing","description":"wrong cat","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"Contact Alice re BAS","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":9223372036854775807},{"item_id":"ITEM-02","category":"timing","description":"b","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":9223372036854775807,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":9223372036854775807,"source_balance_cents":-1}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":-9223372036854775807,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":2}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":9223372036854775807,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":9223372036854775807}]},{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":1,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-02","category":"timing","description":"b","amount_cents":1}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":9223372036854775807,"source_balance_cents":0},{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":1,"source_balance_cents":0}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":0,"evidence_ref":123}]}]}"#,
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"a","amount_cents":0,"evidence_ref":"bad-ref!"}]}]}"#,
        ];
        for (i, case) in bad_cases.iter().enumerate() {
            assert!(run_from_str(case).is_err(), "case {i} should fail: {case}");
        }
    }

    #[test]
    fn rejects_pii_identifiers_and_escapes_markdown() {
        let minimal = r#"{"entity_id":"ent_000000000000000a","period_end":"2026-03-31","basis":"quarterly","accounts":[{"account_kind":"paygw_payable","account_code":"825","gl_balance_cents":100,"source_balance_cents":100}]}"#;
        assert!(
            run_from_str(minimal)
                .unwrap()
                .json
                .at("status")
                .is_str("PASS")
        );
        let no_paygw = r#"{"entity_id":"ent_000000000000000a","period_end":"2026-03-31","basis":"quarterly","accounts":[{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":100,"source_balance_cents":100}]}"#;
        assert!(
            run_from_str(no_paygw)
                .unwrap()
                .json
                .at("status")
                .is_str("PASS")
        );
        let pii_cases = [
            ("ITEM-01", "mobile 0412 345 678"),
            ("ITEM-01", "0412.345.678"),
            ("ITEM-01", "0412_345_678"),
            ("ITEM-01", "123 456 789"),
            ("ITEM-01", "alice_smith timing"),
            ("ITEM-01", "john smith timing"),
            ("EMILY-BROWN", "timing difference"),
            ("ALICE-SMITH", "timing difference"),
            ("0412345678", "timing difference"),
            ("0412_345_678", "timing difference"),
            ("emily-brown", "timing difference"),
            ("alice_smith", "timing difference"),
        ];
        for (id, desc) in pii_cases {
            let doc = format!(
                r#"{{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{{"item_id":"{id}","category":"timing","description":"{desc}","amount_cents":0}}]}}]}}"#
            );
            assert!(run_from_str(&doc).is_err(), "should reject ({id}, {desc})");
        }
        let md_doc = r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{"item_id":"ITEM-01","category":"timing","description":"batch_1 ~~review required~~ &copy; https://example.invalid ![x](https://example.invalid/pixel)","amount_cents":0},{"item_id":"ITEM-02","category":"timing","description":"`a` https://example.invalid","amount_cents":0}]}]}"#;
        let out = run_from_str(md_doc).unwrap();
        assert!(out.markdown.contains("(`batch_1 ~~review required~~ &copy; https://example.invalid ![x](https://example.invalid/pixel)`)"));
        assert!(out.markdown.contains("(`` `a` https://example.invalid ``)"));
    }

    #[test]
    fn writes_json_and_markdown_workpapers_and_reports_io_errors() {
        let dir = TempDir::new();
        let inp = dir.join("in.json");
        let orig_in = sample_five_accounts(450000);
        fs::write(&inp, &orig_in).unwrap();
        let out_j = dir.join("workpaper.json");
        let out_m = dir.join("workpaper.md");
        run_file(&inp, Some(&out_j), Some(&out_m)).unwrap();
        run_file(&inp, None, None).unwrap();
        let orig_out_j = fs::read_to_string(&out_j).unwrap();
        assert!(orig_out_j.contains("\"status\": \"PASS\""));
        assert!(fs::read_to_string(&out_m).unwrap().contains(STP_NOTICE));
        assert!(run_file(&dir.join("missing.json"), None, None).is_err());
        assert!(run_file(&dir.0, None, None).is_err());
        assert!(
            run_file(
                &inp,
                Some(&dir.join("new.json")),
                Some(&dir.join("NEW.JSON"))
            )
            .is_err()
        );
        assert!(
            run_file(
                &inp,
                Some(&dir.join("\u{00C9}.json")),
                Some(&dir.join("\u{00E9}.json"))
            )
            .is_err()
        );
        assert!(run_file(&inp, Some(&out_j), Some(&out_j)).is_err());
        assert!(run_file(&inp, Some(&dir.0.join(".").join("in.json")), None).is_err());
        assert!(run_file(&inp, None, Some(&inp)).is_err());
        assert_eq!(fs::read_to_string(&inp).unwrap(), orig_in);
        assert_eq!(fs::read_to_string(&out_j).unwrap(), orig_out_j);
        assert!(run_file(&inp, Some(Path::new("")), None).is_err());
        assert!(run_file(&inp, Some(&dir.join("no_parent/out.json")), None).is_err());
        assert!(run_file(&inp, Some(&dir.0), None).is_err());
        assert!(run_file(&inp, None, Some(&dir.0)).is_err());
        let long_desc = format!(
            r#"{{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":[{{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[{{"item_id":"ITEM-01","category":"timing","description":"{}","amount_cents":1}}]}}]}}"#,
            "a".repeat(241)
        );
        assert!(run_from_str(&long_desc).is_err());
        #[cfg(unix)]
        {
            let link = dir.join("sym.json");
            std::os::unix::fs::symlink(&inp, &link).unwrap();
            assert!(run_file(&link, None, None).is_err());
            assert!(run_file(&inp, Some(&link), None).is_err());
        }
    }

    #[test]
    fn validates_structured_item_ids_and_output_filenames() {
        for id in [
            "GST-001",
            "PAYGW-2026-Q2",
            "SG-2026-M06",
            "ATO-H1-01",
            "PAY-FY26-01",
            "ITEM-FY2026-01",
        ] {
            assert!(validate_item_id(id).is_ok(), "should accept {id}");
        }
        for id in [
            "ITEM-EMILY-BROWN-1",
            "PAY-JOHN-SMITH-01",
            "GST-ACME-01",
            "GST-2026-Q5",
            "GST-2026-M00",
            "GST-2026-M13",
            "GST-FY2-01",
        ] {
            assert!(validate_item_id(id).is_err(), "should reject {id}");
        }
        let dir = TempDir::new();
        let inp = dir.join("in.json");
        let payload = sample_five_accounts(450000);
        fs::write(&inp, &payload).unwrap();
        for bad_out in [
            "\u{00C9}.json",
            "\u{03A3}.json",
            "\u{03C2}.json",
            "e\u{0301}.json",
            "report.",
        ] {
            assert!(run_file(&inp, Some(&dir.join(bad_out)), None).is_err());
            assert!(run_file(&inp, None, Some(&dir.join(bad_out))).is_err());
        }
        assert!(
            run_file(
                &inp,
                Some(&dir.join("Report.json")),
                Some(&dir.join("report.json"))
            )
            .is_err()
        );
        let kelvin = dir.join("\u{212A}.json");
        let long_s = dir.join("\u{017F}.json");
        fs::write(&kelvin, &payload).unwrap();
        fs::write(&long_s, &payload).unwrap();
        assert!(run_file(&kelvin, Some(&dir.join("k.json")), None).is_err());
        assert!(run_file(&long_s, Some(&dir.join("s.json")), None).is_err());
    }

    #[test]
    fn rejects_existing_file_identity_collisions() {
        let dir = TempDir::new();
        let inp = dir.join("in.json");
        let other = dir.join("other.json");
        fs::write(&inp, sample_five_accounts(450000)).unwrap();
        fs::write(&other, "{}").unwrap();
        assert!(same_existing_file(&inp, &inp));
        assert!(!same_existing_file(&inp, &dir.join("nonexistent.json")));
        assert!(!same_existing_file(&inp, &other));
        #[cfg(unix)]
        {
            let in_alias = dir.join("alias.json");
            fs::hard_link(&inp, &in_alias).unwrap();
            assert!(
                resolve_output_paths(&inp, Some(&in_alias), None)
                    .is_err_and(|e| e.contains("output path must not equal input path"))
            );
            assert!(
                resolve_output_paths(&inp, None, Some(&in_alias))
                    .is_err_and(|e| e.contains("output path must not equal input path"))
            );
            let out_b = dir.join("out_b.md");
            fs::hard_link(&other, &out_b).unwrap();
            assert!(
                resolve_output_paths(&inp, Some(&other), Some(&out_b))
                    .is_err_and(|e| e.contains("out_json and out_md must be distinct paths"))
            );
        }
    }

    #[test]
    fn detects_casefold_parent_alias_collisions() {
        let dir = TempDir::new();
        let dir2 = TempDir::new();
        let a = ResolvedPath {
            canon_parent: dir.0.clone(),
            file_name: "workpaper.json".into(),
            key: (PathBuf::from("/casefold/Reports"), "workpaper.json".into()),
        };
        let b_same_dir = ResolvedPath {
            canon_parent: dir.0.clone(),
            file_name: "WORKPAPER.JSON".into(),
            key: (PathBuf::from("/casefold/reports"), "workpaper.json".into()),
        };
        let b_diff_name = ResolvedPath {
            canon_parent: dir.0.clone(),
            file_name: "other.md".into(),
            key: (PathBuf::from("/casefold/reports"), "other.md".into()),
        };
        let b_diff_dir = ResolvedPath {
            canon_parent: dir2.0.clone(),
            file_name: "workpaper.json".into(),
            key: (PathBuf::from("/casefold/other"), "workpaper.json".into()),
        };
        assert!(same_resolved_target(&a, &b_same_dir));
        assert!(!same_resolved_target(&a, &b_diff_name));
        assert!(!same_resolved_target(&a, &b_diff_dir));
    }
}
