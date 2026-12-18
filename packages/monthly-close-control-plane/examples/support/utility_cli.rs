// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Command-line parser for the `utility_workflows` example.

use super::pyusage;
use monthly_close_control_plane::pytext;
use std::path::PathBuf;

pub(crate) struct CliArgs {
    pub(crate) fpa: PathBuf,
    pub(crate) accounting: Option<PathBuf>,
    pub(crate) grants: Option<PathBuf>,
    pub(crate) output: PathBuf,
    pub(crate) environment_root: Option<PathBuf>,
    pub(crate) timeout: f64,
    pub(crate) workflow: String,
}

/// argparse's usage line for this parser.
pub(crate) fn usage_line(prog: &str) -> String {
    pyusage::usage_line(
        prog,
        &[
            "[-h]",
            "--fpa FPA",
            "[--accounting ACCOUNTING]",
            "[--grants GRANTS]",
            "--output OUTPUT",
            "[--environment-root ENVIRONMENT_ROOT]",
            "[--timeout TIMEOUT]",
            "[--workflow {all,close-forecast,quarter,job-cash,grant-cash}]",
        ],
    )
}

pub(crate) const HELP: &str = "Run fabricated workflows with explicit lock authority and source evidence.\n\noptions:\n  -h, --help            show this help message and exit\n  --fpa FPA\n  --accounting ACCOUNTING\n  --grants GRANTS\n  --output OUTPUT\n  --environment-root ENVIRONMENT_ROOT\n                        optional new directory for isolated installations\n  --timeout TIMEOUT     seconds per command, including setup (default: 300)\n  --workflow {all,close-forecast,quarter,job-cash,grant-cash}";

struct CliBuilder {
    fpa: Option<PathBuf>,
    accounting: Option<PathBuf>,
    grants: Option<PathBuf>,
    output: Option<PathBuf>,
    env_root: Option<PathBuf>,
    timeout: f64,
    workflow: String,
}

impl Default for CliBuilder {
    fn default() -> Self {
        Self {
            fpa: None,
            accounting: None,
            grants: None,
            output: None,
            env_root: None,
            timeout: 300.0,
            workflow: "all".to_owned(),
        }
    }
}

fn negative_number(token: &str) -> bool {
    let Some(body) = token.strip_prefix('-') else {
        return false;
    };
    !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

fn set_cli_flag(flag: &str, value: &str, builder: &mut CliBuilder) -> Result<(), String> {
    match flag {
        "--fpa" => builder.fpa = Some(PathBuf::from(value)),
        "--accounting" => builder.accounting = Some(PathBuf::from(value)),
        "--grants" => builder.grants = Some(PathBuf::from(value)),
        "--output" => builder.output = Some(PathBuf::from(value)),
        "--environment-root" => builder.env_root = Some(PathBuf::from(value)),
        "--timeout" => {
            builder.timeout = value.parse::<f64>().map_err(|_| {
                format!(
                    "argument --timeout: invalid float value: {}",
                    pytext::repr_os(value)
                )
            })?;
        }
        "--workflow" => {
            if !matches!(
                value,
                "all" | "close-forecast" | "quarter" | "job-cash" | "grant-cash"
            ) {
                return Err(format!(
                    "argument --workflow: invalid choice: {} (choose from 'all', 'close-forecast', 'quarter', 'job-cash', 'grant-cash')",
                    pytext::repr_os(value)
                ));
            }
            builder.workflow = value.to_owned();
        }
        _ => {}
    }
    Ok(())
}

fn split_cli_flag<'a>(
    token: &'a str,
    args: &'a [String],
    idx: &mut usize,
) -> Result<Option<(&'a str, &'a str)>, String> {
    const KNOWN: &[&str] = &[
        "--fpa",
        "--accounting",
        "--grants",
        "--output",
        "--environment-root",
        "--timeout",
        "--workflow",
    ];
    let (flag, explicit) = match token.split_once('=') {
        Some((k, v)) if k.starts_with("--") => (k, Some(v)),
        _ if token.starts_with("--") => (token, None),
        _ => return Ok(None),
    };
    if !KNOWN.contains(&flag) {
        return Ok(None);
    }
    let value = match explicit {
        Some(v) => v,
        None => match args.get(*idx) {
            Some(next) if !next.starts_with('-') || next == "-" || negative_number(next) => {
                *idx += 1;
                next.as_str()
            }
            _ => return Err(format!("argument {flag}: expected one argument")),
        },
    };
    Ok(Some((flag, value)))
}

fn build_cli_args(b: CliBuilder, extras: &[&str]) -> Result<CliArgs, String> {
    if !extras.is_empty() {
        return Err(format!("unrecognized arguments: {}", extras.join(" ")));
    }
    let missing: Vec<&str> = [("--fpa", b.fpa.is_none()), ("--output", b.output.is_none())]
        .into_iter()
        .filter_map(|(n, m)| m.then_some(n))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the following arguments are required: {}",
            missing.join(", ")
        ));
    }
    Ok(CliArgs {
        fpa: b.fpa.unwrap(),
        accounting: b.accounting,
        grants: b.grants,
        output: b.output.unwrap(),
        environment_root: b.env_root,
        timeout: b.timeout,
        workflow: b.workflow,
    })
}

pub(crate) fn parse_cli(args: &[String]) -> Result<Option<CliArgs>, String> {
    let mut b = CliBuilder::default();
    let mut extras = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let token = &args[i];
        i += 1;
        if token == "-h" || token == "--help" {
            return Ok(None);
        }
        match split_cli_flag(token, args, &mut i)? {
            Some((flag, value)) => set_cli_flag(flag, value, &mut b)?,
            None => extras.push(token.as_str()),
        }
    }
    build_cli_args(b, &extras).map(Some)
}
