// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Draft-only, entity-grouped practitioner client-query digest (`close-control query-digest`).
//!
//! Aggregates open review queries and exceptions across one or more monthly-close
//! control-plane workpaper JSONs or a structured query-bundle JSON input, grouped
//! deterministically by `entity_id`, `tenant_id` and `period`, and sorted by
//! severity (`BLOCKED`/`HIGH`, `REVIEW`/`MEDIUM`, `INFO`/`LOW`) and `query_id`.
//!
//! Enforces strict entity/tenant isolation, `[A-Za-z0-9._-]+` token allowlists,
//! Markdown/HTML/autolink/bidi escaping, sanitised diagnostics and fail-closed
//! defence-in-depth TFN/PII screening (not an unconditional proof of zero PII in
//! caller-supplied text). Emits draft-only outputs; never auto-sends emails,
//! posts to portals or approves a close.

use crate::{
    Result, audit_log,
    clearing_tieout::{
        ResolvedPath, has_digit_run_pii, read_input_no_follow, resolve_output_paths, write_atomic,
    },
    entity_register, isodate,
    pyjson::{self, Json},
};
use num_traits::ToPrimitive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

pub const POLICY_VERSION: &str = "query-digest-v1";
pub const DIGEST_SCOPE_NOTICE: &str = "evidence_sha256 proves integrity of the canonical input bundle only; it does not prove query accuracy, confidentiality compliance, completeness of source workpapers or practitioner approval.";
pub const REVIEW_NOTICE: &str = "DRAFT ONLY: This client-query digest is a practitioner review aid only and requires human review, editing and manual dispatch. It never sends emails, posts to client portals or approves a close. Automated TFN/PII screening is a fail-closed defence-in-depth screen rather than an unconditional proof of zero PII in caller-supplied text.";

const SCOPE_LIMITATIONS: &[&str] = &[
    "Draft-only offline pack: requires practitioner review, editing and manual dispatch; never sends emails, posts to client portals or approves a close.",
    "Entity isolation: queries are grouped strictly by entity_id, tenant_id and period; conflicting entity/tenant mappings and duplicate query IDs within an entity are rejected.",
    "Automated TFN/PII screening is a fail-closed defence-in-depth screen, not an unconditional proof of zero PII in caller-supplied text; callers must sanitise source exports upstream.",
    "Path-component symlink checks inspect existing ancestors before reading or writing, reducing symlink traversal risk without eliminating OS-level concurrent parent-directory rename races (TOCTOU).",
];

const ROOT_KEYS: &[&str] = &[
    "schema_version",
    "bundle_id",
    "entity_id",
    "tenant_id",
    "tenant",
    "period",
    "period_end",
    "as_of",
    "reporting_period",
    "source_control",
    "control",
    "status",
    "overall_status",
    "queries",
    "client_queries",
    "exceptions",
    "findings",
    "summary",
    "workpaper_ref",
    "input_sha256",
    "result_sha256",
    "evidence_sha256",
    "source_fingerprint",
];

const ITEM_KEYS: &[&str] = &[
    "query_id",
    "item_id",
    "id",
    "entity_id",
    "tenant_id",
    "tenant",
    "period",
    "period_end",
    "as_of",
    "severity",
    "risk",
    "status",
    "source_control",
    "control",
    "kind",
    "classification",
    "finding_code",
    "account_code",
    "workpaper_ref",
    "question",
    "prompt",
    "action_required",
    "reason",
    "detail",
    "summary",
    "evidence_requested",
];

const EXTRA_DISALLOWED_PII_FIELDS: &[&str] = &[
    "payee_name",
    "employee_name",
    "contact_name",
    "customer_name",
    "vendor_name",
];

const TOKEN_PII_WORDS: &[&str] = &[
    "tfn", "dob", "bsb", "phone", "mobile", "acct", "email", "medicare", "passport", "alice",
    "bob", "john", "jane", "smith", "doe", "jones", "emily", "brown",
];

const PROSE_PII_WORDS: &[&str] = &[
    "tfn", "dob", "bsb", "phone", "mobile", "email", "medicare", "passport", "alice", "bob",
    "john", "jane", "smith", "doe", "jones", "emily", "brown",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SeverityTier {
    High,
    Medium,
    Low,
}

impl SeverityTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }
}

#[derive(Clone, Debug)]
struct QueryItem {
    query_id: String,
    entity_id: String,
    tenant_id: String,
    period: String,
    severity_label: String,
    tier: SeverityTier,
    source_control: String,
    account_code: Option<String>,
    workpaper_ref: Option<String>,
    question: String,
    evidence_requested: Option<String>,
    open: bool,
}

struct EntityPeriodGroup {
    entity_id: String,
    tenant_id: String,
    period: String,
    queries: Vec<QueryItem>,
}

struct RootDefaults {
    entity_id: Option<String>,
    tenant_id: Option<String>,
    period: Option<String>,
    source_control: Option<String>,
}

#[derive(Debug)]
pub struct QueryDigestOutput {
    pub json: Json,
    pub markdown: String,
}

#[derive(Clone, Copy)]
enum StringMode {
    Period,
    HexDigest,
    Prose,
    Token,
}

fn to_utf8_str(v: &Json) -> Option<String> {
    v.as_pystr().and_then(pyjson::PyStr::to_utf8)
}

fn opt_str(obj: &Json, key: &str) -> Result<Option<String>> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => to_utf8_str(v)
            .map(Some)
            .ok_or_else(|| format!("field '{key}' must be a string")),
    }
}

