// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::{
    Result, audit_log, bas, classification, close_schedules, coding, comparison,
    decimal::Decimal,
    drivers, duplicates, engine, exceptions, fixed_assets, health_check, isodate, journal_entries,
    loader, mcp,
    models::Status,
    overdue, payroll, prepost, publication,
    pyjson::{self, Json, PyStr},
    pypath, pytext, queue, reconciliation, reconciliation_report, render, report,
    sampling::SampleRequest,
    schedules, scorecard, statement, stdio, viewer,
};
use num_bigint::BigInt;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

const COMMANDS: [&str; 33] = [
    "review",
    "workbench",
    "view",
    "queue",
    "reconcile",
    "drivers",
    "compare",
    "classify",
    "schedule",
    "demo",
    "jet",
    "duplicates",
    "fixed-assets",
    "coding",
    "scorecard",
    "mcp",
    "payroll",
    "statement",
    "bas",
    "prepost",
    "overdue",
    "rules",
    "render",
    "health-check",
    "exceptions",
    "schedule-tieout",
    "bank-prep",
    "clearing-tieout",
    "inter-entity-tieout",
    "signoff",
    "entity-register",
    "payment-check",
    "query-digest",
];
fn usage_block(help: &'static str) -> &'static str {
    let sep = if help.contains("\r\n\r\n") {
        "\r\n\r\n"
    } else {
        "\n\n"
    };
    &help[..help.find(sep).unwrap() + sep.len() / 2]
}

fn text(command: &str, usage: bool) -> &'static str {
    macro_rules! saved {
        ($name:literal) => {{
            let help = include_str!(concat!("help/", $name, "-help.txt"));
            if usage { usage_block(help) } else { help }
        }};
    }
    match command {
        "review" => saved!("review"),
        "workbench" => saved!("workbench"),
        "view" => saved!("view"),
        "queue" => saved!("queue"),
        "reconcile" => saved!("reconcile"),
        "drivers" => saved!("drivers"),
        "compare" => saved!("compare"),
        "classify" => saved!("classify"),
        "schedule" => saved!("schedule"),
        "demo" => saved!("demo"),
        "jet" => saved!("jet"),
        "duplicates" => saved!("duplicates"),
        "fixed-assets" => saved!("fixed-assets"),
        "coding" => saved!("coding"),
        "scorecard" => saved!("scorecard"),
        "mcp" => saved!("mcp"),
        "payroll" => saved!("payroll"),
        "statement" => saved!("statement"),
        "bas" => saved!("bas"),
        "prepost" => saved!("prepost"),
        "overdue" => saved!("overdue"),
        "rules" => saved!("rules"),
        "render" => saved!("render"),
        "health-check" => saved!("health-check"),
        "exceptions" => saved!("exceptions"),
        "schedule-tieout" => saved!("schedule-tieout"),
        "bank-prep" => saved!("bank-prep"),
        "clearing-tieout" => saved!("clearing-tieout"),
        "inter-entity-tieout" => saved!("inter-entity-tieout"),
        "signoff" => saved!("signoff"),
        "entity-register" => saved!("entity-register"),
        "payment-check" => saved!("payment-check"),
        "query-digest" => saved!("query-digest"),
        _ => saved!("root"),
    }
}
fn usage_error(command: &str, message: &str) -> i32 {
    let label = if command == "workbench" {
        "review"
    } else {
        command
    };
    crate::err!(
        "{}close-control{}: error: {message}\n",
        text(command, true),
        if label.is_empty() {
            String::new()
        } else {
            format!(" {label}")
        }
    );
    1
}
fn both(flags: &'static [&'static str]) -> (&'static [&'static str], &'static [&'static str]) {
    (flags, flags)
}

