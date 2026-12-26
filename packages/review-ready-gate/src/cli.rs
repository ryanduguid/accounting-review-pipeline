// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#![cfg_attr(
    not(test),
    deny(clippy::expect_used, clippy::unwrap_used, clippy::panic)
)]

use crate::{
    comparison, decimal::Decimal, documents, engine, exceptions, publication, pypath, pytext,
    queue, report, viewer,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

fn usage(command: &str) -> String {
    let options = match command {
        "gate" => {
            "gate [-h] --profile {bas,ias,month_end,year_end} --pack PACK --output OUTPUT [--review-note REVIEW_NOTE] [--document DOCUMENT] [--require-control NAME] [--tieout-tolerance TIEOUT_TOLERANCE] [--exception-ledger LEDGER] [--keyring KEYRING] [--audit-log AUDIT_LOG] [--audit-key-file FILE] [--audit-key-env VAR] [--entity-id ID]"
        }
        "view" => "view [-h] --pack-dir PACK_DIR [--document DOCUMENT]",
        "queue" => {
            "queue [-h] --pack-dir PACK_DIR [--status {READY,NOT_READY,BLOCKED}] [--summary]"
        }
        "compare" => {
            "compare [-h] --previous-pack-dir PREVIOUS_PACK_DIR --current-pack-dir CURRENT_PACK_DIR"
        }
        "intake" => {
            "intake [-h] --synthetic --source SOURCE --text TEXT --text-origin {manual,pdf-inspector} [--text-version TEXT_VERSION] --entity ENTITY --period-end PERIOD_END --output OUTPUT"
        }
        "view-document" => "view-document [-h] --bundle BUNDLE",
        _ => "[-h] {gate,view,queue,compare,intake,view-document} ...",
    };
    format!("usage: review-ready {options}\n")
}
fn help(command: &str) -> String {
    let description = match command {
        "gate" => "Run completeness, tie-out, and self-review controls.",
        "view" => "Display an existing readiness pack after verifying its three files agree.",
        "queue" => {
            "Verify every supplied readiness pack, then list their statuses, finding codes and controls not run. Repeat --pack-dir for each pack; --summary counts them by status, finding code and control not run."
        }
        "compare" => "Verify two runs of the same pack and print what moved between them as JSON.",
        "intake" => {
            "Prepare a fabricated labelled-invoice text bundle. --synthetic confirms fabricated input. No PDF extraction runs."
        }
        "view-document" => "Verify and display a document bundle.",
        _ => {
            "Gate a workpaper pack before it reaches manager review. Incomplete, untied, or unbalanced packs are not review-ready."
        }
    };
    let mut text = usage(command)
        + "\n"
        + description
        + "\n\noptions:\n  -h, --help  show this help message and exit\n";
    if command.is_empty() {
        text.push_str("\ncommands:\n  gate           run completeness, tie-out, and self-review controls\n  view           verify and display a readiness pack\n  queue          verify several readiness packs and list them\n  compare        verify and compare two readiness runs\n  intake         prepare synthetic document observations\n  view-document  verify and display a document bundle\n");
    }
    text
}
fn usage_error(command: &str, message: &str) -> i32 {
    crate::err!(
        "{}review-ready{}: error: {message}\n",
        usage(command),
        if command.is_empty() {
            String::new()
        } else {
            format!(" {command}")
        }
    );
    1
}
/// The options a command accepts and requires; None for an unknown command.
fn options(command: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    Some(match command {
        "gate" => (
            &[
                "--profile",
                "--pack",
                "--output",
                "--review-note",
                "--document",
                "--require-control",
                "--tieout-tolerance",
                "--exception-ledger",
                "--keyring",
                "--audit-log",
                "--audit-key-file",
                "--audit-key-env",
                "--entity-id",
            ],
            &["--profile", "--pack", "--output"],
        ),
        "view" => (&["--pack-dir", "--document"], &["--pack-dir"]),
        "queue" => (&["--pack-dir", "--status", "--summary"], &["--pack-dir"]),
        "compare" => (
            &["--previous-pack-dir", "--current-pack-dir"],
            &["--previous-pack-dir", "--current-pack-dir"],
        ),
        "intake" => (
            &[
                "--synthetic",
                "--source",
                "--text",
                "--text-origin",
                "--text-version",
                "--entity",
                "--period-end",
                "--output",
            ],
            &[
                "--synthetic",
                "--source",
                "--text",
                "--text-origin",
                "--entity",
                "--period-end",
                "--output",
            ],
        ),
        "view-document" => (&["--bundle"], &["--bundle"]),
        _ => return None,
    })
}
struct Arguments {
    values: BTreeMap<String, String>,
    documents: Vec<PathBuf>,
    pack_dirs: Vec<PathBuf>,
    required_controls: Vec<String>,
}
impl Arguments {
    fn text(&self, key: &str) -> &str {
        self.values.get(key).map(String::as_str).unwrap_or("")
    }
    fn path(&self, key: &str) -> PathBuf {
        PathBuf::from(pypath::encode_os(&pypath::display(self.text(key))))
    }
    fn unicode(&self, key: &str) -> crate::Result<String> {
        crate::pyjson::PyStr::from_os_text(self.text(key))
            .to_utf8()
            .ok_or_else(|| {
                format!(
                    "{} contains a control or formatting character.",
                    key.trim_start_matches("--").replace('-', "_")
                )
            })
    }
}
fn option_operand(value: &str) -> bool {
    let mut chars = value.chars();
    if chars.next() != Some('-') || value.contains(' ') {
        return true;
    }

    // CPython 3.15 argparse accepts a leading decimal digit after '-' or '-.'.
    let digit = match chars.next() {
        None => return true,
        Some('.') => chars.next(),
        first => first,
    };
    digit
        .and_then(|ch| pytext::decimal_value(u32::from(ch)))
        .is_some()
}
#[expect(
    clippy::too_many_lines,
    reason = "parses every option of a command in one loop"
)]
fn parse(command: &str, args: &[String]) -> std::result::Result<Option<Arguments>, String> {
    #[expect(
        clippy::expect_used,
        reason = "main rejects unknown commands before parsing"
    )]
    let (flags, required) = options(command).expect("command checked");
    let mut result = Arguments {
        values: BTreeMap::new(),
        documents: Vec::new(),
        pack_dirs: Vec::new(),
        required_controls: Vec::new(),
    };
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
        let (flag, assigned) = raw
            .split_once('=')
            .map_or((raw.as_str(), None), |(flag, value)| (flag, Some(value)));
        let flag = if flags.contains(&flag) {
            flag
        } else {
            let matches: Vec<_> = if flag.starts_with("--") {
                flags
                    .iter()
                    .copied()
                    .chain(std::iter::once("--help"))
                    .filter(|f| f.starts_with(flag))
                    .collect()
            } else {
                Vec::new()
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
        if flag == "--help" {
            if let Some(value) = assigned {
                return Err(format!(
                    "argument -h/--help: ignored explicit argument {}",
                    pytext::repr_os(value)
                ));
            }
            return Ok(None);
        }
        if flag == "--synthetic" || flag == "--summary" {
            if let Some(value) = assigned {
                return Err(format!(
                    "argument {flag}: ignored explicit argument {}",
                    pytext::repr_os(value)
                ));
            }
            result.values.insert(flag.into(), "true".into());
            continue;
        }
        let value = if let Some(value) = assigned {
            value.to_owned()
        } else {
            let Some(value) = args.get(i).filter(|value| option_operand(value)) else {
                return Err(format!("argument {flag}: expected one argument"));
            };
            i += 1;
            value.clone()
        };
        if flag == "--profile" && !crate::profiles::PROFILE_NAMES.contains(&value.as_str()) {
            return Err(format!(
                "argument --profile: invalid choice: {} (choose from 'bas', 'ias', 'month_end', 'year_end')",
                pytext::repr_os(&value)
            ));
        }
        if flag == "--text-origin" && !["manual", "pdf-inspector"].contains(&value.as_str()) {
            return Err(format!(
                "argument --text-origin: invalid choice: {} (choose from 'manual', 'pdf-inspector')",
                pytext::repr_os(&value)
            ));
        }
        if flag == "--status" && !queue::STATUSES.contains(&value.as_str()) {
            return Err(format!(
                "argument --status: invalid choice: {} (choose from 'READY', 'NOT_READY', 'BLOCKED')",
                pytext::repr_os(&value)
            ));
        }
        if flag == "--tieout-tolerance" {
            parse_tolerance(&value).map_err(|e| format!("argument --tieout-tolerance: {e}"))?;
        }
        if flag == "--document" {
            result
                .documents
                .push(PathBuf::from(pypath::encode_os(&pypath::display(&value))));
        } else if command == "queue" && flag == "--pack-dir" {
            result
                .pack_dirs
                .push(PathBuf::from(pypath::encode_os(&pypath::display(&value))));
            result.values.insert(flag.into(), value);
        } else if flag == "--require-control" {
            result.required_controls.push(value);
        } else {
            result.values.insert(flag.into(), value);
        }
    }
    let missing: Vec<_> = required
        .iter()
        .filter(|key| !result.values.contains_key(**key))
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
fn parse_tolerance(value: &str) -> std::result::Result<Decimal, String> {
    let result =
        Decimal::parse(value).map_err(|_| format!("not a decimal: {}", pytext::repr_os(value)))?;
    if !result.is_finite() || result < Decimal::zero() {
        return Err("must be a finite non-negative decimal".into());
    }
    Ok(result)
}
fn resolve_input_child(path: &Path) -> std::result::Result<PathBuf, String> {
    pypath::resolve(path, false).map_err(|_| "cannot resolve input child".to_owned())
}
fn source_safe(
    flag: &str,
    source: &Path,
    output: &Path,
    destinations: &[PathBuf],
) -> std::result::Result<(), String> {
    let resolved =
        pypath::resolve(source, false).map_err(|_| "cannot resolve input path".to_owned())?;
    let control = pypath::resolve(&output.join(publication::CONTROL_NAME), false)
        .map_err(|_| "cannot resolve publication control".to_owned())?;
    if pypath::is_within(&resolved, &control) {
        return Err("review-ready: output error: input overlaps publication control".into());
    }
    if destinations.iter().any(|p| pypath::same_path(p, &resolved)) {
        return Err(format!(
            "review-ready: output error: {flag} {} is inside --output and shares a generated pack file name; the run would destroy it.",
            pypath::text(source)
        ));
    }
    if source.is_dir() {
        let children = fs::read_dir(source)
            .and_then(|dir| dir.collect::<std::io::Result<Vec<_>>>())
            .map_err(|e| format!("review-ready: input error: cannot inspect {flag}: {e}"))?;
        for child in children {
            let path = resolve_input_child(&child.path())?;
            if pypath::same_path(&path, &control)
                || destinations.iter().any(|p| pypath::same_path(p, &path))
            {
                return Err(format!(
                    "review-ready: output error: {flag} contains {}, which is a generated pack file name inside --output.",
                    pypath::decode_os(&child.file_name())
                ));
            }
        }
    }
    Ok(())
}
fn audit_log_safe<'a>(
    log: &Path,
    pack: &Path,
    inputs: impl Iterator<Item = (&'static str, &'a Path)>,
) -> crate::Result<()> {
    let identity = |path: &Path| match pypath::file_id(path) {
        Ok(id) => Ok(Some(id)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot check --audit-log for input overlap: {e}")),
    };
    let log_id = identity(log)?;
    let resolved = resolve_input_child(log)?;
    let check = |flag: &str, input: &Path| {
        // Compare names for absent optional inputs and file IDs for hard links.
        if pypath::same_path(&resolved, &resolve_input_child(input)?)
            || (log_id.is_some() && log_id == identity(input)?)
        {
            return Err(format!("--audit-log must be separate from {flag}"));
        }
        Ok(())
    };
    for (flag, input) in inputs {
        check(flag, input)?;
    }
    // A self-review may name any top-level file as supporting evidence.
    // Even creating a missing file can change the next review's verdict.
    let root = resolve_input_child(pack)?;
    if resolved
        .parent()
        .is_some_and(|p| pypath::same_path(p, &root))
    {
        return Err("--audit-log must be separate from --pack inputs".into());
    }
    let listing_error = |e| format!("cannot check --audit-log against --pack inputs: {e}");
    for entry in fs::read_dir(pack).map_err(listing_error)? {
        check("--pack inputs", &entry.map_err(listing_error)?.path())?;
    }
    Ok(())
}

/// The key and entity of the gate's audit line, settled before publication so
/// that a run which cannot be audited publishes nothing.
fn audit_identity(
    args: &Arguments,
    key_file: Option<&Path>,
    keyring: Option<&Path>,
    ledger_entity: Option<String>,
) -> crate::Result<(Vec<u8>, String)> {
    let key = if let Some(path) = key_file {
        fs::read_to_string(path)
            .map_err(|e| format!("cannot read --audit-key-file: {e}"))?
            .trim_end_matches(['\r', '\n'])
            .as_bytes()
            .to_vec()
    } else if let Some(name) = args.values.get("--audit-key-env") {
        std::env::var(name)
            .map_err(|_| format!("--audit-key-env '{name}' is not set"))?
            .into_bytes()
    } else if let Some(path) = keyring {
        exceptions::VerifierKeyring::load(path)?.hmac_key
    } else {
        return Err("--audit-log requires --audit-key-file, --audit-key-env or --keyring".into());
    };
    if key.len() < 16 {
        return Err("the audit key must be at least 16 bytes".into());
    }
    let entity = ledger_entity
        .or_else(|| args.values.get("--entity-id").cloned())
        .ok_or("--audit-log requires --exception-ledger or --entity-id")?;
    if !exceptions::is_entity_id(&entity) {
        return Err("the audit entity must be an ent_ opaque identifier".into());
    }
    Ok((key, entity))
}
#[expect(
    clippy::too_many_lines,
    reason = "runs the gate and reports its failures"
)]
fn gate(args: &Arguments) -> i32 {
    let output = match report::require_output_outside_repository(&args.path("--output")) {
        Ok(output) => output,
        Err(e) => {
            crate::errln!("review-ready: output error: {e}");
            return 1;
        }
    };
    // Publication refuses linked leaves, so the three fixed names are relative to
    // the checked output directory. Keep the same directory for checks and writes.
    let destinations = report::PACK_NAMES.map(|name| output.join(name));
    let pack_dir = args.path("--pack");
    let note = args
        .values
        .get("--review-note")
        .map(|_| args.path("--review-note"));
    let exc_ledger = args
        .values
        .contains_key("--exception-ledger")
        .then(|| args.path("--exception-ledger"));
    let keyring_path = args
        .values
        .contains_key("--keyring")
        .then(|| args.path("--keyring"));
    let audit_log_path = args
        .values
        .contains_key("--audit-log")
        .then(|| args.path("--audit-log"));
    let audit_key_path = args
        .values
        .contains_key("--audit-key-file")
        .then(|| args.path("--audit-key-file"));
    let inputs = note
        .iter()
        .map(|p| ("--review-note", p))
        .chain(args.documents.iter().map(|p| ("--document", p)))
        .chain(exc_ledger.iter().map(|p| ("--exception-ledger", p)))
        .chain(keyring_path.iter().map(|p| ("--keyring", p)))
        .chain(audit_key_path.iter().map(|p| ("--audit-key-file", p)))
        .map(|(flag, path)| (flag, path.as_path()));
    if let Some(log) = &audit_log_path
        && let Err(e) = audit_log_safe(log, &pack_dir, inputs.clone())
    {
        crate::errln!("review-ready: output error: {e}");
        return 1;
    }
    for (flag, path) in std::iter::once(("--pack", pack_dir.as_path()))
        .chain(inputs)
        .chain(audit_log_path.iter().map(|p| ("--audit-log", p.as_path())))
    {
        if let Err(e) = source_safe(flag, path, &output, &destinations) {
            crate::errln!("{e}");
            return 1;
        }
    }
    #[expect(
        clippy::unwrap_used,
        reason = "parse validated every tolerance and the default is a decimal literal"
    )]
    let tolerance = args.values.get("--tieout-tolerance").map_or_else(
        || Decimal::parse("0.01").unwrap(),
        |text| parse_tolerance(text).unwrap(),
    );
    let mut pack = match engine::review_requiring(
        args.text("--profile"),
        &pack_dir,
        note.as_deref(),
        tolerance,
        &args.documents,
        &args.required_controls,
    ) {
        Ok(pack) => pack,
        Err(e) => {
            crate::errln!("review-ready: input error: {e}");
            return 1;
        }
    };
    let mut ledger_entity = None;
    if let Some(ledger_path) = &exc_ledger {
        match exceptions::exception_ledger_findings(ledger_path, keyring_path.as_deref()) {
            Ok((entity, extra)) => {
                ledger_entity = Some(entity);
                if !extra.is_empty() {
                    pack.findings.extend(extra);
                    pack.status = engine::overall(&pack.findings).into();
                }
            }
            Err(e) => {
                crate::errln!("review-ready: input error: {e}");
                return 1;
            }
        }
    }
    let audit = audit_log_path.map(|log_path| {
        audit_identity(
            args,
            audit_key_path.as_deref(),
            keyring_path.as_deref(),
            ledger_entity,
        )
        .map(|(key, entity)| (log_path, key, entity))
    });
    let audit = match audit.transpose() {
        Ok(audit) => audit,
        Err(e) => {
            crate::errln!("review-ready: input error: {e}");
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
    let outputs = {
        let _managed = publication::ManagedPublication::new();
        report::write_review_pack(&pack, &output)
    };
    let outputs = match outputs {
        Ok(paths) => paths,
        Err(e) => {
            crate::errln!("review-ready: output error: {e}");
            return 1;
        }
    };
    if let Some((log_path, key, entity)) = &audit
        && let Err(e) =
            exceptions::append_audit_log(log_path, key, entity, "gate_runner", &pack.status)
    {
        crate::errln!("review-ready: output error: {e}");
        return 1;
    }
    crate::outln!(
        "review-ready: {}; {} finding(s)",
        pack.status,
        pack.findings.len()
    );
    for required in &pack.required_controls {
        crate::outln!(
            "review-ready: required control {}: {}",
            required.name,
            required.state
        );
    }
    if let Some(controls) = &pack.controls_not_run
        && !controls.is_empty()
    {
        crate::outln!(
            "review-ready: {} control(s) did not run: {}",
            controls.len(),
            controls
                .iter()
                .map(|c| c.slot.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if pack.status == "READY" && pack.findings.is_empty() {
        crate::outln!("review-ready: pack may enter manager review. A human still decides.");
    }
    for (name, path) in ["json", "summary", "findings"].iter().zip(outputs) {
        crate::outln!(
            "  {name}: {}",
            crate::redact::path_text(&pypath::text(&path))
        );
    }
    if pack.status == "READY" { 0 } else { 2 }
}
const LICENCE_NOTICE: &str = "\n\
    Copyright 2026 Ryan Duguid. No warranty.\n\
    AGPL-3.0-or-later with additional terms (see NOTICE).\n\
    Licence: https://github.com/ryanduguid/accounting-review-pipeline/blob/main/packages/review-ready-gate/LICENSE\n";

#[expect(
    clippy::too_many_lines,
    reason = "handles --version, help and dispatch"
)]
pub fn main(args: Vec<OsString>) -> i32 {
    let args: Vec<_> = args.iter().map(|arg| pypath::decode_os(arg)).collect();
    if args == ["--version"] {
        crate::out!("review-ready {}\n", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let mut command_index = 0;
    let mut unknown = Vec::new();
    while let Some(arg) = args.get(command_index).filter(|s| s.starts_with('-')) {
        if arg == "--" {
            command_index += 1;
            break;
        }
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
        if flag == "-h" || (flag.len() > 2 && flag.starts_with("--") && "--help".starts_with(flag))
        {
            if let Some(value) = value {
                return usage_error(
                    "",
                    &format!(
                        "argument -h/--help: ignored explicit argument {}",
                        pytext::repr_os(value)
                    ),
                );
            }
            crate::out!("{}{LICENCE_NOTICE}", help(""));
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
                "argument command: invalid choice: {} (choose from 'gate', 'view', 'queue', 'compare', 'intake', 'view-document')",
                pytext::repr_os(command)
            ),
        );
    }
    let parsed = match parse(command, &args[command_index + 1..]) {
        Ok(Some(args)) => args,
        Ok(None) => {
            crate::out!("{}", help(command));
            return 0;
        }
        Err(e) => {
            return usage_error(
                if e.starts_with("unrecognized arguments:") {
                    ""
                } else {
                    command
                },
                &e,
            );
        }
    };
    if !unknown.is_empty() {
        return usage_error(
            "",
            &format!("unrecognized arguments: {}", unknown.join(" ")),
        );
    }
    let args = parsed;
    match command.as_str() {
        "gate" => gate(&args),
        "view" => match viewer::render_review_sheet(&args.path("--pack-dir"), &args.documents) {
            Ok(sheet) => {
                crate::stdio::out_literal(&(sheet + "\n"));
                crate::outln!(
                    "review-ready view: display is a review aid; it does not approve a file or change any computed status."
                );
                0
            }
            Err(e) => {
                crate::errln!("review-ready view: verification failed: {e}");
                1
            }
        },
        "queue" => {
            let options = queue::Options {
                status: args.values.get("--status").cloned(),
                summary: args.values.contains_key("--summary"),
            };
            match queue::render_queue(&args.pack_dirs, &options) {
                Ok(text) => {
                    crate::stdio::out_literal(&(text + "\n"));
                    crate::outln!(
                        "review-ready queue: display is a review aid; it does not approve a file or change any computed status."
                    );
                    0
                }
                Err(e) => {
                    crate::errln!("review-ready queue: verification failed: {e}");
                    1
                }
            }
        }
        "compare" => match comparison::compare_packs(
            &args.path("--previous-pack-dir"),
            &args.path("--current-pack-dir"),
        ) {
            Ok(value) => {
                crate::outln!("{}", crate::pyjson::pretty(&value));
                0
            }
            Err(e) => {
                crate::errln!("review-ready compare: verification failed: {e}");
                1
            }
        },
        "view-document" => match documents::load_document(&args.path("--bundle")) {
            Ok(bundle) => {
                crate::stdio::out_literal(&(documents::render_document(&bundle) + "\n"));
                0
            }
            Err(e) => {
                crate::errln!("review-ready view-document: verification failed: {e}");
                1
            }
        },
        command => {
            assert_eq!(command, "intake", "command checked");
            let source = args.path("--source");
            let text = args.path("--text");
            let output = args.path("--output");
            let (entity, version) = match args.unicode("--entity").and_then(|entity| {
                args.unicode("--text-version")
                    .map(|version| (entity, version))
            }) {
                Ok(values) => values,
                Err(error) => {
                    crate::errln!("review-ready intake: {error}");
                    return 1;
                }
            };
            let options = documents::IntakeOptions {
                source: &source,
                text: &text,
                output: &output,
                entity: &entity,
                period: args.text("--period-end"),
                origin: args.text("--text-origin"),
                version: &version,
            };
            match documents::create_intake(options) {
                Ok(output) => {
                    crate::outln!(
                        "review-ready intake: proposed fields written to {}; human review required.",
                        crate::redact::path_text(&pypath::text(&output))
                    );
                    0
                }
                Err(e) => {
                    crate::errln!("review-ready intake: {e}");
                    1
                }
            }
        }
    }
}

/// The bounded JSON decoder needs a consistent stack on both operating systems.
pub fn command_thread(action: impl FnOnce() -> i32 + Send + 'static) -> i32 {
    let worker = std::thread::Builder::new()
        .name("readiness-command".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            let code = action();
            if crate::stdio::failed() {
                crate::errln!("review-ready: cannot write command output.");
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
            crate::errln!("review-ready: command failed unexpectedly");
            1
        }),
        Err(error) => {
            crate::errln!("review-ready: cannot start command ({error})");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{self, TempDir};

    #[test]
    fn a_worker_start_failure_reports_the_error() {
        let (code, stdout, stderr) = crate::stdio::capture(|| {
            finish_command_worker(Err(std::io::Error::other("fabricated startup failure")))
        });
        assert_eq!(code, 1);
        assert!(stdout.is_empty());
        assert_eq!(
            stderr,
            "review-ready: cannot start command (fabricated startup failure)\n"
        );
    }

    #[test]
    fn help_and_usage_errors_leave_no_outputs() {
        let (code, out, err) = crate::stdio::capture(|| main(vec!["--help".into()]));
        assert!(out.contains("AGPL-3.0-or-later with additional terms (see NOTICE)."));
        assert_eq!(code, 0);
        assert!(out.contains("manager review"));
        assert!(err.is_empty());
        for args in [
            vec![],
            vec!["bad".into()],
            vec!["gate".into()],
            vec!["intake".into(), "--synthetic=false".into()],
        ] {
            let (code, _, err) = crate::stdio::capture(|| main(args));
            assert_eq!(code, 1);
            assert!(err.contains("error:"));
        }
    }
    #[test]
    fn separate_negative_tolerances_fail_before_publication() {
        let tmp = TempDir::new();
        let output = tmp.join("out");
        for (value, diagnostic) in [
            ("-0.01", "must be a finite non-negative decimal"),
            ("-.5", "must be a finite non-negative decimal"),
            ("-1", "must be a finite non-negative decimal"),
            ("-1.2.3", "not a decimal: '-1.2.3'"),
        ] {
            let args = vec![
                "gate".into(),
                "--profile=bas".into(),
                "--pack".into(),
                test_support::examples().join("bas-ready").into_os_string(),
                "--output".into(),
                output.clone().into_os_string(),
                "--tieout-tolerance".into(),
                value.into(),
            ];
            let (code, stdout, stderr) = crate::stdio::capture(|| main(args));
            assert_eq!(code, 1, "{value}");
            assert!(stdout.is_empty());
            assert!(stderr.contains(diagnostic), "{value}: {stderr}");
            assert!(!output.exists());
        }
    }
    #[test]
    fn intake_option_operands_follow_argparse_315_prefixes() {
        for value in [
            "-7.5.2", "-.5part", "-４", "-.٤", "-7.5", "-", "- demo", "Fixture",
        ] {
            let args = [
                "--synthetic",
                "--source=fixture.txt",
                "--text=fixture.txt",
                "--text-origin=manual",
                "--period-end=2026-03-31",
                "--output=fixture-output",
                "--entity",
                value,
            ]
            .map(str::to_owned);
            let parsed = parse("intake", &args).unwrap().unwrap();
            assert_eq!(parsed.text("--entity"), value);
        }

        for value in ["-.", "-.x", "-²", "--"] {
            let args = ["--entity", value].map(str::to_owned);
            assert_eq!(
                parse("intake", &args).err().as_deref(),
                Some("argument --entity: expected one argument"),
                "{value}"
            );
        }
        assert_eq!(
            parse("intake", &["--entity".into()]).err().as_deref(),
            Some("argument --entity: expected one argument")
        );
    }

    #[test]
    fn queue_help_describes_status_and_missing_control_reporting() {
        let (code, stdout, stderr) =
            crate::stdio::capture(|| main(vec!["queue".into(), "--help".into()]));
        assert_eq!(code, 0);
        assert!(stdout.contains("usage: review-ready queue"));
        assert!(stdout.contains("controls not run"));
        assert!(stderr.is_empty());
    }
    #[test]
    fn invalid_help_assignment_and_text_origin_leave_no_outputs() {
        let tmp = TempDir::new();
        let output = tmp.join("out");
        for (command, option, diagnostic) in [
            ("gate", "--hel=value", "ignored explicit argument 'value'"),
            (
                "intake",
                "--text-origin=unknown",
                "choose from 'manual', 'pdf-inspector'",
            ),
        ] {
            let args = vec![
                command.into(),
                option.into(),
                "--output".into(),
                output.clone().into_os_string(),
            ];
            let (code, stdout, stderr) = crate::stdio::capture(|| main(args));
            assert_eq!(code, 1);
            assert!(stdout.is_empty());
            assert!(stderr.contains(diagnostic), "{stderr}");
            assert!(!output.exists());
        }
    }
    #[test]
    fn non_unicode_intake_metadata_is_refused_before_reading_or_writing() {
        let tmp = TempDir::new();
        let output = tmp.join("out");
        let invalid = pypath::encode_os(&crate::pyjson::PyStr(vec![0xDCFF]).os_text());
        for (option, field) in [("--entity", "entity"), ("--text-version", "text_version")] {
            let mut args = vec![
                "intake".into(),
                "--synthetic".into(),
                "--source".into(),
                "missing-source".into(),
                "--text".into(),
                "missing-text".into(),
                "--text-origin".into(),
                "manual".into(),
                "--text-version".into(),
                "manual".into(),
                "--entity".into(),
                "Fixture".into(),
                "--period-end".into(),
                "2026-03-31".into(),
                "--output".into(),
                output.clone().into_os_string(),
            ];
            let index = args.iter().position(|arg| arg == option).unwrap() + 1;
            args[index] = invalid.clone();
            let (code, stdout, stderr) = crate::stdio::capture(|| main(args));
            assert_eq!(code, 1, "{option}");
            assert!(stdout.is_empty());
            assert_eq!(
                stderr,
                format!(
                    "review-ready intake: {field} contains a control or formatting character.\n"
                )
            );
            assert!(!output.exists());
        }
    }
    #[test]
    fn command_thread_reports_an_action_panic_as_a_failure() {
        let (code, stdout, stderr) =
            crate::stdio::capture(|| command_thread(|| panic!("fabricated command failure")));
        assert_eq!(code, 1);
        assert!(stdout.is_empty());
        assert_eq!(stderr, "review-ready: command failed unexpectedly\n");
    }
    #[test]
    fn cli_returns_all_readiness_codes_and_verifies_each_pack() {
        for (example, status, expected) in [
            ("bas-ready", "READY", 0),
            ("bas-not-ready", "NOT_READY", 2),
            ("bas-blocked", "BLOCKED", 2),
        ] {
            let tmp = TempDir::new();
            let out = tmp.join("out");
            let argv = vec![
                "gate".into(),
                "--profile".into(),
                "bas".into(),
                "--pack".into(),
                test_support::examples().join(example).into_os_string(),
                "--output".into(),
                out.clone().into_os_string(),
            ];
            let (code, stdout, stderr) = crate::stdio::capture(|| main(argv));
            assert_eq!(code, expected);
            assert!(stderr.is_empty(), "{stderr}");
            assert!(stdout.contains(&format!("review-ready: {status};")));
            let (code, stdout, stderr) = crate::stdio::capture(|| {
                main(vec![
                    "view".into(),
                    "--pack-dir".into(),
                    out.into_os_string(),
                ])
            });
            assert_eq!(code, 0);
            assert!(stdout.contains("Artefact digests"));
            assert!(stderr.is_empty());
        }
    }
    #[test]
    fn tolerance_and_input_collisions_fail_before_publication() {
        let tmp = TempDir::new();
        let output = tmp.join("out");
        for value in ["abc", "-0.01", "NaN", "Infinity"] {
            let args = vec![
                "gate".into(),
                "--profile=bas".into(),
                "--pack".into(),
                test_support::examples().join("bas-ready").into_os_string(),
                "--output".into(),
                output.clone().into_os_string(),
                format!("--tieout-tolerance={value}").into(),
            ];
            let (code, _, err) = crate::stdio::capture(|| main(args));
            assert_eq!(code, 1);
            assert!(err.contains("argument --tieout-tolerance"));
            assert!(!output.exists());
        }
        report::write_review_pack(&test_support::ready_pack(), &output).unwrap();
        let before = report::PACK_NAMES.map(|n| fs::read(output.join(n)).unwrap());
        let args = vec![
            "gate".into(),
            "--profile=bas".into(),
            "--pack".into(),
            output.clone().into_os_string(),
            "--output".into(),
            output.clone().into_os_string(),
        ];
        let (code, _, err) = crate::stdio::capture(|| main(args));
        assert_eq!(code, 1);
        assert!(err.contains("--pack contains "));
        assert_eq!(
            before,
            report::PACK_NAMES.map(|n| fs::read(output.join(n)).unwrap())
        );
    }

    #[test]
    fn cli_parses_explicit_tolerance_and_rejects_args_after_double_dash() {
        let tmp = TempDir::new();
        let pack = test_support::examples().join("bas-ready").into_os_string();
        let (code, stdout, stderr) = crate::stdio::capture(|| {
            main(vec![
                "gate".into(),
                "--profile=bas".into(),
                "--pack".into(),
                pack.clone(),
                "--output".into(),
                tmp.join("ready").into_os_string(),
                "--tieout-tolerance=.010".into(),
            ])
        });
        assert_eq!(code, 0, "{stderr}");
        assert!(stderr.is_empty(), "{stderr}");
        assert!(stdout.contains("review-ready: READY;"), "{stdout}");

        for (i, tail) in [&["--"][..], &["--", "extra"][..]].into_iter().enumerate() {
            let out = tmp.join(format!("rejected-{i}")).into_os_string();
            let mut args: Vec<OsString> = ["gate", "--profile=bas"]
                .into_iter()
                .map(Into::into)
                .collect();
            args.extend(["--pack".into(), pack.clone(), "--output".into(), out]);
            args.extend(tail.iter().map(Into::into));
            let (code, _, stderr) = crate::stdio::capture(|| main(args));
            assert_eq!(code, 1);
            assert!(
                stderr.contains(&format!("unrecognized arguments: {}", tail.join(" "))),
                "{stderr}"
            );
        }
    }

    #[test]
    fn cli_accepts_leading_double_dash_abbreviations_and_repeated_profile() {
        let tmp = TempDir::new();
        let (code, stdout, stderr) = crate::stdio::capture(|| {
            main(vec![
                "--".into(),
                "gate".into(),
                "--pro".into(),
                "ias".into(),
                "--pac".into(),
                test_support::examples().join("bas-ready").into_os_string(),
                "--out".into(),
                tmp.join("abbrev").into_os_string(),
                "--profile".into(),
                "bas".into(),
                "--tieout-tolerance=0.1234567890123456789".into(),
            ])
        });
        assert_eq!(code, 0, "{stderr}");
        assert!(stderr.is_empty(), "{stderr}");
        assert!(stdout.contains("review-ready: READY;"), "{stdout}");
    }

    #[test]
    fn audit_refuses_an_invalid_log_and_an_unlistable_pack() {
        let temp = TempDir::new();
        let log = temp.join("audit.jsonl");
        let missing = temp.join("missing");
        let error = audit_log_safe(Path::new("bad\0log"), &temp.0, std::iter::empty()).unwrap_err();
        assert!(
            error.starts_with("cannot check --audit-log for input overlap:"),
            "{error}"
        );
        let error = audit_log_safe(&log, &missing, std::iter::empty()).unwrap_err();
        assert!(
            error.starts_with("cannot check --audit-log against --pack inputs:"),
            "{error}"
        );
        assert!(!log.exists());
    }

    #[test]
    fn source_checks_refuse_unusable_output_and_unlistable_inputs() {
        let temp = TempDir::new();
        let error =
            source_safe("--input", &temp.join("src"), Path::new("out\0put"), &[]).unwrap_err();
        assert_eq!(error, "cannot resolve publication control");
        assert_eq!(
            resolve_input_child(Path::new("bad\0child")).unwrap_err(),
            "cannot resolve input child"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = temp.join("locked");
            fs::create_dir(&locked).unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            // A root runner lists any folder: only a user the mode binds can run this case.
            let bound = fs::read_dir(&locked).is_err();
            let error = source_safe("--input", &locked, &temp.join("out"), &[]);
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
            let message = error.err().unwrap_or_default();
            assert_eq!(message.is_empty(), !bound);
            assert!(
                !bound
                    || message.starts_with("review-ready: input error: cannot inspect --input: "),
                "{message}"
            );
        }
    }
}
