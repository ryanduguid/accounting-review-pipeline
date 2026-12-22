// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Additional read-only close-control MCP tools (health check, schedule tie-out,
//! bank prep, clearing tie-out, inter-entity tie-out, entity register, payment
//! check and query digest).

use crate::{
    Result, clearing_tieout, close_schedules, entity_register, health_check, inter_entity_tieout,
    isodate,
    mcp::{Arguments, string_property, tool},
    payment_check,
    pyjson::{self, Json},
    query_digest,
};

fn integer_property(description: &str) -> Json {
    Json::object([
        ("type", Json::str("integer")),
        ("description", Json::str(description)),
    ])
}

fn health_check_tool() -> Json {
    let path = string_property;
    tool(
        "health-check",
        "Run deterministic Xero CSV health checks and emit risk-ranked findings.",
        vec![
            ("contacts", path("optional relative path to contacts CSV")),
            (
                "transactions",
                path("optional relative path to account transactions CSV"),
            ),
            (
                "trial_balance",
                path("optional relative path to trial balance CSV"),
            ),
            (
                "account_classes",
                path("optional relative path to account classes CSV"),
            ),
            (
                "bank_summary",
                path("optional relative path to bank summary CSV"),
            ),
            ("as_of", string_property("optional as-of date, YYYY-MM-DD")),
            (
                "period_start",
                string_property("optional period start date, YYYY-MM-DD"),
            ),
            (
                "period_end",
                string_property("optional period end date, YYYY-MM-DD"),
            ),
            (
                "stale_days",
                integer_property("days before an unreconciled bank item is stale (default 30)"),
            ),
            (
                "duplicate_window_days",
                integer_property("days within which matching bills flag duplicates (default 7)"),
            ),
            (
                "concentration_pct",
                integer_property("single-supplier concentration threshold percent (default 30)"),
            ),
        ],
        &[],
    )
}

fn bank_prep_tool() -> Json {
    let path = string_property;
    tool(
        "bank-prep",
        "Match bank statement lines against ledger lines and flag reconciling items.",
        vec![
            ("statement", path("relative path to bank statement CSV")),
            ("ledger", path("relative path to bank ledger CSV")),
            (
                "opening_statement",
                string_property("opening bank statement balance, decimal AUD"),
            ),
            (
                "closing_statement",
                string_property("closing bank statement balance, decimal AUD"),
            ),
            (
                "opening_ledger",
                string_property("opening bank ledger balance, decimal AUD"),
            ),
            (
                "closing_ledger",
                string_property("closing bank ledger balance, decimal AUD"),
            ),
        ],
        &[
            "statement",
            "ledger",
            "opening_statement",
            "closing_statement",
            "opening_ledger",
            "closing_ledger",
        ],
    )
}

fn payment_check_tool() -> Json {
    let path = string_property;
    tool(
        "payment-check",
        "Validate an Australian Direct Entry ABA payment batch against a verified baseline.",
        vec![
            ("aba", path("relative path to Direct Entry ABA batch file")),
            (
                "baseline",
                path("relative path to verified supplier bank baseline JSON"),
            ),
            (
                "callbacks",
                path("optional relative path to verified callback evidence JSON"),
            ),
            (
                "as_of",
                string_property("optional reference timestamp, YYYY-MM-DDTHH:MM:SSZ or +/-HH:MM"),
            ),
            (
                "verify_artifact",
                path("optional relative path to a saved payment-check artifact JSON"),
            ),
        ],
        &["aba", "baseline"],
    )
}

fn query_digest_tool() -> Json {
    tool(
        "query-digest",
        "Aggregate open close review queries and exceptions into a draft practitioner pack.",
        vec![(
            "inputs",
            Json::object([
                ("type", Json::str("array")),
                (
                    "items",
                    string_property("relative path to a workpaper or query-bundle JSON"),
                ),
                ("minItems", Json::int(1)),
            ]),
        )],
        &["inputs"],
    )
}

pub(crate) fn extra_tools() -> Vec<Json> {
    let path = string_property;
    vec![
        health_check_tool(),
        tool(
            "schedule-tieout",
            "Validate close schedule roll-forwards and tie closing balances to the trial balance.",
            vec![
                ("schedule", path("relative path to close schedule CSV")),
                ("trial_balance", path("relative path to trial balance CSV")),
            ],
            &["schedule", "trial_balance"],
        ),
        bank_prep_tool(),
        tool(
            "clearing-tieout",
            "Reconcile Australian GST, PAYGW, super, wages and ATO ICA clearing accounts.",
            vec![("input", path("relative path to clearing-tieout input JSON"))],
            &["input"],
        ),
        tool(
            "inter-entity-tieout",
            "Reconcile reciprocal inter-entity loan accounts and flag Division 7A indicators.",
            vec![(
                "input",
                path("relative path to inter-entity-tieout input JSON"),
            )],
            &["input"],
        ),
        tool(
            "entity-register",
            "Reconcile client-group entity registers across source exports with ABN/ACN checks.",
            vec![("input", path("relative path to entity-register input JSON"))],
            &["input"],
        ),
        payment_check_tool(),
        query_digest_tool(),
    ]
}