fn status_exit(value: &Json) -> i32 {
    if value.at("status").is_str("PASS") {
        0
    } else {
        2
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one match arm per command's option lists"
)]
/// The options a command accepts and requires; None for an unknown command.
fn options(command: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    Some(match command {
        "review" => (
            &[
                "--current",
                "--prior",
                "--mapping",
                "--mapping-policy",
                "--balance-policy",
                "--subledger",
                "--review-note",
                "--equity-schedule",
                "--equity-currency",
                "--equity-currency-evidence",
                "--calculation-evidence",
                "--require-calculation",
                "--require-control",
                "--output",
                "--absolute-threshold",
                "--percentage-threshold",
                "--reconciliation-tolerance",
                "--gst-mapping",
                "--gst-settlements",
                "--gst-absolute-tolerance",
                "--gst-percentage-tolerance",
                "--contacts",
                "--sample",
                "--seed",
            ],
            &["--current", "--prior", "--output"],
        ),
        "workbench" => (
            &[
                "--current",
                "--prior",
                "--mapping",
                "--mapping-policy",
                "--balance-policy",
                "--subledger",
                "--review-note",
                "--equity-schedule",
                "--equity-currency",
                "--equity-currency-evidence",
                "--calculation-evidence",
                "--require-calculation",
                "--require-control",
                "--output",
                "--absolute-threshold",
                "--percentage-threshold",
                "--reconciliation-tolerance",
                "--gst-mapping",
                "--gst-settlements",
                "--gst-absolute-tolerance",
                "--gst-percentage-tolerance",
                "--contacts",
            ],
            &["--current", "--prior", "--output"],
        ),
        "view" => (&["--pack-dir"], &["--pack-dir"]),
        "queue" => (
            &[
                "--pack-dir",
                "--period",
                "--status",
                "--reviewer",
                "--summary",
            ],
            &["--pack-dir"],
        ),
        "reconcile" => (
            &[
                "--transactions",
                "--tenant",
                "--account-id",
                "--currency",
                "--period-start",
                "--period-end",
                "--opening-balance",
                "--closing-balance",
                "--opening-items",
                "--decisions",
                "--decisions-escaped",
                "--output",
            ],
            &[
                "--transactions",
                "--tenant",
                "--account-id",
                "--currency",
                "--period-start",
                "--period-end",
                "--opening-balance",
                "--closing-balance",
                "--output",
            ],
        ),
        "drivers" => (
            &[
                "--pack-dir",
                "--transactions",
                "--currency",
                "--top",
                "--output",
            ],
            &["--pack-dir", "--transactions", "--currency", "--output"],
        ),
        "compare" => (
            &[
                "--previous-pack",
                "--current-pack",
                "--previous-tb",
                "--current-tb",
                "--responses",
            ],
            &[
                "--previous-pack",
                "--current-pack",
                "--previous-tb",
                "--current-tb",
            ],
        ),
        "classify" => both(&[
            "--original-transactions",
            "--current-transactions",
            "--coding-evidence",
            "--currency",
        ]),
        "schedule" => both(&["--kind", "--input"]),
        "demo" => both(&["--output"]),
        "duplicates" => both(&[
            "--documents",
            "--currency",
            "--period-start",
            "--period-end",
        ]),
        "fixed-assets" => both(&["--register", "--trial-balance", "--currency"]),
        "coding" => both(&["--lines", "--currency", "--period-start", "--period-end"]),
        "scorecard" => both(&["--result"]),
        "jet" => both(&["--transactions", "--currency", "--period-end"]),
        "mcp" => (&[], &["DIRECTORY"]),
        "rules" => (&[], &["action"]),
        "render" => both(&["--pack-dir", "--audience", "--output"]),
        "payroll" => both(&["--register"]),
        "statement" => (
            &[
                "--statement",
                "--currency",
                "--opening",
                "--closing",
                "--output",
            ],
            &["--statement", "--currency"],
        ),
        "overdue" => both(&["--invoices", "--currency", "--as-at"]),
        "prepost" => both(&[
            "--drafts",
            "--posted",
            "--currency",
            "--period-start",
            "--period-end",
        ]),
        "bas" => (
            &[
                "--ledger",
                "--source-ledger",
                "--tax-codes",
                "--payroll",
                "--bank-reconciliation",
                "--currency",
                "--period-start",
                "--period-end",
                "--basis",
            ],
            &[
                "--ledger",
                "--tax-codes",
                "--currency",
                "--period-start",
                "--period-end",
                "--basis",
            ],
        ),
        "health-check" => (
            &[
                "--contacts",
                "--transactions",
                "--trial-balance",
                "--account-classes",
                "--bank-summary",
                "--as-of",
                "--period-start",
                "--period-end",
                "--stale-days",
                "--duplicate-window-days",
                "--concentration-pct",
                "--hash-key-file",
                "--hash-key-env",
                "--audit-log",
                "--audit-key-file",
                "--audit-key-env",
                "--timestamp",
                "--entity-id",
                "--actor-id",
            ],
            &[],
        ),
        "exceptions" => (
            &[
                "--ledger",
                "--action",
                "--keyring",
                "--actor-token-env",
                "--actor-token-file",
                "--expected-version",
                "--entity-id",
                "--task-id",
                "--opaque-ref",
                "--state",
                "--assignee",
                "--reviewer",
                "--source-ref",
                "--treatment",
                "--rationale",
                "--decision-owner",
                "--requires-review",
                "--audit-log",
                "--audit-key-file",
                "--audit-key-env",
                "--timestamp",
            ],
            &["--ledger", "--action"],
        ),
        "schedule-tieout" => (
            &[
                "--schedule",
                "--trial-balance",
                "--hash-key-file",
                "--hash-key-env",
                "--audit-log",
                "--audit-key-file",
                "--audit-key-env",
                "--timestamp",
                "--entity-id",
                "--actor-id",
            ],
            &["--schedule", "--trial-balance"],
        ),
        "bank-prep" => (
            &[
                "--statement",
                "--ledger",
                "--opening-statement",
                "--closing-statement",
                "--opening-ledger",
                "--closing-ledger",
                "--hash-key-file",
                "--hash-key-env",
                "--audit-log",
                "--audit-key-file",
                "--audit-key-env",
                "--timestamp",
                "--entity-id",
                "--actor-id",
            ],
            &[
                "--statement",
                "--ledger",
                "--opening-statement",
                "--closing-statement",
                "--opening-ledger",
                "--closing-ledger",
            ],
        ),
        "clearing-tieout" => (&["--input", "--out-json", "--out-md"], &["--input"]),
        "inter-entity-tieout" => (&["--input", "--out-json", "--out-md"], &["--input"]),
        "signoff" => (
            &[
                "--action",
                "--journal",
                "--artifact",
                "--artifact-id",
                "--status",
                "--practitioner",
                "--timestamp",
                "--event-id",
                "--note",
                "--supersedes",
                "--expected-head-hash",
            ],
            &["--action", "--journal", "--artifact", "--artifact-id"],
        ),
        "entity-register" => (&["--input", "--out-json", "--out-md"], &["--input"]),
        "payment-check" => (
            &[
                "--aba",
                "--baseline",
                "--callbacks",
                "--as-of",
                "--verify-artifact",
                "--out-json",
                "--out-md",
            ],
            &["--aba", "--baseline"],
        ),
        "query-digest" => (&["--input", "--out-json", "--out-md"], &["--input"]),
        _ => return None,
    })
}
struct Arguments(BTreeMap<String, Vec<String>>);
impl Arguments {
    fn raw(&self, flag: &str) -> &str {
        self.0
            .get(flag)
            .and_then(|v| v.last())
            .map_or("", String::as_str)
    }
    fn literal(&self, flag: &str) -> Result<String> {
        PyStr::from_os_text(self.raw(flag))
            .to_utf8()
            .ok_or_else(|| format!("{flag} contains a control or formatting character."))
    }
    fn optional_literal(&self, flag: &str) -> Result<Option<String>> {
        self.0
            .contains_key(flag)
            .then(|| self.literal(flag))
            .transpose()
    }
    fn path(&self, flag: &str) -> PathBuf {
        PathBuf::from(pypath::encode_os(&pypath::display(self.raw(flag))))
    }
    fn optional_path(&self, flag: &str) -> Option<PathBuf> {
        self.0.contains_key(flag).then(|| self.path(flag))
    }
    fn paths(&self, flag: &str) -> Vec<PathBuf> {
        self.0
            .get(flag)
            .into_iter()
            .flatten()
            .map(|value| PathBuf::from(pypath::encode_os(&pypath::display(value))))
            .collect()
    }
    fn texts(&self, flag: &str) -> Result<Vec<String>> {
        self.0
            .get(flag)
            .into_iter()
            .flatten()
            .map(|value| {
                PyStr::from_os_text(value)
                    .to_utf8()
                    .ok_or_else(|| format!("{flag} contains a control or formatting character."))
            })
            .collect()
    }
    fn decimal(&self, flag: &str, default: &str) -> Decimal {
        Decimal::parse(if self.0.contains_key(flag) {
            self.raw(flag)
        } else {
            default
        })
        .expect("parser checked decimal")
    }
}
fn looks_like_option(text: &str) -> bool {
    let Some(text) = text.strip_prefix('-') else {
        return false;
    };
    if text.is_empty() {
        return false;
    }
    // CPython 3.15 argparse matches the prefix `-\.?\d`, leaving validation to the option.
    let text = text.strip_prefix('.').unwrap_or(text);
    !text
        .chars()
        .next()
        .is_some_and(|ch| pytext::decimal_value(ch as u32).is_some())
}
fn integer(value: &str) -> Option<BigInt> {
    let raw = pytext::strip(value);
    let (sign, raw) = if let Some(raw) = raw.strip_prefix('-') {
        ("-", raw)
    } else {
        ("", raw.strip_prefix('+').unwrap_or(raw))
    };
    let mut digits = String::from(sign);
    let mut previous_digit = false;
    let mut count = 0;
    for ch in raw.chars() {
        if ch == '_' && previous_digit {
            previous_digit = false;
            continue;
        }
        let digit = pytext::decimal_value(ch as u32)?;
        digits.push(char::from_digit(digit, 10).unwrap());
        previous_digit = true;
        count += 1;
    }
    (previous_digit && count <= 4300)
        .then(|| digits.parse().ok())
        .flatten()
}
fn threshold(value: &str, fraction: bool) -> Result<Decimal> {
    let result =
        Decimal::parse(value).map_err(|_| format!("not a decimal: {}", pytext::repr_os(value)))?;
    if !result.is_finite() || result < Decimal::zero() {
        return Err("must be a finite non-negative decimal".into());
    }
    if fraction && result > Decimal::parse("1").unwrap() {
        return Err("use a fraction: 0.10 means 10%".into());
    }
    Ok(result)
}
#[expect(
    clippy::too_many_lines,
    reason = "parses every option of a command in one loop"
)]
fn parse(command: &str, args: &[String]) -> Result<Option<Arguments>> {
    let (flags, required) = options(command).expect("command checked");
    let mut result = Arguments(BTreeMap::new());
    let mut unknown = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let raw = &args[i];
        i += 1;
        if raw == "--" {
            unknown.push(raw.clone());
            unknown.extend(args[i..].iter().cloned());
            break;
        }
        if ["-h", "--help"].contains(&raw.as_str()) {
            return Ok(None);
        }
        if command == "rules" && !raw.starts_with('-') {
            if result.0.contains_key("action") {
                unknown.push(raw.clone());
            } else if raw == "list" {
                result.0.insert("action".into(), vec![raw.clone()]);
            } else {
                return Err(format!(
                    "argument action: invalid choice: {} (choose from 'list')",
                    pytext::repr_os(raw)
                ));
            }
            continue;
        }
        if command == "mcp" && !raw.starts_with('-') {
            result
                .0
                .entry("DIRECTORY".into())
                .or_default()
                .push(raw.clone());
            continue;
        }
        let (flag, assigned) = raw
            .split_once('=')
            .map_or((raw.as_str(), None), |(key, value)| (key, Some(value)));
        let flag = if command == "queue" && flag == "--s" {
            "--status"
        } else if flags.contains(&flag) {
            flag
        } else {
            let matches: Vec<_> = if flag.starts_with("--") {
                flags
                    .iter()
                    .copied()
                    .chain(std::iter::once("--help"))
                    .filter(|candidate| candidate.starts_with(flag))
                    .collect()
            } else {
                vec![]
            };
            if matches.len() > 1 {
                return Err(format!(
                    "ambiguous option: {flag} could match {}",
                    matches.join(", ")
                ));
            }
            if let Some(flag) = matches.first() {
                *flag
            } else {
                unknown.push(raw.clone());
                continue;
            }
        };
        if [
            "--help",
            "--decisions-escaped",
            "--summary",
            "--requires-review",
        ]
        .contains(&flag)
        {
            if let Some(value) = assigned {
                return Err(format!(
                    "argument {}: ignored explicit argument {}",
                    if flag == "--help" { "-h/--help" } else { flag },
                    pytext::repr_os(value)
                ));
            }
            if flag == "--help" {
                return Ok(None);
            }
            result.0.insert(flag.into(), vec!["true".into()]);
            continue;
        }
        let value = if let Some(value) = assigned {
            value.to_owned()
        } else {
            let value = args
                .get(i)
                .ok_or_else(|| format!("argument {flag}: expected one argument"))?;
            if looks_like_option(value) {
                return Err(format!("argument {flag}: expected one argument"));
            }
            i += 1;
            value.clone()
        };
        let choices: &[&str] = match flag {
            "--kind" => &schedules::KINDS,
            "--status" if command == "queue" => &["PASS", "REVIEW", "BLOCKED"],
            "--audience" => &render::AUDIENCES,
            _ => &[],
        };
        if !choices.is_empty() && !choices.contains(&value.as_str()) {
            return Err(format!(
                "argument {flag}: invalid choice: {} (choose from {})",
                pytext::repr_os(&value),
                choices
                    .iter()
                    .map(|value| pytext::repr(value))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if [
            "--absolute-threshold",
            "--percentage-threshold",
            "--reconciliation-tolerance",
            "--gst-absolute-tolerance",
            "--gst-percentage-tolerance",
        ]
        .contains(&flag)
        {
            threshold(
                &value,
                ["--percentage-threshold", "--gst-percentage-tolerance"].contains(&flag),
            )
            .map_err(|error| format!("argument {flag}: {error}"))?;
        }
        if flag == "--top" && integer(&value).is_none() {
            return Err(format!(
                "argument --top: invalid int value: {}",
                pytext::repr_os(&value)
            ));
        }
        if [
            "--calculation-evidence",
            "--require-calculation",
            "--require-control",
            "--result",
            "--sample",
            "--seed",
        ]
        .contains(&flag)
            || (command == "queue" && flag == "--pack-dir")
            || (command == "query-digest" && flag == "--input")
        {
            result.0.entry(flag.into()).or_default().push(value);
        } else {
            result.0.insert(flag.into(), vec![value]);
        }
    }
    let missing: Vec<_> = required
        .iter()
        .filter(|flag| !result.0.contains_key(**flag))
        .copied()
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the following arguments are required: {}",
            missing.join(", ")
        ));
    }
    if !unknown.is_empty() {
        return Err(format!("unrecognized arguments: {}", unknown.join(" ")));
    }
    Ok(Some(result))
}

