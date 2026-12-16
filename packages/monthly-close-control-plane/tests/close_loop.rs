// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#![cfg(feature = "tools")]

#[path = "support/temp.rs"]
mod temp;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture {
    temp: temp::TempDir,
    root: PathBuf,
    monthly: PathBuf,
    gateway: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = temp::TempDir::new();
        // Child processes expand macOS directory links and Windows short names.
        let root = monthly_close_control_plane::pypath::resolve(&temp.0, true).unwrap();
        let packages = root.join("demo checkout").join("packages");
        let monthly = packages.join("monthly-close-control-plane");
        let gateway = packages.join("elizabeth-anne-alexander");
        let bin = temp.join("installed tools");
        fs::create_dir_all(&monthly).unwrap();
        fs::create_dir(&bin).unwrap();
        let samples = gateway.join("elizabeth_anne_alexander/samples/inputs");
        fs::create_dir_all(&samples).unwrap();
        for date in ["06-30", "05-31"] {
            fs::write(samples.join(format!("sample-tb-2026-{date}.csv")), "").unwrap();
        }
        Self {
            temp,
            root,
            monthly,
            gateway,
            bin,
        }
    }

    fn driver(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_close-control-loop"));
        command
            .current_dir(&self.monthly)
            .env("PATH", &self.bin)
            .env("PATHEXT", ".EXE;.CMD")
            .env_remove("ELIZABETH_ANNE_ALEXANDER_ROOT");
        command
    }

    #[cfg(windows)]
    fn windows_script(&self) -> Command {
        let examples = self.monthly.join("examples");
        fs::create_dir_all(&examples).unwrap();
        let script = examples.join("close-loop.ps1");
        fs::write(&script, include_bytes!("../examples/close-loop.ps1")).unwrap();
        let caller = self.root.join("invoke-example.ps1");
        fs::write(&caller, "$global:LASTEXITCODE = 0\nfunction cargo {}\nfunction close-control {}\nSet-Alias elizabeth-anne-alexander Write-Output\n& (Join-Path $PSScriptRoot 'demo checkout/packages/monthly-close-control-plane/examples/close-loop.ps1')\n").unwrap();
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut cmd = Command::new(shell);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "RemoteSigned",
            "-File",
        ])
        .arg(caller)
        .current_dir(&self.root)
        .env("PATH", &self.bin)
        .env("PATHEXT", ".EXE;.CMD")
        .env_remove("ELIZABETH_ANNE_ALEXANDER_ROOT");
        cmd
    }

    fn stub(&self, name: &str, code: u8) {
        #[cfg(windows)]
        fs::write(
            self.bin.join(format!("{name}.cmd")),
            format!("@echo off\r\necho {name}\r\ncd\r\n:args\r\nif \"%~1\"==\"\" exit /b {code}\r\n>&2 echo \"%~1\"\r\nshift\r\ngoto args\r\n"),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = self.bin.join(name);
            fs::write(
                &file,
                format!(
                    "#!/bin/sh\necho {name}\npwd\nprintf '\"%s\"\\n' \"$@\" >&2\nexit {code}\n"
                ),
            )
            .unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

fn check(output: Output, code: i32) -> (String, String) {
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    (String::from_utf8(output.stdout).unwrap(), stderr)
}

fn check_arguments(case: &Fixture, stderr: &str, cargo: bool) {
    let inputs = case
        .gateway
        .join("elizabeth_anne_alexander")
        .join("samples")
        .join("inputs");
    let current = inputs.join("sample-tb-2026-06-30.csv");
    let prior = inputs.join("sample-tb-2026-05-31.csv");
    let output = case.root.join("close-control-demo").join("gateway-tb-loop");
    let mut expected = Vec::new();
    let cargo_args = |name| ["run", "--locked", "--release", "--bin", name, "--"];
    if cargo {
        expected.extend(cargo_args("close-control"));
    }
    expected.extend([
        "review",
        "--current",
        current.to_str().unwrap(),
        "--prior",
        prior.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    if cargo {
        expected.extend(cargo_args("elizabeth-anne-alexander"));
    }
    expected.extend([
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
    let actual: Vec<_> = stderr.lines().map(|arg| arg.trim_matches('"')).collect();
    assert_eq!(actual, expected);
}

#[test]
fn installed_stages_accept_review_and_run_from_monthly() {
    let case = Fixture::new();
    case.stub("close-control", 2);
    case.stub("elizabeth-anne-alexander", 0);
    let (out, err) = check(case.driver().output().unwrap(), 0);
    check_arguments(&case, &err, false);
    let lines: Vec<_> = out.lines().collect();
    assert!(
        lines[0].ends_with(
            case.root
                .join("close-control-demo")
                .join("gateway-tb-loop")
                .to_str()
                .unwrap()
        )
    );
    assert_eq!(lines[1], "close-control");
    assert_eq!(Path::new(lines[2]), case.monthly);
    assert!(lines[3].starts_with("elizabeth-anne-alexander evaluate"));
    assert_eq!(lines[4], "elizabeth-anne-alexander");
    assert_eq!(Path::new(lines[5]), case.monthly);
}

#[test]
fn cargo_stages_run_from_their_own_roots() {
    let case = Fixture::new();
    case.stub("cargo", 0);
    for root in [&case.monthly, &case.gateway] {
        fs::write(root.join("Cargo.toml"), "").unwrap();
    }
    let (out, err) = check(case.driver().output().unwrap(), 0);
    check_arguments(&case, &err, true);
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines[1], "cargo");
    assert_eq!(Path::new(lines[2]), case.monthly);
    assert_eq!(lines[4], "cargo");
    assert_eq!(Path::new(lines[5]), case.gateway);
}

#[test]
fn a_relative_cargo_path_still_works_in_the_gateway_directory() {
    let case = Fixture::new();
    case.stub("cargo", 0);
    for root in [&case.monthly, &case.gateway] {
        fs::write(root.join("Cargo.toml"), "").unwrap();
    }
    let relative = Path::new("installed tools");
    fs::rename(&case.bin, case.monthly.join(relative)).unwrap();
    let (out, _) = check(case.driver().env("PATH", relative).output().unwrap(), 0);
    assert_eq!(Path::new(out.lines().last().unwrap()), case.gateway);
}

#[cfg(unix)]
#[test]
fn interrupted_review_stops_before_gateway() {
    let case = Fixture::new();
    case.stub("close-control", 0);
    fs::write(case.bin.join("close-control"), "#!/bin/sh\nkill -TERM $$\n").unwrap();
    let (out, err) = check(case.driver().output().unwrap(), 1);
    assert!(err.contains("close-control failed (signal"));
    assert!(!out.contains("evaluate"));
}

#[test]
fn failed_review_stops_before_gateway_and_failed_evaluation_is_reported() {
    let case = Fixture::new();
    case.stub("close-control", 1);
    case.stub("elizabeth-anne-alexander", 2);
    let (out, err) = check(case.driver().output().unwrap(), 1);
    assert!(err.contains("close-control failed with exit code 1."));
    assert!(!out.contains("evaluate"));
    case.stub("close-control", 0);
    let (_, err) = check(case.driver().output().unwrap(), 1);
    assert!(err.contains("elizabeth-anne-alexander evaluate failed with exit code 2."));
}

#[test]
fn explicit_root_precedes_environment_and_missing_samples_stop_before_review() {
    let case = Fixture::new();
    case.stub("close-control", 0);
    let missing = case.temp.join("no samples here");
    let (_, err) = check(
        case.driver()
            .env("ELIZABETH_ANNE_ALEXANDER_ROOT", &missing)
            .output()
            .unwrap(),
        1,
    );
    assert!(err.contains("Cannot find the gateway same-FY sample TBs:"));
    let (out, _) = check(
        case.driver()
            .env("ELIZABETH_ANNE_ALEXANDER_ROOT", &missing)
            .arg("--gateway-root")
            .arg(&case.gateway)
            .output()
            .unwrap(),
        0,
    );
    assert!(out.contains("Skipping gateway evaluate:"));
}

#[test]
fn explicit_gateway_does_not_allow_an_unrelated_working_directory() {
    let case = Fixture::new();
    case.stub("close-control", 0);
    let (out, err) = check(
        case.driver()
            .current_dir(&case.gateway)
            .arg("--gateway-root")
            .arg(&case.gateway)
            .output()
            .unwrap(),
        1,
    );
    assert!(out.is_empty());
    assert!(err.contains("Run from the monthly close package directory."));
}

#[cfg(windows)]
#[test]
fn trailing_path_separator_does_not_run_a_local_engine() {
    let case = Fixture::new();
    fs::write(case.monthly.join("close-control.cmd"), "@exit /b 0\r\n").unwrap();
    let mut path = case.bin.as_os_str().to_owned();
    path.push(";");
    let (_, err) = check(case.driver().env("PATH", path).output().unwrap(), 1);
    assert!(err.contains("Cannot find the native close-control crate"));
}

#[test]
fn standalone_script_directory_can_run_the_installed_engines() {
    let case = Fixture::new();
    case.stub("close-control", 0);
    case.stub("elizabeth-anne-alexander", 0);
    let package = case.root.join("standalone").join("monthly").join("demo");
    fs::create_dir_all(package.join("examples")).unwrap();
    fs::write(package.join("examples/close-loop.ps1"), "").unwrap();
    let (out, _) = check(
        case.driver()
            .current_dir(&package)
            .arg("--gateway-root")
            .arg(&case.gateway)
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(Path::new(out.lines().last().unwrap()), package);
}

#[test]
fn help_usage_and_missing_tools() {
    let case = Fixture::new();
    let (help, _) = check(case.driver().arg("--help").output().unwrap(), 0);
    let (_, error) = check(case.driver().arg("--gateway-root").output().unwrap(), 1);
    assert_eq!(help.trim(), error.trim());
    let (_, err) = check(case.driver().output().unwrap(), 1);
    assert!(err.contains("Cannot find the native close-control crate"));
    fs::write(case.monthly.join("Cargo.toml"), "").unwrap();
    let (_, err) = check(case.driver().output().unwrap(), 1);
    assert!(err.contains("Cargo is required to run close-control"));
}

#[cfg(windows)]
#[test]
fn windows_skips_a_missing_gateway_without_building_the_driver() {
    let case = Fixture::new();
    case.stub("close-control", 2);
    case.stub("cargo", 77);
    let mut cmd = case.windows_script();
    fs::write(case.monthly.join("Cargo.toml"), "").unwrap();
    fs::write(case.monthly.join("examples/close_loop.rs"), "").unwrap();
    let (out, _) = check(cmd.output().unwrap(), 0);
    assert!(out.contains("Skipping gateway evaluate:"));
    assert!(!out.lines().any(|line| line == "cargo"));
}

#[cfg(windows)]
#[test]
fn windows_can_build_only_the_gateway_from_a_standalone_checkout() {
    let case = Fixture::new();
    case.stub("close-control", 0);
    case.stub("cargo", 0);
    fs::write(case.gateway.join("Cargo.toml"), "").unwrap();
    let (out, _) = check(case.windows_script().output().unwrap(), 0);
    assert!(out.lines().any(|line| line == "cargo"));
    assert_eq!(Path::new(out.lines().last().unwrap()), case.gateway);
}

#[cfg(windows)]
#[test]
fn windows_runs_installed_applications_despite_shell_shadows() {
    let case = Fixture::new();
    case.stub("close-control", 2);
    case.stub("elizabeth-anne-alexander", 7);
    let (out, err) = check(case.windows_script().output().unwrap(), 1);
    assert!(out.lines().any(|line| line == "elizabeth-anne-alexander"));
    assert!(err.contains("elizabeth-anne-alexander evaluate failed with exit code 7"));
}

#[cfg(windows)]
#[test]
fn windows_source_uses_the_first_cargo_for_each_engine() {
    let case = Fixture::new();
    let mut script = case.windows_script();
    fs::write(case.monthly.join("Cargo.toml"), "").unwrap();
    fs::write(case.monthly.join("examples/close_loop.rs"), "").unwrap();
    fs::write(case.gateway.join("Cargo.toml"), "").unwrap();
    case.stub("cargo", 0);
    let later = case.temp.join("second Cargo");
    fs::create_dir(&later).unwrap();
    fs::write(later.join("cargo.cmd"), "@exit /b 91\r\n").unwrap();
    script.env("PATH", std::env::join_paths([&case.bin, &later]).unwrap());
    let (out, err) = check(script.output().unwrap(), 0);
    assert_eq!(out.lines().filter(|line| *line == "cargo").count(), 2);
    assert_eq!(Path::new(out.lines().last().unwrap()), case.gateway);
    check_arguments(&case, &err, true);
}

#[cfg(windows)]
#[test]
fn windows_runs_the_first_installed_driver_from_a_unicode_directory() {
    let case = Fixture::new();
    let first = case.temp.join("Outils installés");
    fs::create_dir(&first).unwrap();
    fs::write(first.join("close-control-loop.cmd"), "@exit /b 37\r\n").unwrap();
    fs::write(case.bin.join("close-control-loop.cmd"), "@exit /b 91\r\n").unwrap();
    let mut script = case.windows_script();
    script.env("PATH", std::env::join_paths([&first, &case.bin]).unwrap());
    let (out, err) = check(script.output().unwrap(), 1);
    assert!(out.is_empty());
    assert!(err.contains("close-control-loop failed with exit code 37"));
}