fn is_bidi_or_control(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// Escapes Markdown, HTML, autolink, table-pipe, strikethrough and link
/// metacharacters and strips Unicode bidi/control characters.
pub(crate) fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if is_bidi_or_control(ch) {
            continue;
        }
        if matches!(
            ch,
            '\\' | '`'
                | '*'
                | '_'
                | '['
                | ']'
                | '<'
                | '>'
                | '|'
                | '~'
                | ':'
                | '('
                | ')'
                | '&'
                | '.'
                | '@'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn screen_ascii_safe(text: &str, field: &str, max_len: usize) -> Result<()> {
    let ok = !text.is_empty()
        && text.len() <= max_len
        && text.is_ascii()
        && !text.bytes().any(|b| b < 0x20 || b == 0x7f)
        && !text.contains('@')
        && !text.contains('$');
    if !ok {
        return Err(format!("field '{field}' failed ASCII/PII boundary check"));
    }
    Ok(())
}

fn has_tfn9_in_text(text: &str) -> bool {
    text.split(|c: char| c.is_ascii_alphabetic())
        .any(entity_register::is_valid_tfn9)
}

fn screen_pii_common(text: &str, words: &[&str], field: &str) -> Result<()> {
    if has_tfn9_in_text(text) {
        return Err(format!("field '{field}' failed TFN mod-11 screening"));
    }
    audit_log::reject_text_pii(text, field)?;
    if has_digit_run_pii(text) || entity_register::has_bsb_pattern(text) {
        return Err(format!("field '{field}' failed TFN/BSB/PII screening"));
    }
    let words_ok = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .all(|w| !words.contains(&w.to_ascii_lowercase().as_str()));
    if !words_ok {
        return Err(format!("field '{field}' failed PII keyword screening"));
    }
    Ok(())
}

fn screen_token_string(text: &str, field: &str) -> Result<()> {
    screen_ascii_safe(text, field, 64)?;
    if matches!(text, "." | "..")
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(format!("field '{field}' contains disallowed characters"));
    }
    screen_pii_common(text, TOKEN_PII_WORDS, field)
}

fn screen_prose_string(text: &str, field: &str) -> Result<()> {
    screen_ascii_safe(text, field, 512)?;
    if text.trim().is_empty() {
        return Err(format!("field '{field}' must not be blank"));
    }
    screen_pii_common(text, PROSE_PII_WORDS, field)
}

fn validate_period(text: &str) -> Result<()> {
    let iso_date = text.len() == 10 && isodate::date_fromisoformat(text).is_some();
    let iso_month = text.len() == 7
        && text[..4]
            .parse::<u16>()
            .is_ok_and(|y| (1900..=2999).contains(&y))
        && text.as_bytes()[4] == b'-'
        && matches!(text.as_bytes()[5], b'0' | b'1')
        && text[5..7]
            .parse::<u8>()
            .is_ok_and(|m| (1..=12).contains(&m));
    let quarter = text.len() == 7
        && text[..4]
            .parse::<u16>()
            .is_ok_and(|y| (1900..=2999).contains(&y))
        && matches!(&text[4..], "-Q1" | "-Q2" | "-Q3" | "-Q4");
    let fy = text
        .strip_prefix("FY")
        .is_some_and(|y| matches!(y.len(), 2 | 4) && y.bytes().all(|b| b.is_ascii_digit()));
    if iso_date || iso_month || quarter || fy {
        Ok(())
    } else {
        Err("invalid period format".into())
    }
}

fn validate_hex64(text: &str) -> Result<()> {
    let ok = text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && !has_digit_run_pii(text)
        && !entity_register::has_bsb_pattern(text);
    if !ok {
        return Err("digest field failed 64-hex/PII screening".into());
    }
    Ok(())
}

fn static_schema_label(parent_key: Option<&str>) -> (&'static str, StringMode) {
    match parent_key {
        Some("period" | "period_end" | "as_of" | "reporting_period") => {
            ("period", StringMode::Period)
        }
        Some("input_sha256" | "result_sha256" | "evidence_sha256" | "source_fingerprint") => {
            ("digest", StringMode::HexDigest)
        }
        Some(
            "question" | "prompt" | "action_required" | "reason" | "detail" | "evidence_requested",
        ) => ("query text", StringMode::Prose),
        Some("summary") => ("summary text", StringMode::Prose),
        Some(k) if ROOT_KEYS.contains(&k) => ("root field", StringMode::Token),
        Some(k) if ITEM_KEYS.contains(&k) => ("query field", StringMode::Token),
        Some(_) => ("object value", StringMode::Token),
        None => ("array item", StringMode::Token),
    }
}

fn screen_number_str(text: &str) -> Result<()> {
    if has_tfn9_in_text(text) {
        return Err("numeric value failed TFN mod-11 screening".into());
    }
    if has_digit_run_pii(text) {
        return Err("numeric value failed digit-run PII screening".into());
    }
    Ok(())
}

fn reject_pii_tree(value: &Json, parent_key: Option<&str>) -> Result<()> {
    match value {
        Json::Str(s) => {
            let text = s
                .to_utf8()
                .ok_or("query-digest input contains invalid UTF-8 surrogate")?;
            let (field, mode) = static_schema_label(parent_key);
            match mode {
                StringMode::Period => {
                    screen_ascii_safe(&text, field, 64)?;
                    validate_period(&text)
                }
                StringMode::HexDigest => validate_hex64(&text),
                StringMode::Prose => screen_prose_string(&text, field),
                StringMode::Token => screen_token_string(&text, field),
            }
        }
        Json::Array(items) => items.iter().try_for_each(|it| reject_pii_tree(it, None)),
        Json::Object(pairs) => {
            for (k, v) in pairs {
                let key = k
                    .to_utf8()
                    .ok_or("query-digest input key contains invalid UTF-8 surrogate")?;
                let norm = key.to_ascii_lowercase().replace(['-', ' '], "_");
                if super::entity_register::DISALLOWED_PII_FIELDS.contains(&norm.as_str())
                    || EXTRA_DISALLOWED_PII_FIELDS.contains(&norm.as_str())
                {
                    return Err("disallowed PII field rejected".into());
                }
                screen_token_string(&key, "object key")?;
                reject_pii_tree(v, Some(norm.as_str()))?;
            }
            Ok(())
        }
        Json::Int(n) => screen_number_str(&n.to_string()),
        Json::Float(f) => {
            if !f.is_finite() {
                return Err("non-finite number rejected".into());
            }
            screen_number_str(&pyjson::float_repr(*f))
        }
        Json::Null | Json::Bool(_) => Ok(()),
    }
}

fn check_allowed_keys(obj: &Json, allowed: &[&str], context: &str) -> Result<()> {
    let pairs = obj
        .as_object()
        .ok_or_else(|| format!("{context} must be a JSON object"))?;
    for (k, _) in pairs {
        if !allowed.iter().any(|name| k.is(name)) {
            return Err(format!("unexpected field in {context}"));
        }
    }
    Ok(())
}

fn check_account_code_len(code: Option<&str>) -> Result<()> {
    if code.is_some_and(|c| c.len() > 32) {
        return Err("field 'account_code' must be at most 32 safe ASCII token characters".into());
    }
    Ok(())
}

fn pick_consistent_alias(obj: &Json, keys: &[&str], field: &str) -> Result<Option<String>> {
    let mut chosen: Option<String> = None;
    for key in keys {
        if let Some(val) = opt_str(obj, key)? {
            if let Some(prev) = &chosen
                && prev != &val
            {
                return Err(format!("conflicting '{field}' alias fields"));
            }
            chosen = Some(val);
        }
    }
    Ok(chosen)
}

fn parse_severity_token(raw: &str) -> Result<(String, SeverityTier)> {
    match raw.to_ascii_uppercase().as_str() {
        "BLOCKED" => Ok(("BLOCKED".into(), SeverityTier::High)),
        "HIGH" => Ok(("HIGH".into(), SeverityTier::High)),
        "REVIEW" => Ok(("REVIEW".into(), SeverityTier::Medium)),
        "MEDIUM" => Ok(("MEDIUM".into(), SeverityTier::Medium)),
        "INFO" => Ok(("INFO".into(), SeverityTier::Low)),
        "LOW" => Ok(("LOW".into(), SeverityTier::Low)),
        _ => Err("invalid query severity value".into()),
    }
}

fn parse_severity_and_open(item: &Json) -> Result<(String, SeverityTier, bool)> {
    let sev_opt = pick_consistent_alias(item, &["severity", "risk"], "severity")?;
    let status_opt = opt_str(item, "status")?;
    match status_opt.as_deref() {
        Some(st) if st.eq_ignore_ascii_case("open") => {
            let raw = sev_opt.ok_or("query item missing required 'severity'")?;
            let (label, tier) = parse_severity_token(&raw)?;
            Ok((label, tier, true))
        }
        Some(st)
            if matches!(
                st.to_ascii_lowercase().as_str(),
                "closed" | "resolved" | "pass"
            ) =>
        {
            let (label, tier) = match sev_opt {
                Some(raw) => parse_severity_token(&raw)?,
                None => ("INFO".into(), SeverityTier::Low),
            };
            Ok((label, tier, false))
        }
        Some(st) if sev_opt.is_none() => {
            let (label, tier) = parse_severity_token(st)?;
            Ok((label, tier, true))
        }
        Some(_) => Err("invalid query status value".into()),
        None => {
            let raw = sev_opt.ok_or("query item missing required severity or status")?;
            let (label, tier) = parse_severity_token(&raw)?;
            Ok((label, tier, true))
        }
    }
}

fn resolve_scoped_token(
    item: &Json,
    keys: &[&str],
    default: Option<&str>,
    field: &str,
) -> Result<String> {
    let item_val = pick_consistent_alias(item, keys, field)?;
    match (default, item_val) {
        (Some(parent), Some(child)) if parent != child => Err(format!(
            "query item {field} does not match workpaper {field}"
        )),
        (_, Some(child)) => Ok(child),
        (Some(parent), None) => Ok(parent.to_owned()),
        (None, None) => Err(format!("query item missing required '{field}'")),
    }
}

struct ItemFields {
    query_id: String,
    source_control: String,
    account_code: Option<String>,
    workpaper_ref: Option<String>,
    question: String,
    evidence_requested: Option<String>,
}

fn parse_item_text_fields(item: &Json, defaults: &RootDefaults) -> Result<ItemFields> {
    let finding_code = opt_str(item, "finding_code")?;
    let query_id = pick_consistent_alias(item, &["query_id", "item_id", "id"], "query_id")?
        .or_else(|| finding_code.clone())
        .ok_or("query item missing required 'query_id'")?;
    let primary_control =
        pick_consistent_alias(item, &["source_control", "control"], "source_control")?;
    let fallback_control =
        pick_consistent_alias(item, &["classification", "kind"], "classification")?;
    let source_control = primary_control
        .or_else(|| defaults.source_control.clone())
        .or(fallback_control)
        .or(finding_code)
        .ok_or("query item missing required 'source_control'")?;
    let account_code = opt_str(item, "account_code")?;
    check_account_code_len(account_code.as_deref())?;
    let workpaper_ref = opt_str(item, "workpaper_ref")?;
    let question = pick_consistent_alias(
        item,
        &[
            "question",
            "prompt",
            "action_required",
            "detail",
            "reason",
            "summary",
        ],
        "question",
    )?
    .ok_or("query item missing required 'question'")?;
    let evidence_requested = opt_str(item, "evidence_requested")?;
    Ok(ItemFields {
        query_id,
        source_control,
        account_code,
        workpaper_ref,
        question,
        evidence_requested,
    })
}

fn parse_item(item: &Json, defaults: &RootDefaults) -> Result<QueryItem> {
    check_allowed_keys(item, ITEM_KEYS, "query item")?;
    let entity_id = resolve_scoped_token(
        item,
        &["entity_id"],
        defaults.entity_id.as_deref(),
        "entity_id",
    )?;
    let tenant_id = resolve_scoped_token(
        item,
        &["tenant_id", "tenant"],
        defaults.tenant_id.as_deref(),
        "tenant_id",
    )?;
    let period = resolve_scoped_token(
        item,
        &["period", "period_end", "as_of"],
        defaults.period.as_deref(),
        "period",
    )?;
    let fields = parse_item_text_fields(item, defaults)?;
    let (severity_label, tier, open) = parse_severity_and_open(item)?;
    Ok(QueryItem {
        query_id: fields.query_id,
        entity_id,
        tenant_id,
        period,
        severity_label,
        tier,
        source_control: fields.source_control,
        account_code: fields.account_code,
        workpaper_ref: fields.workpaper_ref,
        question: fields.question,
        evidence_requested: fields.evidence_requested,
        open,
    })
}

fn validate_root_status(doc: &Json) -> Result<()> {
    if let Some(st) = pick_consistent_alias(doc, &["status", "overall_status"], "status")?
        && !matches!(
            st.to_ascii_uppercase().as_str(),
            "PASS" | "REVIEW" | "BLOCKED" | "DRAFT_READY"
        )
    {
        return Err("invalid workpaper status value".into());
    }
    Ok(())
}

fn validate_root_metadata(doc: &Json) -> Result<RootDefaults> {
    if let Some(sv) = doc.get("schema_version")
        && sv.as_plain_int().and_then(ToPrimitive::to_i64) != Some(1)
    {
        return Err("schema_version must equal 1".into());
    }
    for key in [
        "bundle_id",
        "workpaper_ref",
        "input_sha256",
        "result_sha256",
        "evidence_sha256",
        "source_fingerprint",
    ] {
        let _ = opt_str(doc, key)?;
    }
    if let Some(s) = doc.get("summary")
        && s.as_object().is_none()
    {
        return Err("field 'summary' must be a JSON object".into());
    }
    validate_root_status(doc)?;
    Ok(RootDefaults {
        entity_id: opt_str(doc, "entity_id")?,
        tenant_id: pick_consistent_alias(doc, &["tenant_id", "tenant"], "tenant_id")?,
        period: pick_consistent_alias(
            doc,
            &["period", "period_end", "as_of", "reporting_period"],
            "period",
        )?,
        source_control: pick_consistent_alias(
            doc,
            &["source_control", "control"],
            "source_control",
        )?,
    })
}

struct ParsedInputDoc {
    doc: Json,
    root_scope: Option<(String, String)>,
    items: Vec<QueryItem>,
}

fn parse_input_doc(raw: &str) -> Result<ParsedInputDoc> {
    let doc = pyjson::loads(raw).map_err(|_| "invalid query-digest JSON".to_string())?;
    reject_pii_tree(&doc, None)?;
    check_allowed_keys(&doc, ROOT_KEYS, "query-digest input")?;
    let defaults = validate_root_metadata(&doc)?;
    let root_scope = match (&defaults.entity_id, &defaults.tenant_id) {
        (Some(eid), Some(tid)) => Some((eid.clone(), tid.clone())),
        (Some(_), None) => return Err("workpaper 'entity_id' requires 'tenant_id'".into()),
        (None, _) => None,
    };
    let mut items = Vec::new();
    let mut found_array = false;
    for key in ["queries", "client_queries", "exceptions", "findings"] {
        if let Some(val) = doc.get(key) {
            found_array = true;
            let arr = val
                .as_array()
                .ok_or_else(|| format!("field '{key}' must be a JSON array"))?;
            for elem in arr {
                items.push(parse_item(elem, &defaults)?);
            }
        }
    }
    if !found_array {
        return Err(
            "query-digest input missing 'queries', 'client_queries', 'exceptions' or 'findings' array"
                .into(),
        );
    }
    let status = pick_consistent_alias(&doc, &["status", "overall_status"], "status")?;
    if items.is_empty() && status.is_some_and(|s| !s.eq_ignore_ascii_case("PASS")) {
        return Err("workpaper status is not PASS, but it lists no query".into());
    }
    Ok(ParsedInputDoc {
        doc,
        root_scope,
        items,
    })
}

struct AggregatedDigest {
    groups: Vec<EntityPeriodGroup>,
    entity_count: usize,
    total_input_queries: usize,
    closed_query_count: usize,
    open_query_count: usize,
    high_count: usize,
    medium_count: usize,
    low_count: usize,
}

fn register_entity_tenant(
    entity_id: &str,
    tenant_id: &str,
    entity_tenants: &mut BTreeMap<String, String>,
) -> Result<()> {
    if let Some(prev) = entity_tenants.get(entity_id) {
        if prev != tenant_id {
            return Err("entity_id mapped to conflicting tenant_id values across inputs".into());
        }
    } else {
        entity_tenants.insert(entity_id.to_owned(), tenant_id.to_owned());
    }
    Ok(())
}

fn check_entity_isolation(
    item: &QueryItem,
    entity_tenants: &mut BTreeMap<String, String>,
    seen_ids: &mut BTreeSet<(String, String)>,
) -> Result<()> {
    register_entity_tenant(&item.entity_id, &item.tenant_id, entity_tenants)?;
    if !seen_ids.insert((item.entity_id.clone(), item.query_id.clone())) {
        return Err("duplicate query_id detected within entity".into());
    }
    Ok(())
}

fn sort_groups(
    grouped: BTreeMap<(String, String, String), Vec<QueryItem>>,
) -> (usize, Vec<EntityPeriodGroup>) {
    let entity_count = grouped
        .keys()
        .map(|(e, _, _)| e.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let groups = grouped
        .into_iter()
        .map(|((entity_id, tenant_id, period), mut queries)| {
            queries.sort_by(|a, b| {
                a.tier
                    .cmp(&b.tier)
                    .then_with(|| a.query_id.cmp(&b.query_id))
            });
            EntityPeriodGroup {
                entity_id,
                tenant_id,
                period,
                queries,
            }
        })
        .collect();
    (entity_count, groups)
}

fn aggregate_items(
    root_scopes: Vec<(String, String)>,
    items: Vec<QueryItem>,
) -> Result<AggregatedDigest> {
    let total_input_queries = items.len();
    let mut entity_tenants: BTreeMap<String, String> = BTreeMap::new();
    for (eid, tid) in root_scopes {
        register_entity_tenant(&eid, &tid, &mut entity_tenants)?;
    }
    let mut seen_ids: BTreeSet<(String, String)> = BTreeSet::new();
    let mut grouped: BTreeMap<(String, String, String), Vec<QueryItem>> = BTreeMap::new();
    let mut closed_query_count = 0usize;
    let (mut high_count, mut medium_count, mut low_count) = (0usize, 0usize, 0usize);
    for item in items {
        check_entity_isolation(&item, &mut entity_tenants, &mut seen_ids)?;
        if !item.open {
            closed_query_count += 1;
            continue;
        }
        match item.tier {
            SeverityTier::High => high_count += 1,
            SeverityTier::Medium => medium_count += 1,
            SeverityTier::Low => low_count += 1,
        }
        let key = (
            item.entity_id.clone(),
            item.tenant_id.clone(),
            item.period.clone(),
        );
        grouped.entry(key).or_default().push(item);
    }
    let (entity_count, groups) = sort_groups(grouped);
    Ok(AggregatedDigest {
        groups,
        entity_count,
        total_input_queries,
        closed_query_count,
        open_query_count: high_count + medium_count + low_count,
        high_count,
        medium_count,
        low_count,
    })
}

fn query_to_json(q: &QueryItem) -> Json {
    Json::object([
        ("query_id", Json::str(&q.query_id)),
        ("entity_id", Json::str(&q.entity_id)),
        ("tenant_id", Json::str(&q.tenant_id)),
        ("period", Json::str(&q.period)),
        ("severity", Json::str(&q.severity_label)),
        ("severity_tier", Json::str(q.tier.as_str())),
        ("source_control", Json::str(&q.source_control)),
        (
            "account_code",
            q.account_code.as_deref().map_or(Json::Null, Json::str),
        ),
        (
            "workpaper_ref",
            q.workpaper_ref.as_deref().map_or(Json::Null, Json::str),
        ),
        ("question", Json::str(&q.question)),
        (
            "evidence_requested",
            q.evidence_requested
                .as_deref()
                .map_or(Json::Null, Json::str),
        ),
        ("status", Json::str("OPEN")),
    ])
}

fn group_counts(queries: &[QueryItem]) -> (usize, usize, usize) {
    let mut high = 0usize;
    let mut medium = 0usize;
    let mut low = 0usize;
    for q in queries {
        match q.tier {
            SeverityTier::High => high += 1,
            SeverityTier::Medium => medium += 1,
            SeverityTier::Low => low += 1,
        }
    }
    (high, medium, low)
}

fn group_to_json(g: &EntityPeriodGroup) -> Json {
    let (high, medium, low) = group_counts(&g.queries);
    Json::object([
        ("entity_id", Json::str(&g.entity_id)),
        ("tenant_id", Json::str(&g.tenant_id)),
        ("period", Json::str(&g.period)),
        ("draft_only", Json::Bool(true)),
        ("practitioner_review_required", Json::Bool(true)),
        ("query_count", Json::int(g.queries.len() as i64)),
        (
            "severity_counts",
            Json::object([
                ("high", Json::int(high as i64)),
                ("medium", Json::int(medium as i64)),
                ("low", Json::int(low as i64)),
            ]),
        ),
        (
            "queries",
            Json::Array(g.queries.iter().map(query_to_json).collect()),
        ),
    ])
}

fn build_summary_json(input_count: usize, agg: &AggregatedDigest) -> Json {
    Json::object([
        ("input_count", Json::int(input_count as i64)),
        ("entity_count", Json::int(agg.entity_count as i64)),
        ("group_count", Json::int(agg.groups.len() as i64)),
        (
            "total_input_queries",
            Json::int(agg.total_input_queries as i64),
        ),
        (
            "closed_query_count",
            Json::int(agg.closed_query_count as i64),
        ),
        ("open_query_count", Json::int(agg.open_query_count as i64)),
        ("high_count", Json::int(agg.high_count as i64)),
        ("medium_count", Json::int(agg.medium_count as i64)),
        ("low_count", Json::int(agg.low_count as i64)),
    ])
}

fn build_output_json(
    status: &str,
    digest_state: &str,
    evidence_sha256: &str,
    input_count: usize,
    agg: &AggregatedDigest,
) -> Json {
    Json::object([
        ("schema_version", Json::int(1)),
        ("policy_version", Json::str(POLICY_VERSION)),
        ("status", Json::str(status)),
        ("digest_state", Json::str(digest_state)),
        ("draft_only", Json::Bool(true)),
        ("practitioner_review_required", Json::Bool(true)),
        (
            "requires_manager_signoff",
            Json::Bool(agg.open_query_count > 0),
        ),
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("evidence_sha256", Json::str(evidence_sha256)),
        ("digest_scope_notice", Json::str(DIGEST_SCOPE_NOTICE)),
        ("summary", build_summary_json(input_count, agg)),
        (
            "entity_groups",
            Json::Array(agg.groups.iter().map(group_to_json).collect()),
        ),
        (
            "scope_limitations",
            Json::Array(SCOPE_LIMITATIONS.iter().map(|s| Json::str(s)).collect()),
        ),
    ])
}

fn render_summary_table(md: &mut String, groups: &[EntityPeriodGroup]) {
    let _ = writeln!(md, "## Entity Summary\n");
    if groups.is_empty() {
        let _ = writeln!(md, "No open queries across supplied inputs.\n");
        return;
    }
    let _ = writeln!(
        md,
        "| Entity ID | Tenant ID | Period | Open Queries | High | Medium | Low |"
    );
    let _ = writeln!(md, "| --- | --- | --- | ---: | ---: | ---: | ---: |");
    for g in groups {
        let (high, medium, low) = group_counts(&g.queries);
        let _ = writeln!(
            md,
            "| `{}` | `{}` | `{}` | {} | {} | {} | {} |",
            g.entity_id,
            g.tenant_id,
            g.period,
            g.queries.len(),
            high,
            medium,
            low
        );
    }
    let _ = writeln!(md);
}

fn render_group_section(md: &mut String, g: &EntityPeriodGroup) {
    let _ = writeln!(
        md,
        "### Entity `{}` | Tenant `{}` | Period `{}`\n",
        g.entity_id, g.tenant_id, g.period
    );
    let _ = writeln!(
        md,
        "> **DRAFT ONLY:** Practitioner review, editing and manual dispatch required before sending to client.\n"
    );
    let _ = writeln!(
        md,
        "| Query ID | Severity | Tier | Source Control | Account | Question | Evidence Requested |"
    );
    let _ = writeln!(md, "| --- | --- | --- | --- | --- | --- | --- |");
    for q in &g.queries {
        let acct = q.account_code.as_deref().unwrap_or("none");
        let ev = q
            .evidence_requested
            .as_deref()
            .map(escape_markdown)
            .unwrap_or_else(|| "none".to_string());
        let _ = writeln!(
            md,
            "| `{}` | `{}` | `{}` | `{}` | `{acct}` | {} | {ev} |",
            q.query_id,
            q.severity_label,
            q.tier.as_str(),
            q.source_control,
            escape_markdown(&q.question)
        );
    }
    let _ = writeln!(md);
}

fn render_markdown(
    status: &str,
    digest_state: &str,
    evidence_sha256: &str,
    input_count: usize,
    agg: &AggregatedDigest,
) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# Draft Client-Query Digest\n");
    let _ = writeln!(
        md,
        "**Overall status: {status} ({digest_state}) | Draft only: true | Practitioner review required: true**\n"
    );
    let _ = writeln!(md, "{REVIEW_NOTICE}\n");
    let _ = writeln!(md, "## Scope and Evidence Digests\n");
    let _ = writeln!(
        md,
        "- Policy: `{POLICY_VERSION}` | Engine: `{}`",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(
        md,
        "- Inputs processed: {input_count} | Entities: {} | Entity-period groups: {} | Open queries: {} (closed skipped: {})",
        agg.entity_count,
        agg.groups.len(),
        agg.open_query_count,
        agg.closed_query_count
    );
    let _ = writeln!(
        md,
        "- Severity breakdown: High/Blocked: {} | Medium/Review: {} | Low/Info: {}",
        agg.high_count, agg.medium_count, agg.low_count
    );
    let _ = writeln!(md, "- Evidence SHA-256: `{evidence_sha256}`");
    let _ = writeln!(md, "- Digest scope: {DIGEST_SCOPE_NOTICE}\n");
    render_summary_table(&mut md, &agg.groups);
    let _ = writeln!(md, "## Draft Client Queries by Entity and Period\n");
    if agg.groups.is_empty() {
        let _ = writeln!(
            md,
            "None. Zero open queries require practitioner follow-up.\n"
        );
    } else {
        for g in &agg.groups {
            render_group_section(&mut md, g);
        }
    }
    let _ = writeln!(md, "## Scope Limitations\n");
    for lim in SCOPE_LIMITATIONS {
        let _ = writeln!(md, "- {lim}");
    }
    md
}

pub fn run_from_inputs(raw_inputs: &[&str]) -> Result<QueryDigestOutput> {
    if raw_inputs.is_empty() {
        return Err("query-digest requires at least one input document".into());
    }
    let mut docs = Vec::with_capacity(raw_inputs.len());
    let mut root_scopes = Vec::new();
    let mut all_items = Vec::new();
    for raw in raw_inputs {
        let parsed = parse_input_doc(raw)?;
        docs.push((pyjson::canonical(&parsed.doc), parsed.doc));
        if let Some(scope) = parsed.root_scope {
            root_scopes.push(scope);
        }
        all_items.extend(parsed.items);
    }
    docs.sort_by(|a, b| a.0.cmp(&b.0));
    let bundle = Json::object([(
        "inputs",
        Json::Array(docs.into_iter().map(|(_, doc)| doc).collect()),
    )]);
    let evidence_sha256 = crate::sha256(pyjson::canonical(&bundle).as_bytes());
    let agg = aggregate_items(root_scopes, all_items)?;
    let (status, digest_state) = if agg.open_query_count == 0 {
        ("PASS", "PASS")
    } else {
        ("REVIEW", "DRAFT_READY")
    };
    let markdown = render_markdown(
        status,
        digest_state,
        &evidence_sha256,
        raw_inputs.len(),
        &agg,
    );
    let json = build_output_json(
        status,
        digest_state,
        &evidence_sha256,
        raw_inputs.len(),
        &agg,
    );
    Ok(QueryDigestOutput { json, markdown })
}

#[cfg(any(target_os = "macos", test))]
fn is_macos_system_symlink_pair(anc: &Path, target: &Path) -> bool {
    matches!(
        (anc.to_str(), target.to_str()),
        (Some("/var"), Some("private/var" | "/private/var"))
            | (Some("/tmp"), Some("private/tmp" | "/private/tmp"))
            | (Some("/etc"), Some("private/etc" | "/private/etc"))
    )
}

#[cfg(target_os = "macos")]
fn is_macos_system_symlink(anc: &Path) -> bool {
    fs::read_link(anc)
        .ok()
        .is_some_and(|target| is_macos_system_symlink_pair(anc, &target))
        && fs::metadata(anc).is_ok_and(|meta| meta.is_dir())
}

#[cfg(not(target_os = "macos"))]
fn is_macos_system_symlink(_anc: &Path) -> bool {
    false
}

fn check_no_symlink_ancestors_with(
    path: &Path,
    allow_system_symlink: impl Fn(&Path) -> bool,
) -> Result<()> {
    for anc in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let bad = match fs::symlink_metadata(anc) {
            Ok(m) if m.file_type().is_symlink() => !(anc != path && allow_system_symlink(anc)),
            Ok(m) => anc != path && !m.file_type().is_dir(),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        };
        if bad {
            return Err("symlink or invalid path ancestor rejected".into());
        }
    }
    Ok(())
}

fn check_no_symlink_ancestors(path: &Path) -> Result<()> {
    check_no_symlink_ancestors_with(path, is_macos_system_symlink)
}

fn write_digest_outputs(
    json_dest: Option<&ResolvedPath>,
    md_dest: Option<&ResolvedPath>,
    output: &QueryDigestOutput,
) -> Result<()> {
    if let Some(dest) = json_dest {
        write_atomic(
            dest,
            &(pyjson::pretty(&output.json) + "\n"),
            "query-digest JSON pack",
        )
        .map_err(|_| "cannot write query-digest JSON pack".to_string())?;
    }
    if let Some(dest) = md_dest {
        write_atomic(dest, &output.markdown, "query-digest Markdown pack")
            .map_err(|_| "cannot write query-digest Markdown pack".to_string())?;
    }
    Ok(())
}

pub fn run_files(
    input_paths: &[PathBuf],
    out_json: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<QueryDigestOutput> {
    if input_paths.is_empty() {
        return Err("query-digest requires at least one --input path".into());
    }
    for dest in [out_json, out_md].into_iter().flatten() {
        check_no_symlink_ancestors(dest)?;
    }
    let mut raws = Vec::with_capacity(input_paths.len());
    let mut json_dest = None;
    let mut md_dest = None;
    for path in input_paths {
        if !crate::beneath::is_active() {
            check_no_symlink_ancestors(path)?;
        }
        raws.push(
            read_input_no_follow(path)
                .map_err(|_| "cannot read query-digest input file".to_string())?,
        );
        let (jd, md) = resolve_output_paths(path, out_json, out_md)
            .map_err(|_| "invalid or conflicting query-digest output path".to_string())?;
        json_dest = jd;
        md_dest = md;
    }
    let refs: Vec<&str> = raws.iter().map(String::as_str).collect();
    let output = run_from_inputs(&refs)?;
    write_digest_outputs(json_dest.as_ref(), md_dest.as_ref(), &output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    fn j3(a: &str, b: &str, c: &str) -> String {
        format!("{a}{b}{c}")
    }

    fn assert_rejected_no_echo(cases: &[(&str, &str)]) {
        for (idx, (raw, needle)) in cases.iter().enumerate() {
            let err = run_from_inputs(&[raw]).unwrap_err();
            assert!(
                needle.is_empty() || !err.contains(needle),
                "case {idx} echoed '{needle}' in '{err}'"
            );
        }
    }

    #[test]
    fn handles_empty_and_closed_queries_with_pass_status() {
        let empty = r#"{"schema_version":1,"queries":[]}"#;
        let out = run_from_inputs(&[empty]).unwrap();
        assert!(out.json.at("status").is_str("PASS"));
        assert!(out.json.at("digest_state").is_str("PASS"));
        assert_eq!(out.json.at("draft_only").as_bool(), Some(true));
        assert_eq!(
            out.json.at("practitioner_review_required").as_bool(),
            Some(true)
        );
        assert_eq!(
            out.json.at("requires_manager_signoff").as_bool(),
            Some(false)
        );
        assert!(
            out.markdown
                .contains("Zero open queries require practitioner follow-up")
        );
        let closed = r#"{"schema_version":1,"entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06","queries":[{"query_id":"Q-001","source_control":"bas","status":"CLOSED","question":"confirmed BAS timing"}]}"#;
        let out_closed = run_from_inputs(&[closed]).unwrap();
        assert!(out_closed.json.at("status").is_str("PASS"));
        assert_eq!(
            out_closed
                .json
                .at("summary")
                .at("closed_query_count")
                .as_plain_int(),
            Some(&1.into())
        );
    }

    #[test]
    fn groups_and_sorts_entities_periods_and_severities_deterministically() {
        let wp_b = concat!(
            r#"{"schema_version":1,"entity_id":"ENT-002","tenant_id":"TNT-002","period_end":"2026-Q4","source_control":"clearing_tieout","status":"REVIEW","exceptions":["#,
            r#"{"query_id":"Q-020","status":"REVIEW","account_code":"825","action_required":"confirm PAYGW payable balance for Q4"}, "#,
            r#"{"item_id":"Q-010","severity":"HIGH","question":"explain ATO ICA variance","evidence_requested":"ATO ICA statement","workpaper_ref":"WP-01"}]}"#
        );
        let wp_a = concat!(
            r#"{"schema_version":1,"bundle_id":"BND-01","queries":["#,
            r#"{"query_id":"Q-002","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"INFO","status":"OPEN","source_control":"bas","question":"confirm GST adjustment"}, "#,
            r#"{"query_id":"Q-009","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"HIGH","source_control":"bas","question":"confirm BAS settlement"}, "#,
            r#"{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"BLOCKED","source_control":"bank_prep","question":"supply june bank statement"}, "#,
            r#"{"query_id":"Q-003","entity_id":"ENT-001","tenant_id":"TNT-001","period":"FY2026","risk":"LOW","source_control":"payroll","question":"confirm SG receipt date"}, "#,
            r#"{"query_id":"Q-004","entity_id":"ENT-001","tenant_id":"TNT-001","period":"FY26","severity":"MEDIUM","source_control":"prepost","status":"OPEN","question":"confirm accrual reversal"}, "#,
            r#"{"query_id":"Q-005","entity_id":"ENT-001","tenant_id":"TNT-001","period":"FY26","severity":"HIGH","status":"RESOLVED","source_control":"prepost","question":"resolved item"}]}"#
        );
        let out_ab = run_from_inputs(&[wp_a, wp_b]).unwrap();
        let out_ba = run_from_inputs(&[wp_b, wp_a]).unwrap();
        assert_eq!(
            pyjson::canonical(&out_ab.json),
            pyjson::canonical(&out_ba.json)
        );
        assert_eq!(out_ab.markdown, out_ba.markdown);
        assert!(out_ab.json.at("status").is_str("REVIEW"));
        assert!(out_ab.json.at("digest_state").is_str("DRAFT_READY"));
        assert_eq!(
            out_ab.json.at("summary").at("entity_count").as_plain_int(),
            Some(&2.into())
        );
        assert_eq!(
            out_ab.json.at("summary").at("group_count").as_plain_int(),
            Some(&4.into())
        );
        let groups = out_ab.json.at("entity_groups").as_array().unwrap();
        assert!(groups[0].at("entity_id").is_str("ENT-001"));
        assert!(groups[0].at("period").is_str("2026-06-30"));
        assert!(
            groups[0].at("queries").as_array().unwrap()[0]
                .at("query_id")
                .is_str("Q-001")
        );
        assert!(groups[3].at("entity_id").is_str("ENT-002"));
        assert!(out_ab.markdown.contains(DIGEST_SCOPE_NOTICE));
        assert!(out_ab.markdown.contains(REVIEW_NOTICE));
    }

    #[test]
    fn escapes_markdown_html_autolink_strikethrough_and_bidi() {
        let escaped = escape_markdown("a\u{202E}b\u{061C}\u{2066}\x07`*_[]<>|~:()\\&.@");
        assert_eq!(
            escaped,
            "ab\\`\\*\\_\\[\\]\\<\\>\\|\\~\\:\\(\\)\\\\\\&\\.\\@"
        );
        let doc = concat!(
            r#"{"schema_version":1,"queries":[{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"REVIEW","source_control":"clearing_tieout","#,
            r#""question":"~~strike~~ <script>alert(1)</script> [click](https://example.invalid) | *b* _i_ `c` \\x","#,
            r#""evidence_requested":"see https://example.invalid (note: BAS)"}]}"#
        );
        let out = run_from_inputs(&[doc]).unwrap();
        assert!(out.markdown.contains(r"\~\~strike\~\~ \<script\>alert\(1\)\</script\> \[click\]\(https\://example\.invalid\) \| \*b\* \_i\_ \`c\` \\x"));
        assert!(
            out.markdown
                .contains(r"see https\://example\.invalid \(note\: BAS\)")
        );
        assert!(!out.markdown.contains("<script>"));
    }

    #[test]
    fn escapes_entities_bare_domains_and_emails_in_rendered_markdown() {
        assert_eq!(
            escape_markdown("user@example.invalid &rlm; &#x202e; www.example.invalid"),
            r"user\@example\.invalid \&rlm; \&#x202e; www\.example\.invalid"
        );
        let doc = concat!(
            r#"{"schema_version":1,"queries":[{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"REVIEW","source_control":"bas","#,
            r#""question":"check &rlm; and &#x202e; at www.example.invalid"}]}"#
        );
        let out = run_from_inputs(&[doc]).unwrap();
        assert!(
            out.markdown
                .contains(r"check \&rlm; and \&#x202e; at www\.example\.invalid")
        );
        assert!(!out.markdown.contains(" &rlm;"));
        assert!(!out.markdown.contains(" &#x202e;"));
        assert!(!out.markdown.contains("www.example"));
    }

    #[test]
    fn rejects_pii_keys_tfn_bsb_emails_names_and_bad_tokens_without_echo() {
        let tfn_v = j3("123", "456", "782");
        let bsb_v = j3("062", "-", "000");
        let phone_v = j3("0412", " 345 ", "678");
        let bad_cases = [
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","tfn":"1","question":"ok"}]}"#.to_string(), "tfn".to_string()),
            (format!(r#"{{"schema_version":1,"queries":[{{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"check id {tfn_v}"}}]}}"#), tfn_v),
            (format!(r#"{{"schema_version":1,"queries":[{{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"call {phone_v}"}}]}}"#), phone_v),
            (format!(r#"{{"schema_version":1,"queries":[{{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"remit to {bsb_v}"}}]}}"#), bsb_v),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"send to alice@example.invalid"}]}"#.to_string(), "alice@example.invalid".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ask bob re BAS"}]}"#.to_string(), "bob".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ask Alice Smith"}]}"#.to_string(), "Alice".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT:1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#.to_string(), "ENT:1".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"..","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#.to_string(), "..".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas_alice","question":"ok"}]}"#.to_string(), "bas_alice".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"   "}]}"#.to_string(), "".to_string()),
            (r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"\uD800"}]}"#.to_string(), "D800".to_string()),
            (r#"{"schema_version":1,"queries":[{"\uD800":"x"}]}"#.to_string(), "D800".to_string()),
        ];
        let pairs: Vec<(&str, &str)> = bad_cases
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_rejected_no_echo(&pairs);
    }

    #[test]
    fn rejects_root_and_summary_schema_errors() {
        let bad_cases = [
            ("not json", "not json"),
            ("[]", "[]"),
            (r#"{"schema_version":2,"queries":[]}"#, ""),
            (
                r#"{"schema_version":1,"extra_secret_key":1,"queries":[]}"#,
                "extra_secret_key",
            ),
            (
                r#"{"schema_version":1,"custom_key":"bad value","queries":[]}"#,
                "custom_key",
            ),
            (r#"{"schema_version":1}"#, ""),
            (r#"{"schema_version":1,"queries":"bad"}"#, ""),
            (
                r#"{"schema_version":1,"status":"WEIRD_STATUS","queries":[]}"#,
                "WEIRD_STATUS",
            ),
            (
                r#"{"schema_version":1,"input_sha256":"badhex","queries":[]}"#,
                "badhex",
            ),
            (
                r#"{"schema_version":1,"period":"2026-99-99","queries":[]}"#,
                "2026-99-99",
            ),
            (
                r#"{"schema_version":1,"period":"2026-06","period_end":"2026-07","queries":[]}"#,
                "2026-07",
            ),
            (
                r#"{"schema_version":1,"summary":"confirm GST","queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"summary":{"n":1e309},"queries":[]}"#,
                "",
            ),
        ];
        assert_rejected_no_echo(&bad_cases);
        assert!(run_from_inputs(&[]).is_err());
        let ok_root = r#"{"schema_version":1,"status":"PASS","input_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","summary":{"count":1},"queries":["safe_item"]}"#;
        assert!(run_from_inputs(&[ok_root]).is_err());
        let ok_summary = r#"{"schema_version":1,"status":"PASS","input_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","summary":{"open_count":0},"queries":[]}"#;
        assert!(run_from_inputs(&[ok_summary]).is_ok());
    }

    #[test]
    fn rejects_item_schema_errors() {
        let long_acct = format!(
            r#"{{"schema_version":1,"queries":[{{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","account_code":"{}","question":"ok"}}]}}"#,
            "a".repeat(33)
        );
        let bad_cases = [
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","unknown_item_k":1,"question":"ok"}]}"#,
                "unknown_item_k",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"CRITICAL","source_control":"bas","question":"ok"}]}"#,
                "CRITICAL",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","status":"OPEN","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","status":"WEIRD","source_control":"bas","question":"ok"}]}"#,
                "WEIRD",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":123,"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (&long_acct, ""),
        ];
        assert_rejected_no_echo(&bad_cases);
    }

    #[test]
    fn rejects_isolation_and_duplicate_errors() {
        let bad_cases = [
            (
                r#"{"schema_version":1,"entity_id":"ENT-1","tenant_id":"TNT-1","queries":[{"query_id":"Q-1","entity_id":"ENT-2","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"entity_id":"ENT-1","queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"},{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok2"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"},{"query_id":"Q-2","entity_id":"ENT-1","tenant_id":"TNT-2","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok2"}]}"#,
                "",
            ),
        ];
        assert_rejected_no_echo(&bad_cases);
    }

    #[test]
    fn writes_files_atomically_and_reports_file_errors() {
        let dir = TempDir::new();
        let inp = dir.join("bundle.json");
        let valid = r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06-30","severity":"LOW","source_control":"bas","question":"confirm GST adjustment"}]}"#;
        fs::write(&inp, valid).unwrap();
        let out_j = dir.join("digest.json");
        let out_m = dir.join("digest.md");
        assert!(run_files(&[], None, None).is_err());
        let miss_err = run_files(&[dir.join("missing.json")], None, None).unwrap_err();
        assert!(!miss_err.contains("missing.json"));
        let overlap_err = run_files(std::slice::from_ref(&inp), Some(&inp), None).unwrap_err();
        assert!(!overlap_err.contains("bundle.json"));
        let dir_err_j = run_files(std::slice::from_ref(&inp), Some(&dir.0), None).unwrap_err();
        assert!(!dir_err_j.contains(dir.0.to_str().unwrap()));
        let dir_err_m = run_files(std::slice::from_ref(&inp), None, Some(&dir.0)).unwrap_err();
        assert!(!dir_err_m.contains(dir.0.to_str().unwrap()));
        assert!(run_files(std::slice::from_ref(&inp), None, None).is_ok());
        assert!(run_files(std::slice::from_ref(&inp), Some(&out_j), None).is_ok());
        let out = run_files(&[inp], Some(&out_j), Some(&out_m)).unwrap();
        assert!(out.json.at("status").is_str("REVIEW"));
        assert!(
            fs::read_to_string(&out_j)
                .unwrap()
                .contains("\"draft_only\": true")
        );
        assert!(fs::read_to_string(&out_m).unwrap().contains("DRAFT ONLY:"));
    }

    #[test]
    fn rejects_conflicting_tenant_mappings_across_empty_workpapers() {
        let wp_a = r#"{"schema_version":1,"entity_id":"ENT-1","tenant_id":"TNT-1","queries":[]}"#;
        let wp_b = r#"{"schema_version":1,"entity_id":"ENT-1","tenant_id":"TNT-2","queries":[]}"#;
        let wp_same =
            r#"{"schema_version":1,"entity_id":"ENT-1","tenant_id":"TNT-1","exceptions":[]}"#;
        let wp_item = r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-2","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#;
        assert!(run_from_inputs(&[wp_a, wp_b]).is_err());
        assert!(run_from_inputs(&[wp_a, wp_item]).is_err());
        assert!(run_from_inputs(&[wp_a, wp_same]).is_ok());
    }

    #[test]
    fn rejects_numeric_tfn_and_digit_runs_in_nested_summary() {
        let tfn_num = j3("123", "456", "782");
        let run8_num = j3("1234", "56", "78");
        let bad_cases = [
            (
                format!(
                    r#"{{"schema_version":1,"summary":{{"nested":{{"tax_id":{tfn_num}}}}},"queries":[]}}"#
                ),
                tfn_num.clone(),
            ),
            (
                format!(
                    r#"{{"schema_version":1,"summary":{{"nested":{{"ref_id":{run8_num}}}}},"queries":[]}}"#
                ),
                run8_num.clone(),
            ),
            (
                format!(
                    r#"{{"schema_version":1,"summary":{{"nested":{{"amt":{run8_num}.0}}}},"queries":[]}}"#
                ),
                run8_num,
            ),
        ];
        let pairs: Vec<(&str, &str)> = bad_cases
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_rejected_no_echo(&pairs);
        let safe =
            r#"{"schema_version":1,"summary":{"nested":{"count":2,"amount":123.45}},"queries":[]}"#;
        assert!(run_from_inputs(&[safe]).is_ok());
    }

    #[test]
    fn rejects_non_string_metadata_and_conflicting_or_malformed_aliases() {
        let bad_cases = [
            (r#"{"schema_version":1,"bundle_id":123,"queries":[]}"#, ""),
            (
                r#"{"schema_version":1,"input_sha256":123,"queries":[]}"#,
                "",
            ),
            (r#"{"schema_version":1,"entity_id":42,"queries":[]}"#, ""),
            (r#"{"schema_version":1,"tenant_id":true,"queries":[]}"#, ""),
            (r#"{"schema_version":1,"period":202606,"queries":[]}"#, ""),
            (
                r#"{"schema_version":1,"source_control":123,"queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"status":"PASS","overall_status":"REVIEW","queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","item_id":"Q-2","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","item_id":123,"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","risk":"HIGH","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","risk":1,"source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","control":"payroll","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok","prompt":"other"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok","prompt":1}]}"#,
                "",
            ),
        ];
        assert_rejected_no_echo(&bad_cases);
    }

    #[test]
    fn rejects_invalid_and_symlink_path_ancestors_without_echo() {
        let dir = TempDir::new();
        let blocker = dir.join("blocker_file");
        fs::write(&blocker, "x").unwrap();
        let err = check_no_symlink_ancestors(&blocker.join("child.json")).unwrap_err();
        assert!(!err.contains("blocker_file"));
        #[cfg(unix)]
        {
            let real_dir = dir.join("real_dir");
            fs::create_dir_all(&real_dir).unwrap();
            let valid_in = real_dir.join("bundle.json");
            fs::write(&valid_in, r#"{"schema_version":1,"queries":[]}"#).unwrap();
            let sym_dir = dir.join("sym_dir");
            std::os::unix::fs::symlink(&real_dir, &sym_dir).unwrap();
            for res in [
                run_files(&[sym_dir.join("bundle.json")], None, None),
                run_files(
                    std::slice::from_ref(&valid_in),
                    Some(&sym_dir.join("out.json")),
                    None,
                ),
                run_files(
                    std::slice::from_ref(&valid_in),
                    None,
                    Some(&sym_dir.join("out.md")),
                ),
            ] {
                let sym_err = res.unwrap_err();
                assert!(!sym_err.contains("sym_dir"));
                assert!(sym_err.contains("symlink"));
            }
            assert!(check_no_symlink_ancestors(&sym_dir).is_err());
            let allow_sym = |p: &Path| is_macos_system_symlink(p) || p == sym_dir;
            assert!(
                check_no_symlink_ancestors_with(&sym_dir.join("bundle.json"), allow_sym).is_ok()
            );
            assert!(check_no_symlink_ancestors_with(&sym_dir, allow_sym).is_err());
        }
    }

    #[test]
    fn macos_system_symlink_pair_matching_is_fail_closed() {
        for (anc, target) in [
            ("/var", "private/var"),
            ("/var", "/private/var"),
            ("/tmp", "private/tmp"),
            ("/tmp", "/private/tmp"),
            ("/etc", "private/etc"),
            ("/etc", "/private/etc"),
        ] {
            assert!(is_macos_system_symlink_pair(
                Path::new(anc),
                Path::new(target)
            ));
        }
        for (anc, target) in [
            ("/var", "private/tmp"),
            ("/var", "/private/etc"),
            ("/tmp", "private/var"),
            ("/tmp", "/private/etc"),
            ("/etc", "private/var"),
            ("/etc", "/private/tmp"),
            ("/var", "var"),
            ("/var/folders", "private/var"),
            ("/opt", "private/var"),
        ] {
            assert!(!is_macos_system_symlink_pair(
                Path::new(anc),
                Path::new(target)
            ));
        }
        assert!(!is_macos_system_symlink(Path::new("nonexistent")));
        #[cfg(target_os = "macos")]
        {
            assert!(check_no_symlink_ancestors(Path::new("/var/nonexistent-child")).is_ok());
            assert!(check_no_symlink_ancestors(Path::new("/var")).is_err());
        }
    }

    #[test]
    fn rejects_explicit_null_root_metadata() {
        let bad_cases = [
            (
                r#"{"schema_version":1,"input_sha256":null,"queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"result_sha256":null,"queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"evidence_sha256":null,"queries":[]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"source_fingerprint":null,"queries":[]}"#,
                "",
            ),
            (r#"{"schema_version":1,"bundle_id":null,"queries":[]}"#, ""),
            (
                r#"{"schema_version":1,"workpaper_ref":null,"queries":[]}"#,
                "",
            ),
            (r#"{"schema_version":1,"entity_id":null,"queries":[]}"#, ""),
            (r#"{"schema_version":1,"tenant_id":null,"queries":[]}"#, ""),
            (r#"{"schema_version":1,"period":null,"queries":[]}"#, ""),
            (
                r#"{"schema_version":1,"source_control":null,"queries":[]}"#,
                "",
            ),
            (r#"{"schema_version":1,"status":null,"queries":[]}"#, ""),
        ];
        assert_rejected_no_echo(&bad_cases);
    }

    #[test]
    fn rejects_explicit_null_item_fields_and_aliases() {
        let bad_cases = [
            (
                r#"{"schema_version":1,"queries":[{"query_id":null,"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","id":null,"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","finding_code":null,"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","risk":null,"source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","control":null,"question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok","prompt":null}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","account_code":null,"question":"ok"}]}"#,
                "",
            ),
        ];
        assert_rejected_no_echo(&bad_cases);
    }

    #[test]
    fn accepts_distinct_finding_code_from_query_id_and_source_control() {
        let doc = concat!(
            r#"{"schema_version":1,"queries":["#,
            r#"{"query_id":"Q-001","finding_code":"ABN_DUPLICATE","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"HIGH","source_control":"health_check","kind":"tax","question":"verify supplier ABN"}, "#,
            r#"{"id":"Q-002","finding_code":"GST_VARIANCE","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","control":"bas","question":"confirm GST adjustment"}, "#,
            r#"{"finding_code":"STALE_BANK","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"MEDIUM","question":"confirm bank tieout"}]}"#
        );
        let out = run_from_inputs(&[doc]).unwrap();
        let queries = out.json.at("entity_groups").as_array().unwrap()[0]
            .at("queries")
            .as_array()
            .unwrap();
        assert_eq!(queries.len(), 3);
        assert!(queries[0].at("query_id").is_str("Q-001"));
        assert!(queries[0].at("source_control").is_str("health_check"));
        assert!(queries[1].at("query_id").is_str("STALE_BANK"));
        assert!(queries[1].at("source_control").is_str("STALE_BANK"));
        assert!(queries[2].at("query_id").is_str("Q-002"));
        assert!(queries[2].at("source_control").is_str("bas"));
        assert_rejected_no_echo(&[
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","id":"Q-2","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
            (
                r#"{"schema_version":1,"queries":[{"query_id":"Q-1","finding_code":123,"entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"ok"}]}"#,
                "",
            ),
        ]);
    }

    #[test]
    fn a_period_month_is_2_digits() {
        assert!(validate_period("2026-05").is_ok());
        assert!(validate_period("2026-+5").is_err());
    }

    #[test]
    fn a_workpaper_that_did_not_pass_must_list_a_query() {
        let digest =
            |fields: &str| run_from_inputs(&[&format!(r#"{{"schema_version":1,{fields}}}"#)]);
        for (key, status) in [
            ("status", "BLOCKED"),
            ("overall_status", "review"),
            ("status", "DRAFT_READY"),
        ] {
            assert_eq!(
                digest(&format!(r#""{key}":"{status}","queries":[]"#)).err(),
                Some("workpaper status is not PASS, but it lists no query".to_owned())
            );
        }
        for fields in [
            r#""status":"PASS","queries":[]"#,
            r#""queries":[]"#,
            r#""entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-Q4","source_control":"bas","status":"REVIEW","queries":[{"query_id":"Q-001","status":"closed","question":"confirm the lodged figure"}]"#,
        ] {
            assert!(digest(fields).unwrap().json.at("status").is_str("PASS"));
        }
    }
}