fn sample_options(args: &Arguments) -> Result<Option<SampleRequest>> {
    let (Some(samples), Some(seeds)) = (args.0.get("--sample"), args.0.get("--seed")) else {
        if args.0.contains_key("--sample") || args.0.contains_key("--seed") {
            return Err("--sample and --seed must be supplied together.".into());
        }
        return Ok(None);
    };
    if samples.len() > 1 {
        return Err("--sample must not be repeated.".into());
    }
    if seeds.len() > 1 {
        return Err("--seed must not be repeated.".into());
    }
    let requested = samples[0]
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| samples[0].parse::<i64>().ok())
        .flatten()
        .filter(|&n| n > 0)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| {
            format!(
                "--sample must be a positive integer up to {}, got {}.",
                i64::MAX,
                pytext::repr_os(&samples[0])
            )
        })?;
    let seed = args.literal("--seed")?;
    SampleRequest::new(requested, seed).map(Some)
}

#[expect(
    clippy::too_many_lines,
    reason = "runs review or workbench with its error paths"
)]
fn review(command: &str, args: &Arguments) -> i32 {
    let output = args.path("--output");
    let checked = || -> Result<()> {
        publication::require_output_outside_repository(&output)?;
        // The output itself resolved above, and a pack file name adds no NUL.
        let destinations: Vec<_> = report::PACK_FILE_NAMES
            .iter()
            .map(|name| {
                pypath::resolve(&output.join(name), false)
                    .expect("a resolved output joined with a pack file name resolves")
            })
            .collect();
        let mut sources: Vec<_> = [
            "--current",
            "--prior",
            "--mapping",
            "--mapping-policy",
            "--balance-policy",
            "--subledger",
            "--gst-mapping",
            "--gst-settlements",
            "--review-note",
            "--equity-schedule",
            "--contacts",
        ]
        .into_iter()
        .filter_map(|flag| args.optional_path(flag).map(|path| (flag, path)))
        .collect();
        sources.extend(
            args.paths("--calculation-evidence")
                .into_iter()
                .map(|path| ("--calculation-evidence", path)),
        );
        for (flag, source) in sources {
            let unusable = format!(
                "cannot resolve {flag} {}: path is unusable",
                pypath::text(&source)
            );
            let resolved = pypath::resolve(&source, false).map_err(|_| unusable)?;
            if destinations
                .iter()
                .any(|path| pypath::same_path(path, &resolved))
            {
                return Err(format!(
                    "{flag} {} is inside --output and shares a generated pack file name; the run would destroy it.",
                    pypath::text(&source)
                ));
            }
        }
        Ok(())
    };
    if let Err(error) = checked() {
        crate::errln!("close-control: output error: {error}");
        return 1;
    }
    let input = || -> Result<_> {
        let mut config = engine::ReviewConfig::new(args.path("--current"), args.path("--prior"));
        config.mapping_path = args.optional_path("--mapping");
        config.mapping_policy_path = args.optional_path("--mapping-policy");
        config.balance_policy_path = args.optional_path("--balance-policy");
        config.subledger_path = args.optional_path("--subledger");
        config.gst_mapping_path = args.optional_path("--gst-mapping");
        config.gst_settlements_path = args.optional_path("--gst-settlements");
        config.acknowledgement_path = args.optional_path("--review-note");
        config.equity_schedule_path = args.optional_path("--equity-schedule");
        config.contacts_path = args.optional_path("--contacts");
        config.equity_currency = args.optional_literal("--equity-currency")?;
        config.equity_currency_evidence = args.optional_literal("--equity-currency-evidence")?;
        config.calculation_evidence_paths = args.paths("--calculation-evidence");
        config.required_calculations = args.texts("--require-calculation")?;
        config.required_controls = args.texts("--require-control")?;
        config.absolute_threshold = args.decimal("--absolute-threshold", "1000");
        config.percentage_threshold = args.decimal("--percentage-threshold", "0.10");
        config.reconciliation_tolerance = args.decimal("--reconciliation-tolerance", "0.01");
        config.gst_absolute_tolerance = args.decimal("--gst-absolute-tolerance", "1.00");
        config.gst_percentage_tolerance = args.decimal("--gst-percentage-tolerance", "0.01");
        let sample = sample_options(args)?;
        if let Some(sample) = sample.as_ref() {
            engine::review_close_with_sample(&config, sample)
        } else {
            engine::review_close(&config)
        }
    };
    let mut pack = match input() {
        Ok(pack) => pack,
        Err(error) => {
            crate::errln!("close-control: input error: {error}");
            return 1;
        }
    };
    #[cfg(feature = "probe")]
    let record = !crate::probe::OMIT_PRODUCER.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "probe"))]
    let record = true;
    if record {
        pack.producer = Some(report::producer());
    }
    let outputs = match publication::write_review_pack(&pack, &output) {
        Ok(outputs) => outputs,
        Err(error) => {
            crate::errln!("close-control: output error: {error}");
            return 1;
        }
    };
    let prefix = if command == "workbench" {
        "close-control workbench"
    } else {
        "close-control"
    };
    let count = pack
        .client_queries()
        .expect("published query register validated")
        .len();
    crate::outln!(
        "{prefix}: {}; {} exception(s); {count} client query(ies) drafted",
        pack.status.as_str(),
        pack.exceptions.len()
    );
    if pack.status == Status::Pass && pack.exceptions.is_empty() {
        crate::outln!("{prefix}: Nothing interesting happens.");
    }
    for run in &pack.required_controls {
        crate::outln!(
            "{prefix}: required control {}: {}",
            run.control.as_str(),
            run.state.as_str()
        );
    }
    for (name, path) in ["json", "summary", "exceptions", "client_queries"]
        .iter()
        .zip(outputs)
    {
        crate::outln!("  {name}: {}", pypath::text(&path));
    }
    if command == "workbench" {
        crate::outln!(
            "Review close-summary.md, exceptions.csv, client-queries.csv, and close-review-pack.json."
        );
        crate::outln!(
            "This pack records review evidence only; it does not approve or close a period."
        );
        crate::outln!(
            "client-queries.csv holds draft questions; nothing has been sent to a client."
        );
    }
    if pack.status == Status::Pass { 0 } else { 2 }
}
/// The fabricated inputs `demo` writes, embedded from `examples/`, under the
/// names and with the settings `just demo` uses.
const DEMO_INPUTS: [(&str, &str, &[u8]); 5] = [
    (
        "--current",
        "current_trial_balance.csv",
        include_bytes!("../examples/current_trial_balance.csv"),
    ),
    (
        "--prior",
        "prior_trial_balance.csv",
        include_bytes!("../examples/prior_trial_balance.csv"),
    ),
    (
        "--mapping",
        "account_mapping.csv",
        include_bytes!("../examples/account_mapping.csv"),
    ),
    (
        "--subledger",
        "subledger_balances.csv",
        include_bytes!("../examples/subledger_balances.csv"),
    ),
    (
        "--review-note",
        "review_note.json",
        include_bytes!("../examples/review_note.json"),
    ),
];
const DEMO_SETTINGS: [(&str, &str); 3] = [
    ("--absolute-threshold", "10000"),
    ("--percentage-threshold", "0.10"),
    ("--reconciliation-tolerance", "0.01"),
];

