// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Run the two local monthly-close sample commands from the monthly package directory.

#[path = "support/which.rs"]
mod which;

use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const GATEWAY: &str = "elizabeth-anne-alexander";
const ROOT_ENV: &str = "ELIZABETH_ANNE_ALEXANDER_ROOT";
const USAGE: &str = "Usage: close-control-loop [--gateway-root PATH]";

fn gateway_root(monthly: &Path, supplied: Option<&OsStr>) -> PathBuf {
    if let Some(root) = supplied.filter(|root| !root.is_empty()) {
        return root.into();
    }
    env::var_os(ROOT_ENV)
        .filter(|root| !root.is_empty())
        .map_or_else(|| monthly.with_file_name(GATEWAY), PathBuf::from)
}

fn command(name: &str, component: &Path) -> Result<Option<Command>, String> {
    // Pin the selected PATH entry even when it is relative and the child changes directory.
    let executable = |path: PathBuf| {
        std::path::absolute(path)
            .map(Command::new)
            .map_err(|err| err.to_string())
    };
    if let Some(installed) = which::which_on_path(name) {
        return executable(installed).map(Some);
    }
    if !component.join("Cargo.toml").is_file() {
        return Ok(None);
    }
    let cargo = which::which_on_path("cargo").ok_or_else(|| {
        format!(
            "Cargo is required to run {name} from {}.",
            component.display()
        )
    })?;
    let mut cmd = executable(cargo)?;
    cmd.current_dir(component)
        .args(["run", "--locked", "--release", "--bin", name, "--"]);
    Ok(Some(cmd))
}

fn run_stage(command: &mut Command, name: &str, accepted: &[i32]) -> Result<(), String> {
    let status = command.status().map_err(|err| format!("{name}: {err}"))?;
    match status.code() {
        Some(code) if accepted.contains(&code) => Ok(()),
        Some(code) => Err(format!("{name} failed with exit code {code}.")),
        None => Err(format!("{name} failed ({status}).")),
    }
}

fn review(monthly: &Path, gateway: &Path) -> Result<(), String> {
    let samples = gateway
        .join("elizabeth_anne_alexander")
        .join("samples")
        .join("inputs");
    let current = samples.join("sample-tb-2026-06-30.csv");
    let prior = samples.join("sample-tb-2026-05-31.csv");
    if !current.exists() || !prior.exists() {
        return Err(format!(
            "Cannot find the gateway same-FY sample TBs:\n  {}\n  {}\nUse the Accounting Review Pipeline checkout with packages/elizabeth-anne-alexander, or set {ROOT_ENV} to a separate checkout.\nDo not substitute examples/current_trial_balance.csv and examples/prior_trial_balance.csv: that Varrock June/July pair crosses the 1 July financial-year reset and cannot feed the gateway.",
            current.display(),
            prior.display()
        ));
    }
    let parent = monthly
        .ancestors()
        .nth(3)
        .ok_or("Run from the monthly close package directory.")?;
    let output = parent.join("close-control-demo").join("gateway-tb-loop");
    println!("close-control review -> {}", output.display());
    let mut cmd = command("close-control", monthly)?.ok_or_else(|| {
        format!(
            "Cannot find the native close-control crate at {}.",
            monthly.display()
        )
    })?;
    cmd.args(["review", "--current"])
        .arg(current)
        .arg("--prior")
        .arg(prior)
        .arg("--output")
        .arg(output);
    run_stage(&mut cmd, "close-control", &[0, 2])
}

fn run(monthly: &Path, gateway: &Path) -> Result<(), String> {
    review(monthly, gateway)?;
    let Some(mut cmd) = command(GATEWAY, gateway)? else {
        println!(
            "Skipping gateway evaluate: the native executable and Cargo crate are unavailable."
        );
        return Ok(());
    };
    println!(
        "elizabeth-anne-alexander evaluate (bundled package samples/, not close-control examples/)"
    );
    cmd.args([
        "evaluate",
        "--context",
        "samples/contexts/sample-monthly-variance.context.json",
        "--request",
        "samples/requests/sample-revenue-variance.request.json",
        "--policy",
        "policy/demo-policy-v1.json",
        "--out",
        "build/gateway-tb-loop",
    ]);
    run_stage(&mut cmd, "elizabeth-anne-alexander evaluate", &[0])
}

fn entry(args: &[OsString]) -> Result<(), String> {
    let root = match args {
        [] => None,
        [flag] if flag == "-h" || flag == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        [flag, root] if flag == "--gateway-root" => Some(root.as_os_str()),
        _ => return Err(USAGE.into()),
    };
    let monthly = env::current_dir().map_err(|err| err.to_string())?;
    if !monthly.ends_with("packages/monthly-close-control-plane")
        && !monthly.join("examples/close-loop.ps1").is_file()
    {
        return Err("Run from the monthly close package directory.".into());
    }
    run(&monthly, &gateway_root(&monthly, root))
}

fn main() -> ExitCode {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    match entry(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
