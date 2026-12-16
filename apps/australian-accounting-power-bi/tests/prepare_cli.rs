// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const MODEL: &str = "australian-accounting-power-bi.SemanticModel/definition/expressions.tmdl";

#[test]
fn the_caller_can_distinguish_usage_declined_input_and_output_refusals() {
    let binary = env!("CARGO_BIN_EXE_power-bi-prepare");
    let usage = Command::new(binary).output().unwrap();
    assert_eq!(usage.status.code(), Some(2));
    assert!(usage.stdout.is_empty() && usage.stderr.starts_with(b"usage: power-bi-prepare "));
    let app = env!("CARGO_MANIFEST_DIR");
    for (input, expected) in [("invalid", 3), (r#"["australian-accounting-power-bi.pbip"]"#, 1)] {
        let mut process = Command::new(binary)
            .args([app, app])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        process.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let result = process.wait_with_output().unwrap();
        assert_eq!(result.status.code(), Some(expected));
        assert!(result.stdout.is_empty());
        assert_eq!(result.stderr.is_empty(), expected == 3);
    }
}

fn fixture(root: &Path) {
    let source = root.join("source");
    let tools = source.join("tools");
    fs::create_dir_all(&tools).unwrap();
    for script in ["prepare_native_project.ps1", "copy_native_project_files.ps1"] {
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tools").join(script),
            tools.join(script),
        )
        .unwrap();
    }
    for (name, bytes) in [
        ("australian-accounting-power-bi.pbip", "{}"),
        ("australian-accounting-power-bi.Report/definition.pbir", "{}"),
        (MODEL, "expression SampleFolder = \"\"\r\n"),
        ("samples/sample-one.csv", "amount\r\n42\r\n"),
    ] {
        let path = source.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fs::write(
        root.join("run.ps1"),
        r#"
$ErrorActionPreference = 'Stop'
if ($env:PBI_TEST_NATIVE -eq '1') {
    function Get-FileHash { throw 'The installed companion must copy and hash the source.' }
}
& "$PSScriptRoot/source/tools/prepare_native_project.ps1" -Destination "$PSScriptRoot/out"
"#,
    )
    .unwrap();
}

fn prepared_bytes(root: &Path, shell: &str, require_native: bool) -> (Vec<u8>, [Vec<u8>; 3]) {
    let output = Command::new(shell)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(root.join("run.ps1"))
        .env_remove("PSModulePath")
        .env("PBI_TEST_NATIVE", if require_native { "1" } else { "0" })
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let files = [
        "source-manifest.json",
        "project/samples/.native-test-copy",
        &format!("project/{MODEL}"),
    ]
    .map(|p| fs::read(root.join("out").join(p)).unwrap());
    (output.stdout, files)
}

#[test]
fn the_preparation_script_uses_the_companion_and_keeps_its_manifest() {
    #[cfg(windows)]
    compare_preparation("powershell.exe");
    if Command::new("pwsh")
        .arg("--version")
        .output()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
    {
        eprintln!("PowerShell 7 is unavailable for the shell integration test");
        return;
    }
    compare_preparation("pwsh");
}

fn compare_preparation(shell: &str) {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("pbi-copier-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fixture(&root);
    let binary = root
        .join("source/target/release")
        .join(format!("power-bi-prepare{}", std::env::consts::EXE_SUFFIX));
    fs::create_dir_all(&binary).unwrap();
    let reference = prepared_bytes(&root, shell, false);
    fs::rename(root.join("out"), root.join("reference")).unwrap();
    fs::remove_dir(&binary).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&binary, b"not executable").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(reference, prepared_bytes(&root, shell, false));
        fs::rename(root.join("out"), root.join("fallback")).unwrap();
        fs::remove_file(&binary).unwrap();
    }
    fs::copy(env!("CARGO_BIN_EXE_power-bi-prepare"), binary).unwrap();
    assert_eq!(reference, prepared_bytes(&root, shell, true));
    fs::remove_dir_all(root).unwrap();
}