/// Write the fabricated inputs into a new `OUTPUT/inputs`, each as a new file,
/// with their flags. Anything already at those paths, such as a symbolic link
/// put there after the emptiness check, is refused, so no existing file is
/// written through.
fn write_demo_inputs(output: &Path) -> Result<Vec<(&'static str, PathBuf)>> {
    let inputs = output.join("inputs");
    std::fs::create_dir_all(output)
        .and_then(|()| std::fs::create_dir(&inputs))
        .map_err(|error| format!("cannot create {}: {error}", pypath::text(&inputs)))?;
    let mut written = Vec::new();
    for (flag, name, bytes) in DEMO_INPUTS {
        let path = inputs.join(name);
        let created = std::fs::File::create_new(&path);
        #[cfg(test)]
        let created = crate::faults::check("demo_input", &path).and(created);
        created
            .and_then(|mut file| std::io::Write::write_all(&mut file, bytes))
            .map_err(|error| format!("cannot write {}: {error}", pypath::text(&path)))?;
        written.push((flag, path));
    }
    Ok(written)
}

/// Write the fabricated inputs to `OUTPUT/inputs` and review them into
/// `OUTPUT/pack`, as `review` would. `OUTPUT` must be new or empty, and
/// outside any checkout.
fn demo(args: &Arguments) -> i32 {
    let prepare = || -> Result<Arguments> {
        let output = publication::require_output_outside_repository(&args.path("--output"))?;
        let not_empty = std::fs::read_dir(&output).map(|mut entries| entries.next().is_some());
        if not_empty.unwrap_or(output.exists()) {
            return Err(format!(
                "{} is not an empty directory; use a new or empty one, so the demo cannot overwrite anything.",
                pypath::text(&output)
            ));
        }
        let raw = |path: &Path| vec![pypath::decode_os(path.as_os_str())];
        let mut options = BTreeMap::new();
        for (flag, path) in write_demo_inputs(&output)? {
            options.insert(flag.to_owned(), raw(&path));
        }
        for (flag, value) in DEMO_SETTINGS {
            options.insert(flag.to_owned(), vec![value.to_owned()]);
        }
        options.insert("--output".to_owned(), raw(&output.join("pack")));
        Ok(Arguments(options))
    };
    match prepare() {
        Ok(review_args) => review("review", &review_args),
        Err(error) => {
            crate::errln!("close-control demo: {error}");
            1
        }
    }
}
/// Serve the read-only commands over stdio until the client closes it.
fn serve_mcp(args: &Arguments) -> i32 {
    let result = match args.paths("DIRECTORY").as_slice() {
        [directory] => crate::beneath::Root::open(directory),
        _ => Err("give exactly one DIRECTORY.".into()),
    }
    .and_then(|root| {
        mcp::serve(
            std::io::stdin().lock(),
            &mut std::io::stdout().lock(),
            &root,
        )
        .map_err(|error| format!("stdio failed: {error}"))
    });
    match result {
        Ok(()) => 0,
        Err(error) => {
            crate::errln!("close-control mcp: {error}");
            1
        }
    }
}
fn run_with_result(command: &str, f: impl FnOnce() -> Result<i32>) -> i32 {
    match f() {
        Ok(code) => code,
        Err(error) => {
            crate::errln!("close-control {command}: {error}");
            1
        }
    }
}

fn load_optional_hmac_key(
    args: &Arguments,
    file_flag: &str,
    env_flag: &str,
) -> Result<Option<Vec<u8>>> {
    if let Some(p) = args.optional_path(file_flag) {
        let raw =
            std::fs::read_to_string(&p).map_err(|e| format!("cannot read {file_flag}: {e}"))?;
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.len() < 16 {
            return Err(format!("{file_flag} key must be at least 16 bytes"));
        }
        return Ok(Some(trimmed.as_bytes().to_vec()));
    }
    if let Some(var) = args.0.get(env_flag).and_then(|v| v.last()) {
        let val = std::env::var(var).map_err(|_| format!("{env_flag} '{var}' is not set"))?;
        if val.len() < 16 {
            return Err(format!("{env_flag} key must be at least 16 bytes"));
        }
        return Ok(Some(val.into_bytes()));
    }
    Ok(None)
}

fn load_audit_key(args: &Arguments, fallback: Option<&[u8]>) -> Result<Vec<u8>> {
    if let Some(k) = load_optional_hmac_key(args, "--audit-key-file", "--audit-key-env")? {
        return Ok(k);
    }
    fallback
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "--audit-log requires --audit-key-file, --audit-key-env or --keyring".into())
}

fn resolve_timestamp(args: &Arguments) -> Result<String> {
    if let Some(ts) = args.0.get("--timestamp").and_then(|v| v.last()) {
        audit_log::validate_timestamp(ts)?;
        Ok(ts.clone())
    } else {
        Ok(audit_log::utc_now())
    }
}

fn audit_actor<'a>(args: &'a Arguments, known: Option<&'a str>) -> Result<&'a str> {
    known
        .or_else(|| {
            args.0
                .get("--actor-id")
                .and_then(|v| v.last())
                .map(String::as_str)
        })
        .ok_or_else(|| "--audit-log requires --actor-id or an authenticated principal".into())
}

/// Refuses a change that `--audit-log` could not record, before it is made.
fn check_audit(args: &Arguments, key_fallback: Option<&[u8]>, actor: Option<&str>) -> Result<()> {
    let Some(path) = args.optional_path("--audit-log") else {
        return Ok(());
    };
    load_audit_key(args, key_fallback)
        .and_then(|_| resolve_timestamp(args))
        .and_then(|_| audit_actor(args, actor))
        .and_then(|_| audit_log::open(&path))
        .map(drop)
        .map_err(|e| format!("nothing was changed and the audit log was not written: {e}"))
}

fn maybe_audit_bound(
    args: &Arguments,
    key_fallback: Option<&[u8]>,
    entity_override: Option<&str>,
    actor_override: Option<&str>,
    action: &str,
    record_ids: &[String],
    outcome: &str,
) -> Result<()> {
    let Some(path) = args.optional_path("--audit-log") else {
        return Ok(());
    };
    let key = load_audit_key(args, key_fallback)?;
    let ts = resolve_timestamp(args)?;
    let entity = entity_override
        .or_else(|| {
            args.0
                .get("--entity-id")
                .and_then(|v| v.last())
                .map(String::as_str)
        })
        .ok_or("--audit-log requires --entity-id")?;
    let actor = audit_actor(args, actor_override)?;
    let event = audit_log::AuditEvent {
        timestamp: &ts,
        actor_hash: &audit_log::pseudonymise_principal(&key, actor),
        opaque_entity_id: entity,
        action,
        opaque_record_ids: record_ids,
        outcome,
    };
    audit_log::append_event(&path, &event)
}

fn maybe_audit(args: &Arguments, action: &str, record_ids: &[String], outcome: &str) -> Result<()> {
    maybe_audit_bound(args, None, None, None, action, record_ids, outcome)
}