fn optional_date(args: &Arguments, key: &str) -> Result<Option<isodate::Date>> {
    match args.optional_text(key)? {
        None => Ok(None),
        Some(raw) => isodate::date_fromisoformat(&raw)
            .map(Some)
            .ok_or_else(|| format!("invalid {key} date; expected YYYY-MM-DD")),
    }
}

fn optional_i32(args: &Arguments, key: &str, default: i32) -> Result<i32> {
    match args.raw(key) {
        None => Ok(default),
        Some(value) => value
            .as_plain_int()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| format!("{key} must be an integer.")),
    }
}

fn run_health_check(args: &Arguments) -> Result<Json> {
    let contacts = args.optional_path("contacts")?;
    let transactions = args.optional_path("transactions")?;
    let trial_balance = args.optional_path("trial_balance")?;
    let account_classes = args.optional_path("account_classes")?;
    let bank_summary = args.optional_path("bank_summary")?;
    let config = health_check::HealthCheckConfig {
        contacts: contacts.as_deref(),
        transactions: transactions.as_deref(),
        trial_balance: trial_balance.as_deref(),
        account_classes: account_classes.as_deref(),
        bank_summary: bank_summary.as_deref(),
        as_of: optional_date(args, "as_of")?,
        period_start: optional_date(args, "period_start")?,
        period_end: optional_date(args, "period_end")?,
        stale_days: optional_i32(args, "stale_days", 30)?,
        duplicate_window_days: optional_i32(args, "duplicate_window_days", 7)?,
        concentration_pct: i128::from(optional_i32(args, "concentration_pct", 30)?),
        hash_key: None,
    };
    health_check::run(&config)
}

fn run_bank_prep(args: &Arguments) -> Result<Json> {
    let statement_path = args.path("statement")?;
    let ledger_path = args.path("ledger")?;
    let cents = |key: &str| {
        let raw = args.text(key)?;
        health_check::parse_cents_strict(&raw, key)
    };
    close_schedules::bank_prep(&close_schedules::BankPrepInput {
        statement_path: &statement_path,
        ledger_path: &ledger_path,
        opening_statement_cents: cents("opening_statement")?,
        closing_statement_cents: cents("closing_statement")?,
        opening_ledger_cents: cents("opening_ledger")?,
        closing_ledger_cents: cents("closing_ledger")?,
        hash_key: None,
    })
}

fn run_payment_check(args: &Arguments) -> Result<Json> {
    let aba_path = args.path("aba")?;
    let baseline_path = args.path("baseline")?;
    let callbacks = args.optional_path("callbacks")?;
    let as_of = args.optional_text("as_of")?;
    let verify_artifact = args.optional_path("verify_artifact")?;
    let cfg = payment_check::RunConfig {
        aba_path: &aba_path,
        baseline_path: &baseline_path,
        callbacks_path: callbacks.as_deref(),
        out_json: None,
        out_md: None,
        as_of: as_of.as_deref(),
        verify_artifact: verify_artifact.as_deref(),
    };
    payment_check::run_file(&cfg).map(|output| output.json)
}

pub(crate) fn run_extra_tool(name: &str, args: &Arguments) -> Option<Result<String>> {
    let pretty = |value: Result<Json>| value.map(|value| pyjson::pretty(&value));
    Some(match name {
        "health-check" => pretty(run_health_check(args)),
        "schedule-tieout" => pretty((|| {
            close_schedules::schedule_tieout(
                &args.path("schedule")?,
                &args.path("trial_balance")?,
                None,
            )
        })()),
        "bank-prep" => pretty(run_bank_prep(args)),
        "clearing-tieout" => pretty((|| {
            clearing_tieout::run_file(&args.path("input")?, None, None).map(|o| o.json)
        })()),
        "inter-entity-tieout" => pretty((|| {
            inter_entity_tieout::run_file(&args.path("input")?, None, None).map(|o| o.json)
        })()),
        "entity-register" => pretty((|| {
            entity_register::run_file(&args.path("input")?, None, None).map(|o| o.json)
        })()),
        "payment-check" => pretty(run_payment_check(args)),
        "query-digest" => pretty((|| {
            query_digest::run_files(&args.files("inputs")?, None, None).map(|o| o.json)
        })()),
        _ => return None,
    })
}