fn opt_i32(args: &Arguments, flag: &str, default: i32) -> Result<i32> {
    match args.0.get(flag).and_then(|v| v.last()) {
        Some(raw) => raw
            .parse::<i32>()
            .map_err(|_| format!("invalid integer for {flag}")),
        None => Ok(default),
    }
}

fn run_health_check(args: &Arguments) -> Result<i32> {
    let contacts = args.optional_path("--contacts");
    let transactions = args.optional_path("--transactions");
    let trial_balance = args.optional_path("--trial-balance");
    let account_classes = args.optional_path("--account-classes");
    let bank_summary = args.optional_path("--bank-summary");
    let parse_opt_date = |flag: &str| -> Result<Option<isodate::Date>> {
        match args.0.get(flag).and_then(|v| v.last()) {
            Some(raw) => {
                Ok(Some(isodate::date_fromisoformat(raw).ok_or_else(|| {
                    format!("invalid {flag} date; expected YYYY-MM-DD")
                })?))
            }
            None => Ok(None),
        }
    };
    let as_of = parse_opt_date("--as-of")?;
    let period_start = parse_opt_date("--period-start")?;
    let period_end = parse_opt_date("--period-end")?;
    let hash_key = load_optional_hmac_key(args, "--hash-key-file", "--hash-key-env")?;
    let config = health_check::HealthCheckConfig {
        contacts: contacts.as_deref(),
        transactions: transactions.as_deref(),
        trial_balance: trial_balance.as_deref(),
        account_classes: account_classes.as_deref(),
        bank_summary: bank_summary.as_deref(),
        as_of,
        period_start,
        period_end,
        stale_days: opt_i32(args, "--stale-days", 30)?,
        duplicate_window_days: opt_i32(args, "--duplicate-window-days", 7)?,
        concentration_pct: i128::from(opt_i32(args, "--concentration-pct", 30)?),
        hash_key: hash_key.as_deref(),
    };
    let value = health_check::run(&config)?;
    let refs: Vec<String> = value
        .at("findings")
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.at("opaque_ref").as_pystr().and_then(|s| s.to_utf8()))
        .collect();
    let outcome = if value.at("status").is_str("PASS") {
        "pass"
    } else {
        "review"
    };
    maybe_audit(args, "health_check", &refs, outcome)?;
    crate::outln!("{}", pyjson::dumps(&value, true));
    Ok(status_exit(&value))
}

fn req_opt<'a>(args: &'a Arguments, flag: &str) -> Result<&'a str> {
    args.0
        .get(flag)
        .and_then(|v| v.last())
        .map(String::as_str)
        .ok_or_else(|| format!("missing required option {flag}"))
}

fn actor_token(args: &Arguments) -> Result<String> {
    exceptions::load_actor_token(
        args.0
            .get("--actor-token-env")
            .and_then(|v| v.last())
            .map(String::as_str),
        args.optional_path("--actor-token-file").as_deref(),
    )
}

fn run_exceptions_mutate(
    ledger_path: &Path,
    action: &str,
    args: &Arguments,
    keyring: &exceptions::PrincipalKeyring,
) -> Result<(exceptions::ExceptionLedger, String, Vec<String>)> {
    let opt = |f: &str| args.0.get(f).and_then(|v| v.last()).map(String::as_str);
    let token = actor_token(args)?;
    let expected: u64 = req_opt(args, "--expected-version")?
        .parse()
        .map_err(|_| "invalid --expected-version")?;
    let actor = keyring.authenticate(&token)?;
    let task_id = req_opt(args, "--task-id")?.to_string();
    let ledger = match action {
        "create" => exceptions::create_task(
            ledger_path,
            keyring,
            &token,
            expected,
            &exceptions::NewTask {
                task_id: &task_id,
                opaque_ref: req_opt(args, "--opaque-ref")?,
                assignee_principal: req_opt(args, "--assignee")?,
                reviewer_principal: opt("--reviewer"),
                source_ref: req_opt(args, "--source-ref")?,
                proposed_treatment: opt("--treatment").unwrap_or(""),
                rationale: opt("--rationale").unwrap_or(""),
                decision_owner: req_opt(args, "--decision-owner")?,
                requires_review: args.0.contains_key("--requires-review"),
            },
        )?,
        "transition" => exceptions::transition_task(
            ledger_path,
            keyring,
            &token,
            expected,
            &task_id,
            exceptions::TaskState::parse(req_opt(args, "--state")?)?,
        )?,
        _ => {
            let ts = resolve_timestamp(args)?;
            exceptions::approve_task(ledger_path, keyring, &token, expected, &task_id, &ts)?
        }
    };
    let opaque = ledger
        .tasks
        .iter()
        .find(|t| t.task_id == task_id)
        .unwrap()
        .opaque_ref
        .clone();
    Ok((ledger, actor, vec![task_id, opaque]))
}

fn verify_exceptions_doc(
    ledger: &exceptions::ExceptionLedger,
    keyring: &exceptions::PrincipalKeyring,
) -> (Json, i32) {
    let violations = exceptions::verify_signoff(ledger, keyring);
    let code = if violations.is_empty() { 0 } else { 2 };
    let doc = Json::object([
        (
            "status",
            Json::str(if code == 0 { "READY" } else { "BLOCKED" }),
        ),
        ("violations_count", Json::int(violations.len() as i64)),
        (
            "violations",
            Json::Array(
                violations
                    .iter()
                    .map(|v| {
                        Json::object([
                            ("code", Json::str(v.code)),
                            ("task_id", Json::str(&v.task_id)),
                            ("message", Json::str(&v.message)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    (doc, code)
}

/// `err`, once the audit log holds the refusal or the error says why it does not.
fn refuse_exceptions(
    ledger_path: &Path,
    args: &Arguments,
    key: Option<&[u8]>,
    actor: Option<&str>,
    audit_action: &str,
    err: String,
) -> String {
    let ent = exceptions::ExceptionLedger::load(ledger_path)
        .ok()
        .map(|l| l.entity_id);
    match maybe_audit_bound(
        args,
        key,
        ent.as_deref(),
        actor,
        audit_action,
        &[],
        "refused",
    ) {
        Ok(()) => err,
        Err(audit) => format!("{err}; the audit log was not written: {audit}"),
    }
}

fn run_exceptions_write(ledger_path: &Path, action: &str, args: &Arguments) -> Result<i32> {
    let audit_action = format!("exceptions_{action}");
    let keyring = exceptions::PrincipalKeyring::load(&args.path("--keyring")).map_err(|err| {
        let actor = Some("unauthenticated");
        refuse_exceptions(ledger_path, args, None, actor, &audit_action, err)
    })?;
    check_audit(args, Some(keyring.hmac_key()), Some("unauthenticated"))?;
    match run_exceptions_mutate(ledger_path, action, args, &keyring) {
        Ok((ledger, actor, rec_ids)) => {
            maybe_audit_bound(
                args,
                Some(keyring.hmac_key()),
                Some(&ledger.entity_id),
                Some(&actor),
                &audit_action,
                &rec_ids,
                "ok",
            )?;
            crate::outln!("{}", pyjson::dumps(&ledger.to_json(), true));
            Ok(0)
        }
        Err(err) => {
            let actor = actor_token(args)
                .and_then(|token| keyring.authenticate(&token))
                .unwrap_or_else(|_| "unauthenticated".into());
            Err(refuse_exceptions(
                ledger_path,
                args,
                Some(keyring.hmac_key()),
                Some(&actor),
                &audit_action,
                err,
            ))
        }
    }
}

fn init_exceptions(ledger_path: &Path, args: &Arguments, audit_action: &str) -> Result<i32> {
    // A ledger that exists is refused below, and that refusal is logged.
    if !ledger_path.exists() {
        check_audit(args, None, None)?;
    }
    let ledger = req_opt(args, "--entity-id")
        .and_then(|entity| exceptions::init_ledger(ledger_path, entity))
        .map_err(|err| {
            refuse_exceptions(
                ledger_path,
                args,
                None,
                Some("unauthenticated"),
                audit_action,
                err,
            )
        })?;
    maybe_audit_bound(
        args,
        None,
        Some(&ledger.entity_id),
        None,
        audit_action,
        &[],
        "ok",
    )?;
    crate::outln!("{}", pyjson::dumps(&ledger.to_json(), true));
    Ok(0)
}

fn run_exceptions(args: &Arguments) -> Result<i32> {
    let ledger_path = args.path("--ledger");
    let action = req_opt(args, "--action")?;
    let audit_action = format!("exceptions_{action}");
    match action {
        "init" => init_exceptions(&ledger_path, args, &audit_action),
        "verify" => {
            let keyring = exceptions::PrincipalKeyring::load(&args.path("--keyring"))?;
            let ledger = exceptions::ExceptionLedger::load(&ledger_path)?;
            let (doc, code) = verify_exceptions_doc(&ledger, &keyring);
            let outcome = if code == 0 { "ready" } else { "blocked" };
            maybe_audit_bound(
                args,
                Some(keyring.hmac_key()),
                Some(&ledger.entity_id),
                Some("verifier"),
                &audit_action,
                &[],
                outcome,
            )?;
            crate::outln!("{}", pyjson::dumps(&doc, true));
            Ok(code)
        }
        "create" | "transition" | "approve" => run_exceptions_write(&ledger_path, action, args),
        _ => Err(format!("unsupported exceptions action '{action}'")),
    }
}

fn run_schedule_tieout(args: &Arguments) -> Result<i32> {
    let hash_key = load_optional_hmac_key(args, "--hash-key-file", "--hash-key-env")?;
    let value = close_schedules::schedule_tieout(
        &args.path("--schedule"),
        &args.path("--trial-balance"),
        hash_key.as_deref(),
    )?;
    let outcome = if value.at("status").is_str("PASS") {
        "pass"
    } else {
        "review"
    };
    maybe_audit(args, "schedule_tieout", &[], outcome)?;
    crate::outln!("{}", pyjson::dumps(&value, true));
    Ok(status_exit(&value))
}

fn run_bank_prep(args: &Arguments) -> Result<i32> {
    let hash_key = load_optional_hmac_key(args, "--hash-key-file", "--hash-key-env")?;
    let cents = |flag: &str| health_check::parse_cents_strict(req_opt(args, flag)?, flag);
    let value = close_schedules::bank_prep(&close_schedules::BankPrepInput {
        statement_path: &args.path("--statement"),
        ledger_path: &args.path("--ledger"),
        opening_statement_cents: cents("--opening-statement")?,
        closing_statement_cents: cents("--closing-statement")?,
        opening_ledger_cents: cents("--opening-ledger")?,
        closing_ledger_cents: cents("--closing-ledger")?,
        hash_key: hash_key.as_deref(),
    })?;
    let outcome = if value.at("status").is_str("PASS") {
        "pass"
    } else if value.at("status").is_str("REVIEW") {
        "review"
    } else {
        "blocked"
    };
    maybe_audit(args, "bank_prep", &[], outcome)?;
    crate::outln!("{}", pyjson::dumps(&value, true));
    Ok(status_exit(&value))
}

fn run_clearing_tieout(args: &Arguments) -> Result<i32> {
    let out_json = args.optional_path("--out-json");
    let out_md = args.optional_path("--out-md");
    let output = crate::clearing_tieout::run_file(
        &args.path("--input"),
        out_json.as_deref(),
        out_md.as_deref(),
    )?;
    crate::outln!("{}", pyjson::dumps(&output.json, true));
    Ok(status_exit(&output.json))
}

fn run_inter_entity_tieout(args: &Arguments) -> Result<i32> {
    let out_json = args.optional_path("--out-json");
    let out_md = args.optional_path("--out-md");
    let output = crate::inter_entity_tieout::run_file(
        &args.path("--input"),
        out_json.as_deref(),
        out_md.as_deref(),
    )?;
    crate::outln!("{}", pyjson::dumps(&output.json, true));
    Ok(status_exit(&output.json))
}

fn run_signoff(args: &Arguments) -> Result<i32> {
    let action = args.raw("--action");
    let journal = args.path("--journal");
    let artifact = args.path("--artifact");
    let artifact_id = args.raw("--artifact-id");
    match action {
        "record" => {
            if args.optional_literal("--expected-head-hash")?.is_some() {
                return Err("--expected-head-hash is only supported with --action verify".into());
            }
            let status = crate::signoff::SignoffStatus::parse(args.raw("--status"))?;
            let note = args.optional_literal("--note")?;
            let supersedes = args.optional_literal("--supersedes")?;
            let out = crate::signoff::record_event(&crate::signoff::RecordRequest {
                journal: &journal,
                artifact: &artifact,
                artifact_id,
                event_id: args.raw("--event-id"),
                status,
                practitioner: args.raw("--practitioner"),
                timestamp: args.raw("--timestamp"),
                note: note.as_deref(),
                supersedes_event_id: supersedes.as_deref(),
            })?;
            crate::outln!("{}", pyjson::pretty(&out));
            Ok(0)
        }
        "verify" => {
            let expected = args.optional_literal("--expected-head-hash")?;
            let (out, valid) = crate::signoff::verify_journal(
                &journal,
                &artifact,
                artifact_id,
                expected.as_deref(),
            )?;
            crate::outln!("{}", pyjson::pretty(&out));
            Ok(if valid { 0 } else { 2 })
        }
        _ => Err("--action must be 'record' or 'verify'".into()),
    }
}

fn run_entity_register(args: &Arguments) -> Result<i32> {
    let out_json = args.optional_path("--out-json");
    let out_md = args.optional_path("--out-md");
    let output = crate::entity_register::run_file(
        &args.path("--input"),
        out_json.as_deref(),
        out_md.as_deref(),
    )?;
    crate::outln!("{}", pyjson::dumps(&output.json, true));
    Ok(status_exit(&output.json))
}

fn run_payment_check(args: &Arguments) -> Result<i32> {
    let callbacks = args.optional_path("--callbacks");
    let out_json = args.optional_path("--out-json");
    let out_md = args.optional_path("--out-md");
    let as_of = args.optional_literal("--as-of")?;
    let verify_artifact = args.optional_path("--verify-artifact");
    let aba_path = args.path("--aba");
    let baseline_path = args.path("--baseline");
    let cfg = crate::payment_check::RunConfig {
        aba_path: &aba_path,
        baseline_path: &baseline_path,
        callbacks_path: callbacks.as_deref(),
        out_json: out_json.as_deref(),
        out_md: out_md.as_deref(),
        as_of: as_of.as_deref(),
        verify_artifact: verify_artifact.as_deref(),
    };
    let output = crate::payment_check::run_file(&cfg)?;
    crate::outln!("{}", pyjson::dumps(&output.json, true));
    Ok(status_exit(&output.json))
}

fn run_query_digest(args: &Arguments) -> Result<i32> {
    let inputs = args.paths("--input");
    let out_json = args.optional_path("--out-json");
    let out_md = args.optional_path("--out-md");
    let output = crate::query_digest::run_files(&inputs, out_json.as_deref(), out_md.as_deref())?;
    crate::outln!("{}", pyjson::dumps(&output.json, true));
    Ok(status_exit(&output.json))
}

#[expect(clippy::too_many_lines, reason = "dispatches every other command")]
fn run(command: &str, args: &Arguments) -> i32 {
    if ["review", "workbench"].contains(&command) {
        return review(command, args);
    }
    if command == "demo" {
        return demo(args);
    }
    if command == "mcp" {
        return serve_mcp(args);
    }
    if command == "health-check" {
        return run_with_result(command, || run_health_check(args));
    }
    if command == "exceptions" {
        return run_with_result(command, || run_exceptions(args));
    }
    if command == "schedule-tieout" {
        return run_with_result(command, || run_schedule_tieout(args));
    }
    if command == "bank-prep" {
        return run_with_result(command, || run_bank_prep(args));
    }
    if command == "clearing-tieout" {
        return run_with_result(command, || run_clearing_tieout(args));
    }
    if command == "inter-entity-tieout" {
        return run_with_result(command, || run_inter_entity_tieout(args));
    }
    if command == "signoff" {
        return run_with_result(command, || run_signoff(args));
    }
    if command == "entity-register" {
        return run_with_result(command, || run_entity_register(args));
    }
    if command == "payment-check" {
        return run_with_result(command, || run_payment_check(args));
    }
    if command == "query-digest" {
        return run_with_result(command, || run_query_digest(args));
    }
    if command == "rules" {
        stdio::out_literal(&crate::rules::render());
        return 0;
    }
    let result = || -> Result<i32> {
        match command {
            "view" => {
                let (sheet, _) = viewer::render_review_sheet(&args.path("--pack-dir"))?;
                stdio::out(&(sheet + "\n"));
                crate::outln!(
                    "close-control view: display is a review aid; it does not approve a close or change any computed status."
                );
                Ok(0)
            }
            "render" => {
                let audience = args.raw("--audience");
                let (path, stamp) =
                    render::render(&args.path("--pack-dir"), audience, &args.path("--output"))?;
                crate::outln!(
                    "close-control render: wrote the {audience} copy, stamped {stamp}, to {}. FINAL records a PASS status only; it does not approve a close.",
                    pypath::text(&path)
                );
                Ok(0)
            }
            "queue" => {
                let option = |flag| {
                    args.0
                        .contains_key(flag)
                        .then(|| PyStr::from_os_text(args.raw(flag)))
                };
                let filters = queue::Filters {
                    period: option("--period"),
                    status: option("--status"),
                    reviewer: option("--reviewer"),
                    summary: args.0.contains_key("--summary"),
                };
                stdio::out_literal(
                    &(queue::render_review_queue(&args.paths("--pack-dir"), &filters)? + "\n"),
                );
                Ok(0)
            }
            "compare" => {
                let config = comparison::CompareConfig {
                    previous_pack: args.path("--previous-pack"),
                    current_pack: args.path("--current-pack"),
                    previous_tb: args.path("--previous-tb"),
                    current_tb: args.path("--current-tb"),
                    responses: args.optional_path("--responses"),
                };
                stdio::out_literal(&(pyjson::pretty(&comparison::compare_packs(&config)?) + "\n"));
                Ok(0)
            }
            "classify" | "schedule" | "jet" | "duplicates" | "fixed-assets" | "coding"
            | "scorecard" | "payroll" | "statement" | "bas" | "prepost" | "overdue" => {
                let value = match command {
                    "classify" => classification::classify(
                        &args.path("--original-transactions"),
                        &args.path("--current-transactions"),
                        &args.path("--coding-evidence"),
                        &args.literal("--currency")?,
                    )?,
                    "jet" => journal_entries::journal_entry_tests(
                        &args.path("--transactions"),
                        &args.literal("--currency")?,
                        &args.literal("--period-end")?,
                    )?,
                    "duplicates" => duplicates::duplicate_documents(
                        &args.path("--documents"),
                        &args.literal("--currency")?,
                        &args.literal("--period-start")?,
                        &args.literal("--period-end")?,
                    )?,
                    "payroll" => payroll::payroll_reperformance(&args.path("--register"))?,
                    "statement" => statement::statement_tie_out(
                        &args.path("--statement"),
                        args.raw("--currency"),
                        args.optional_literal("--opening")?.as_deref(),
                        args.optional_literal("--closing")?.as_deref(),
                        args.optional_path("--output").as_deref(),
                    )?,
                    "fixed-assets" => fixed_assets::fixed_assets(
                        &args.path("--register"),
                        &args.path("--trial-balance"),
                        &args.literal("--currency")?,
                    )?,
                    "scorecard" => scorecard::scorecard(&args.paths("--result"))?,
                    "overdue" => overdue::overdue_against_history(
                        &args.path("--invoices"),
                        &args.literal("--currency")?,
                        &args.literal("--as-at")?,
                    )?,
                    "prepost" => prepost::prepost_review(
                        &args.path("--drafts"),
                        &args.path("--posted"),
                        &args.literal("--currency")?,
                        &args.literal("--period-start")?,
                        &args.literal("--period-end")?,
                    )?,
                    "bas" => bas::bas_workpaper(&bas::BasConfig {
                        ledger: &args.path("--ledger"),
                        source_ledger: args.optional_path("--source-ledger").as_deref(),
                        tax_codes: &args.path("--tax-codes"),
                        payroll: args.optional_path("--payroll").as_deref(),
                        bank_reconciliation: args.optional_path("--bank-reconciliation").as_deref(),
                        currency: &args.literal("--currency")?,
                        period_start: &args.literal("--period-start")?,
                        period_end: &args.literal("--period-end")?,
                        basis: args.raw("--basis"),
                    })?,
                    "coding" => coding::coding_review(
                        &args.path("--lines"),
                        &args.literal("--currency")?,
                        &args.literal("--period-start")?,
                        &args.literal("--period-end")?,
                    )?,
                    _ => schedules::review_schedule(&args.path("--input"), args.raw("--kind"))?,
                };
                stdio::out_literal(&(pyjson::pretty(&value) + "\n"));
                Ok(status_exit(&value))
            }
            "reconcile" => {
                let destination = publication::require_new_output(&args.path("--output"))?;
                let identity = |flag, field| {
                    loader::json_input_text(
                        &Json::Str(PyStr::from_os_text(args.raw(flag))),
                        field,
                        0,
                        Path::new("configuration"),
                        false,
                    )
                };
                let config = reconciliation::ReconcileConfig {
                    transactions: args.path("--transactions"),
                    tenant: identity("--tenant", "Tenant")?,
                    account_id: identity("--account-id", "AccountID")?,
                    currency: identity("--currency", "Currency")?,
                    period_start: args.literal("--period-start")?,
                    period_end: args.literal("--period-end")?,
                    opening_balance: args.literal("--opening-balance")?,
                    closing_balance: args.literal("--closing-balance")?,
                    opening_items: args.optional_path("--opening-items"),
                    decisions: args.optional_path("--decisions"),
                    decisions_escaped: args.0.contains_key("--decisions-escaped"),
                };
                let value = reconciliation::reconcile(&config)?;
                let path = reconciliation_report::write_reconciliation(&value, &destination)?;
                crate::outln!(
                    "close-control reconcile: {}; {} outstanding items",
                    drivers::field(&value, "status"),
                    value.at("outstanding").as_array().unwrap().len()
                );
                crate::outln!("  Review: {}", pypath::text(&path));
                Ok(status_exit(&value))
            }
            command => {
                assert_eq!(command, "drivers", "command checked");
                let top = if args.0.contains_key("--top") {
                    integer(args.raw("--top")).unwrap()
                } else {
                    5.into()
                };
                let value = drivers::variance_drivers(
                    &args.path("--pack-dir"),
                    &args.path("--transactions"),
                    &args.literal("--currency")?,
                    &top,
                )?;
                let path = drivers::write_drivers(&value, &args.path("--output"))?;
                let accounts = value.at("accounts").as_array().unwrap();
                let unexplained = accounts
                    .iter()
                    .filter(|account| {
                        !Decimal::parse(&drivers::field(account, "unexplained"))
                            .unwrap()
                            .is_zero()
                    })
                    .count();
                crate::outln!(
                    "close-control drivers: {}; {} variance(s), {unexplained} not fully covered by the supplied transactions",
                    drivers::field(&value, "status"),
                    accounts.len()
                );
                if value.at("financial_year_reset").as_bool() == Some(true) {
                    crate::outln!(
                        "  The pack crosses a 30 June reset; profit-and-loss movements are not comparable."
                    );
                }
                crate::outln!("  CSV: {}", pypath::text(&path));
                Ok(status_exit(&value))
            }
        }
    };
    match result() {
        Ok(code) => code,
        Err(error) => {
            let prefix = if ["view", "queue", "compare"].contains(&command) {
                ": verification failed: "
            } else {
                ": "
            };
            let error = if command == "queue" {
                let value = pyjson::dumps(&Json::Str(PyStr::from_os_text(&error)), false);
                value[1..value.len() - 1].to_owned()
            } else {
                error
            };
            crate::errln!("close-control {command}{prefix}{error}");
            1
        }
    }
}
const LICENCE_NOTICE: &str = "\n\
    Copyright 2026 Ryan Duguid. No warranty.\n\
    AGPL-3.0-or-later with additional terms (see NOTICE).\n\
    Licence: https://github.com/ryanduguid/accounting-review-pipeline/blob/main/packages/monthly-close-control-plane/LICENSE\n";

#[expect(
    clippy::too_many_lines,
    reason = "handles --version, help and dispatch"
)]
pub fn main(args: Vec<OsString>) -> i32 {
    let args: Vec<_> = args.iter().map(|arg| pypath::decode_os(arg)).collect();
    if args == ["--version"] {
        crate::outln!("close-control {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let mut command_index = 0;
    let mut unknown = Vec::new();
    while let Some(arg) = args.get(command_index).filter(|arg| arg.starts_with('-')) {
        if arg == "--" {
            command_index += 1;
            break;
        }
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(key, value)| (key, Some(value)));
        if flag == "-h" || flag.len() > 2 && flag.starts_with("--") && "--help".starts_with(flag) {
            if let Some(value) = value {
                return usage_error(
                    "",
                    &format!(
                        "argument -h/--help: ignored explicit argument {}",
                        pytext::repr_os(value)
                    ),
                );
            }
            stdio::out_literal(text("", false));
            stdio::out_literal(LICENCE_NOTICE);
            return 0;
        }
        unknown.push(arg.as_str());
        command_index += 1;
    }
    let Some(command) = args.get(command_index) else {
        return usage_error("", "the following arguments are required: command");
    };
    if options(command).is_none() {
        return usage_error(
            "",
            &format!(
                "argument command: invalid choice: {} (choose from {})",
                pytext::repr_os(command),
                COMMANDS
                    .iter()
                    .map(|name| pytext::repr(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let parsed = match parse(command, &args[command_index + 1..]) {
        Ok(Some(args)) => args,
        Ok(None) => {
            stdio::out_literal(text(command, false));
            return 0;
        }
        Err(error) => {
            if command == "query-digest" {
                return usage_error(command, "invalid or unrecognised query-digest arguments");
            }
            return usage_error(
                if error.starts_with("unrecognized arguments:") {
                    ""
                } else {
                    command
                },
                &error,
            );
        }
    };
    if !unknown.is_empty() {
        return if command == "query-digest" {
            usage_error(command, "invalid or unrecognised query-digest arguments")
        } else {
            usage_error(
                "",
                &format!("unrecognized arguments: {}", unknown.join(" ")),
            )
        };
    }
    run(command, &parsed)
}
pub fn command_thread(action: impl FnOnce() -> i32 + Send + 'static) -> i32 {
    let worker = std::thread::Builder::new()
        .name("close-command".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            let code = action();
            if stdio::failed() {
                crate::errln!("close-control: cannot write command output.");
                1
            } else {
                code
            }
        });
    finish_command_worker(worker)
}

fn finish_command_worker(worker: std::io::Result<std::thread::JoinHandle<i32>>) -> i32 {
    match worker {
        Ok(thread) => thread.join().unwrap_or_else(|_| {
            crate::errln!("close-control: command failed unexpectedly");
            1
        }),
        Err(error) => {
            crate::errln!("close-control: cannot start command ({error})");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_start_failure_reports_the_error() {
        let (code, stdout, stderr) = stdio::capture(|| {
            finish_command_worker(Err(std::io::Error::other("fabricated startup failure")))
        });
        assert_eq!(code, 1);
        assert!(stdout.is_empty());
        assert_eq!(
            stderr,
            "close-control: cannot start command (fabricated startup failure)\n"
        );
    }

    /// A link put at `OUTPUT/inputs` after the emptiness check is refused, and
    /// the file it leads to keeps its contents.
    #[cfg(unix)]
    #[test]
    fn demo_inputs_refuse_a_link_in_place_of_their_directory() {
        let temp = crate::test_support::TempDir::new();
        let elsewhere = temp.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let sentinel = elsewhere.join("current_trial_balance.csv");
        std::fs::write(&sentinel, "keep").unwrap();
        let output = temp.join("demo");
        std::fs::create_dir(&output).unwrap();
        std::os::unix::fs::symlink(&elsewhere, output.join("inputs")).unwrap();
        let error = write_demo_inputs(&output).unwrap_err();
        assert!(error.starts_with("cannot create "), "{error}");
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep");
    }
    #[test]
    fn demo_has_distinct_usage_and_help_text() {
        assert_ne!(text("demo", true), text("demo", false));
    }

    #[test]
    fn malformed_arguments_and_inputs_are_refused() {
        let examples = crate::test_support::examples();
        let temp = crate::test_support::TempDir::new();
        let review = |extra: Vec<OsString>| {
            let mut args: Vec<OsString> = vec![
                "review".into(),
                "--current".into(),
                examples.join("current_trial_balance.csv").into(),
                "--prior".into(),
                examples.join("prior_trial_balance.csv").into(),
                "--output".into(),
                temp.join("pack").into(),
            ];
            args.extend(extra);
            stdio::capture(|| main(args))
        };
        let mut lone = String::from("A");
        pytext::push_code_point(&mut lone, 0xDC80);
        for flag in ["--equity-currency", "--require-control"] {
            let (code, _, stderr) = review(vec![flag.into(), pypath::encode_os(&lone)]);
            assert_eq!(code, 1);
            assert!(
                stderr.contains(&format!(
                    "{flag} contains a control or formatting character."
                )),
                "{stderr}"
            );
        }
        let (code, _, stderr) = review(vec![
            "--equity-schedule".into(),
            temp.join("missing.json").into(),
        ]);
        assert_eq!(code, 1);
        assert!(
            stderr.contains("Equity schedule does not exist"),
            "{stderr}"
        );
        let (code, _, stderr) = stdio::capture(|| main(vec!["review".into(), "--current".into()]));
        assert_eq!(code, 1);
        assert!(stderr.contains("argument --current: expected one argument"));
    }

    #[test]
    fn a_demo_input_that_cannot_be_written_is_reported() {
        let temp = crate::test_support::TempDir::new();
        let _hook =
            crate::faults::install(|_, _| Err(std::io::Error::other("fabricated full disk")));
        let error = write_demo_inputs(&temp.join("demo")).unwrap_err();
        assert!(error.starts_with("cannot write "), "{error}");
        assert!(error.ends_with(": fabricated full disk"), "{error}");
    }

    #[test]
    fn a_panicking_command_returns_failure() {
        assert_eq!(command_thread(|| panic!("synthetic command failure")), 1);
    }
    #[test]
    fn malformed_optional_inputs_preserve_an_existing_pack() {
        let temp = crate::test_support::TempDir::new();
        let output = temp.join("pack");
        let examples = crate::test_support::examples();
        let args: Vec<OsString> = vec![
            "review".into(),
            "--current".into(),
            examples.join("current_trial_balance.csv").into(),
            "--prior".into(),
            examples.join("prior_trial_balance.csv").into(),
            "--output".into(),
            output.clone().into(),
        ];
        assert_eq!(stdio::capture(|| main(args.clone())).0, 2);
        let before: Vec<_> = crate::report::PACK_FILE_NAMES
            .iter()
            .map(|name| std::fs::read(output.join(name)).unwrap())
            .collect();
        for (flag, content) in [
            (
                "--balance-policy",
                "AccountID,ExpectedBalance,ExpectMovement\nA,invalid,yes\n",
            ),
            (
                "--equity-schedule",
                "{\"schema_version\":1,\"movements\":[{\"credit\":\"NaN\"}]}",
            ),
        ] {
            let source = temp.join("invalid-input");
            std::fs::write(&source, content).unwrap();
            let mut invalid = args.clone();
            invalid.extend([flag.into(), source.into()]);
            if flag == "--equity-schedule" {
                invalid.extend([
                    "--equity-currency=AUD".into(),
                    "--equity-currency-evidence=Synthetic".into(),
                ]);
            }
            assert_eq!(stdio::capture(|| main(invalid)).0, 1);
            for (index, name) in crate::report::PACK_FILE_NAMES.iter().enumerate() {
                assert_eq!(std::fs::read(output.join(name)).unwrap(), before[index]);
            }
        }
    }
    #[test]
    fn help_usage_and_integer_options_keep_their_exit_contracts() {
        let (code, stdout, stderr) = stdio::capture(|| main(vec!["--help".into()]));
        assert!(stdout.contains("AGPL-3.0-or-later with additional terms (see NOTICE)."));
        assert_eq!(code, 0);
        assert!(stdout.starts_with("usage: close-control"));
        assert!(stderr.is_empty());
        let (code, _, stderr) = stdio::capture(|| main(vec!["review".into()]));
        assert_eq!(code, 1);
        assert!(stderr.contains("--current, --prior, --output"));
        assert_eq!(integer(" +١_٢ "), Some(12.into()));
        for raw in ["1__2", "_1", "1_", "", "1.0", "0x10"] {
            assert!(integer(raw).is_none());
        }
        assert_eq!(usage_block("usage: x\n\noptions:\n"), "usage: x\n");
        assert_eq!(usage_block("usage: x\r\n\r\noptions:\r\n"), "usage: x\r\n");
    }
}
