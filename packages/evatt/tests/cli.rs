// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Real binary and real local git; all documents and maps are fabricated.
#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

#[cfg(windows)]
#[path = "../../../tests/support/windows_console.rs"]
mod windows_console;

use std::{
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

const MAP: &str = r#"{"schema_version":1,"entries":[{"value":"Jane Roe","placeholder":"PERSON_01","kind":"person","added":"2026-10-13"}]}"#;
const GIT_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];
/// The system temp directory, resolved as pytest's `tmp_path` is. Windows
/// runners spell TEMP with an 8.3 short name (`RUNNER~1`), which git does not
/// match against the resolved working directory in `GIT_CEILING_DIRECTORIES`.
fn resolved_temp_dir() -> PathBuf {
    let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    match temp.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => temp,
    }
}

struct Repo {
    root: PathBuf,
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Repo {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = resolved_temp_dir().join(format!(
            "evatt-rust-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let repo = Self { root };
        repo.git(&["init", "-q"]);
        repo.put(".gitignore", b"entities.json\n*.triage.md\n*.disclosure.json\n");
        repo.put("entities.json", MAP.as_bytes());
        repo.put("in.md", b"Jane Roe\nTFN: 123456782\n");
        repo
    }
    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    fn put(&self, name: &str, data: &[u8]) {
        std::fs::write(self.path(name), data).unwrap();
    }
    fn get(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.path(name)).unwrap()
    }
    fn seed_outputs_and_snapshot(&self) -> [(&'static str, Vec<u8>); 5] {
        for name in ["out.md", "out.md.manifest.json", "out.md.triage.md"] {
            self.put(name, format!("fabricated previous {name}\n").as_bytes());
        }
        [
            "in.md",
            "entities.json",
            "out.md",
            "out.md.manifest.json",
            "out.md.triage.md",
        ]
        .map(|name| (name, self.get(name)))
    }
    fn configured(&self, mut c: Command) -> Command {
        c.current_dir(&self.root)
            .env("GIT_CONFIG_GLOBAL", self.path("absent-global"))
            .env("GIT_CONFIG_SYSTEM", self.path("absent-system"))
            .env("GIT_CEILING_DIRECTORIES", self.root.parent().unwrap())
            .env("PYTHON_COLORS", "0");
        for name in GIT_ENV {
            c.env_remove(name);
        }
        c
    }
    fn git(&self, args: &[&str]) {
        assert!(
            self.configured(Command::new("git"))
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = self.configured(child_profile::command(env!("CARGO_BIN_EXE_evatt")));
        c.args(args);
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn normal(&self, name: &'static str) -> Vec<&'static str> {
        let mut args = vec![name, "--in", "in.md", "--map", "entities.json"];
        if name != "verify" {
            args.extend(["--out", "out.md"]);
        }
        args
    }
    fn disclosure(&self, name: &str) -> Output {
        self.run(&[
            name,
            "--in",
            "in.md",
            "--map",
            "entities.json",
            "--destination",
            "model:sample",
            "--decision-ref",
            "sample:42",
            if name == "disclosure-record" {
                "--out"
            } else {
                "--record"
            },
            "out.disclosure.json",
        ])
    }
}
fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}
fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Compare raw stream output with CPython's native text-mode line endings.
fn native_output(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

#[test]
fn command_help_wraps_without_requiring_or_changing_workpapers() {
    let repo = Repo::new();
    let original = repo.get("in.md");
    for command in [
        None,
        Some("redact"),
        Some("restore"),
        Some("verify"),
        Some("disclosure-record"),
        Some("disclosure-check"),
    ] {
        let mut args = command.into_iter().collect::<Vec<_>>();
        if command.is_some() {
            args.extend(["--in", "absent-input.md", "--map", "absent-map.json"]);
        }
        args.push("--help");
        let mut rendered = Vec::new();
        for (width, height) in [("20", Some("24")), ("80", Some("24")), ("20", None)] {
            let mut process = repo.command(&args);
            process.env("COLUMNS", width).env_remove("LINES");
            if let Some(height) = height {
                process.env("LINES", height);
            }
            let output = process.output().unwrap();
            assert_eq!(code(&output), 0, "{args:?}: {}", stderr(&output));
            assert!(output.stderr.is_empty());
            let help = String::from_utf8(output.stdout).unwrap();
            assert!(help.starts_with("usage: evatt"), "{help}");
            assert!(help.contains("--help"));
            if let Some(command) = command {
                assert!(help.contains(command));
                assert!(help.contains("--in") && help.contains("--map"));
            } else {
                for command in ["redact", "restore", "verify", "disclosure-record", "disclosure-check"] {
                    assert!(help.contains(command));
                }
            }
            rendered.push(help);
        }
        assert_ne!(rendered[0], rendered[1], "{args:?} did not respect COLUMNS");
        assert_eq!(rendered[0], rendered[2], "{args:?} ignored COLUMNS without LINES");
    }
    assert_eq!(repo.get("in.md"), original);
    assert_eq!(repo.get("entities.json"), MAP.as_bytes());
    assert!(!repo.path("out.md").exists());
    assert!(!repo.path("out.md.manifest.json").exists());
}

#[cfg(windows)]
#[test]
fn real_console_uses_native_width_and_colours_on_both_streams() {
    windows_console::check(
        "real_console_uses_native_width_and_colours_on_both_streams",
        env!("CARGO_BIN_EXE_evatt"),
        80,
        &[
            windows_console::Case {
                name: "help",
                args: &["--help"],
                expected: include_str!("fixtures/cli/main-help80.txt"),
                exit_code: 0,
                colour: true,
            },
            windows_console::Case {
                name: "usage",
                args: &[],
                expected: include_str!("fixtures/cli/main-required80.txt"),
                exit_code: 1,
                colour: true,
            },
        ],
    );
}

#[test]
fn help_colour_respects_python_and_terminal_environment_precedence() {
    let repo = Repo::new();
    let cases: &[(&[(&str, &str)], bool)] = &[
        (&[("PYTHON_COLORS", "1"), ("NO_COLOR", "1"), ("TERM", "dumb")], true),
        (&[("PYTHON_COLORS", "0"), ("FORCE_COLOR", "1")], false),
        (&[("NO_COLOR", "1"), ("FORCE_COLOR", "1")], false),
        (&[("NO_COLOR", ""), ("FORCE_COLOR", "1"), ("TERM", "dumb")], true),
        (&[("FORCE_COLOR", ""), ("TERM", "dumb")], false),
        (&[("TERM", "xterm")], false),
    ];
    for (variables, expected_colour) in cases {
        let mut command = repo.command(&["--help"]);
        for name in ["PYTHON_COLORS", "NO_COLOR", "FORCE_COLOR", "TERM"] {
            command.env_remove(name);
        }
        for (name, value) in *variables {
            command.env(name, value);
        }
        let output = command.output().unwrap();
        assert_eq!(code(&output), 0);
        assert!(output.stderr.is_empty());
        assert_eq!(
            output.stdout.windows(2).any(|pair| pair == b"\x1b["),
            *expected_colour,
            "{variables:?}"
        );
    }
}

#[test]
fn abbreviated_and_explicit_arguments_preserve_redaction_and_usage_errors() {
    let repo = Repo::new();
    for arguments in [
        ["redact", "--i", "in.md", "--m", "entities.json", "--o", "out.md"].as_slice(),
        ["redact", "--in=in.md", "--map=entities.json", "--out=out.md"].as_slice(),
    ] {
        let output = repo.run(arguments);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert_eq!(repo.get("out.md"), b"PERSON_01\nTFN: TFN_01\n");
        assert!(repo.path("out.md.manifest.json").is_file());
    }
    for arguments in [
        ["--vers=x"].as_slice(),
        ["--hel=x"].as_slice(),
        ["-h=x"].as_slice(),
        ["--", "redact"].as_slice(),
        ["redact", "--help=x"].as_slice(),
    ] {
        let output = repo.run(arguments);
        assert_eq!(code(&output), 1, "{arguments:?}");
        assert!(output.stdout.is_empty());
        assert!(stderr(&output).contains("error:"), "{arguments:?}: {}", stderr(&output));
    }
    let attached_help = repo.run(&["-hfoo"]);
    assert_eq!(code(&attached_help), 0);
    assert!(attached_help.stderr.is_empty());
    assert_eq!(attached_help.stdout, repo.run(&["--help"]).stdout);
    assert_eq!(repo.get("in.md"), b"Jane Roe\nTFN: 123456782\n");
    assert_eq!(repo.get("entities.json"), MAP.as_bytes());
}

#[test]
fn clean_halt_and_round_trip_keep_manifest_and_leftovers() {
    let repo = Repo::new();
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 0);
    assert_eq!(repo.get("out.md"), b"PERSON_01\nTFN: TFN_01\n");
    assert!(repo.path("out.md.manifest.json").is_file());
    repo.put("in.md", &repo.get("out.md"));
    assert_eq!(code(&repo.run(&repo.normal("verify"))), 0);
    assert_eq!(code(&repo.run(&repo.normal("restore"))), 0);
    assert_eq!(repo.get("out.md"), b"Jane Roe\nTFN: TFN_01\n");
    repo.put("in.md", b"jane@example.com\nJohn Smith\n");
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 2);
    assert!(!repo.path("out.md").exists());
    assert!(!repo.path("out.md.manifest.json").exists());
    let triage = String::from_utf8(repo.get("out.md.triage.md")).unwrap();
    assert!(triage.contains("**John Smith** (name, line 2)"));
    assert!(!triage.contains("jane@example.com"));
    repo.put("in.md", b"Jane Roe\r\n");
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 0);
    assert_eq!(repo.get("out.md"), b"PERSON_01\r\n");
    assert!(!repo.path("out.md.triage.md").exists());
}

#[test]
fn filesystem_failures_and_unguarded_triage_clear_only_required_stale_files() {
    let repo = Repo::new();
    repo.put(".gitignore", b"entities.json\n");
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 0);
    repo.put("in.md", b"John Smith");
    let output = repo.run(&repo.normal("redact"));
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).contains("the triage file must never be committed"));
    assert!(!repo.path("out.md").exists());
    assert!(!repo.path("out.md.manifest.json").exists());
    assert!(!repo.path("out.md.triage.md").exists());
    std::fs::create_dir(repo.path("out.md")).unwrap();
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 1);
    assert!(!repo.path("out.md.triage.md").exists());
    std::fs::remove_dir(repo.path("out.md")).unwrap();
    repo.put("in.md", b"Jane Roe");
    std::fs::create_dir(repo.path("out.md.manifest.json")).unwrap();
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 1);
    assert!(!repo.path("out.md").exists());
    repo.put("blocked", b"not a directory");
    assert_eq!(
        code(&repo.run(&[
            "restore",
            "--in",
            "in.md",
            "--map",
            "entities.json",
            "--out",
            "blocked/out.md"
        ])),
        1
    );
}

#[test]
fn git_precedence_tracking_excludes_and_six_overrides_are_preserved() {
    let repo = Repo::new();
    repo.put(".gitignore", b"entities.json\n!entities.json\n");
    assert_eq!(code(&repo.run(&repo.normal("verify"))), 1);
    repo.put(".gitignore", b"*.triage.md\n");
    repo.put(".git/info/exclude", b"entities.json\n");
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 0);
    let mut command = repo.command(&repo.normal("verify"));
    for name in GIT_ENV {
        command.env(name, repo.path("absent"));
    }
    assert_eq!(code(&command.output().unwrap()), 2);
    repo.git(&["add", "-f", "entities.json"]);
    let output = repo.run(&repo.normal("verify"));
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).contains("git already tracks it"));
}

#[test]
fn collisions_include_hardlinks_and_derived_paths_before_any_mutation() {
    for name in ["entities.json", "in.md"] {
        let repo = Repo::new();
        std::fs::hard_link(repo.path(name), repo.path("out.md")).unwrap();
        let before = repo.get(name);
        assert_eq!(code(&repo.run(&repo.normal("redact"))), 1);
        assert_eq!(repo.get(name), before);
    }
    for name in ["out.md.manifest.json", "out.md.triage.md"] {
        let repo = Repo::new();
        repo.put("out.md", b"fabricated previous output");
        std::fs::hard_link(repo.path("out.md"), repo.path(name)).unwrap();
        assert_eq!(code(&repo.run(&repo.normal("redact"))), 1);
        assert_eq!(repo.get("out.md"), b"fabricated previous output");
    }
}

#[test]
fn invalid_utf8_input_and_maps_preserve_every_existing_artifact() {
    let cases: &[(&str, &[u8], &str)] = &[
        ("in.md", b"\xff", "byte 0xff in position 0: invalid start byte"),
        (
            "in.md",
            b"\xe2\x28\xa1",
            "byte 0xe2 in position 0: invalid continuation byte",
        ),
        ("in.md", b"\xe2", "byte 0xe2 in position 0: unexpected end of data"),
        ("in.md", b"\xe2\x82", "bytes in position 0-1: unexpected end of data"),
        (
            "entities.json",
            b"\xe2\x82",
            "bytes in position 0-1: unexpected end of data",
        ),
    ];
    for &(path, bytes, diagnostic) in cases {
        let repo = Repo::new();
        for name in ["out.md", "out.md.manifest.json", "out.md.triage.md"] {
            repo.put(name, name.as_bytes());
        }
        repo.put(path, bytes);
        let before = [
            "in.md",
            "entities.json",
            "out.md",
            "out.md.manifest.json",
            "out.md.triage.md",
        ]
        .map(|name| (name, repo.get(name)));
        let output = repo.run(&repo.normal("redact"));
        assert_eq!(code(&output), 1, "{path}: {diagnostic}");
        assert!(output.stdout.is_empty());
        assert_eq!(
            stderr(&output),
            native_output(&format!("error: 'utf-8' codec can't decode {diagnostic}\n"))
        );
        for (name, expected) in before {
            assert_eq!(repo.get(name), expected, "{name}");
        }
    }
}

#[test]
fn malformed_entity_map_json_preserves_every_existing_artifact() {
    let cases = [
        (
            "{".to_owned(),
            "cannot read entity map entities.json: Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
        ),
        (
            "{\r\n\r?".to_owned(),
            "cannot read entity map entities.json: Expecting property name enclosed in double quotes: line 3 column 1 (char 3)",
        ),
        (
            "1".repeat(4301),
            "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; use sys.set_int_max_str_digits() to increase the limit",
        ),
    ];
    for (map, diagnostic) in cases {
        let repo = Repo::new();
        repo.put("entities.json", map.as_bytes());
        let before = repo.seed_outputs_and_snapshot();
        let output = repo.run(&repo.normal("redact"));
        assert_eq!(code(&output), 1);
        assert!(output.stdout.is_empty());
        assert_eq!(stderr(&output), native_output(&format!("error: {diagnostic}\n")));
        for (name, bytes) in before {
            assert_eq!(repo.get(name), bytes, "{name}");
        }
    }
}

#[test]
fn git_lookup_skips_directories_and_preserves_existing_artifacts() {
    let repo = Repo::new();
    let before = repo.seed_outputs_and_snapshot();
    let expected = repo.run(&repo.normal("verify"));
    assert_eq!(code(&expected), 2);
    let directory = repo.path("git-search");
    std::fs::create_dir(&directory).unwrap();
    let name = if cfg!(windows) { "git.EXE" } else { "git" };
    let obstruction = directory.join(name);
    std::fs::create_dir(&obstruction).unwrap();
    let original = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(std::iter::once(directory).chain(std::env::split_paths(&original))).unwrap();
    let mut command = repo.command(&repo.normal("verify"));
    command.env("PATH", path);
    #[cfg(windows)]
    command.env("PATHEXT", ".EXE");
    let output = command.output().unwrap();
    assert_eq!(code(&output), 2);
    assert_eq!(output.stdout, expected.stdout);
    assert_eq!(output.stderr, expected.stderr);
    assert!(obstruction.is_dir());
    for (name, bytes) in before {
        assert_eq!(repo.get(name), bytes, "{name}");
    }
}

#[cfg(unix)]
#[test]
fn git_timeout_preserves_files_and_redaction_can_retry() {
    use std::os::unix::fs::PermissionsExt;

    let repo = Repo::new();
    let before = repo.seed_outputs_and_snapshot();
    let search = repo.path("git-search");
    std::fs::create_dir(&search).unwrap();
    let git = search.join("git");
    // Replace the shell so the timeout has only one process to stop.
    std::fs::write(&git, b"#!/bin/sh\nexec sleep 120\n").unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o700)).unwrap();
    let original = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(std::iter::once(search).chain(std::env::split_paths(&original))).unwrap();

    let output = repo.command(&repo.normal("redact")).env("PATH", path).output().unwrap();
    assert_eq!(code(&output), 1);
    assert!(output.stdout.is_empty());
    let error = stderr(&output);
    assert!(
        error.starts_with("error: cannot ask git about entities.json in "),
        "{error}"
    );
    assert!(
        error.contains("', 'ls-files', '--error-unmatch', '--', 'entities.json']' timed out after 30 seconds"),
        "{error}"
    );
    assert!(
        error.ends_with("; put git on PATH and re-run once the repository is idle\n"),
        "{error}"
    );
    for (name, bytes) in before {
        assert_eq!(repo.get(name), bytes, "{name}");
    }

    let retry = repo.run(&repo.normal("redact"));
    assert_eq!(code(&retry), 0, "{}", stderr(&retry));
    assert_eq!(repo.get("out.md"), b"PERSON_01\nTFN: TFN_01\n");
    let checked = repo.run(&["verify", "--in", "out.md", "--map", "entities.json"]);
    assert_eq!(code(&checked), 0, "{}", stderr(&checked));
}

#[cfg(windows)]
#[test]
fn missing_and_undecodable_windows_pathext_keep_lookup_contracts() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let repo = Repo::new();
    let before = repo.seed_outputs_and_snapshot();
    let expected = repo.run(&repo.normal("verify"));
    assert_eq!(code(&expected), 2);
    let mut command = repo.command(&repo.normal("verify"));
    let output = command.env_remove("PATHEXT").output().unwrap();
    assert_eq!(code(&output), 2);
    assert_eq!(output.stdout, expected.stdout);
    assert_eq!(output.stderr, expected.stderr);
    let mut command = repo.command(&repo.normal("verify"));
    let output = command.env("PATHEXT", OsString::from_wide(&[0xD800])).output().unwrap();
    assert_eq!(code(&output), 1);
    assert!(output.stdout.is_empty());
    assert!(stderr(&output).contains("git is not on PATH"));
    for (name, bytes) in before {
        assert_eq!(repo.get(name), bytes, "{name}");
    }
}

#[test]
fn recursive_output_directory_conflicts_preserve_existing_artifacts() {
    let repo = Repo::new();
    let before = repo.seed_outputs_and_snapshot();
    repo.put("occupied", b"fabricated directory-conflict sentinel\n");
    let target = repo.path("missing/../occupied/child/output.md");
    let error = evatt::files::write(&target, "fabricated replacement\n", "\n").unwrap_err();
    #[cfg(unix)]
    {
        assert_eq!(
            error,
            format!(
                "[Errno 17] File exists: '{}'",
                evatt::files::text(&repo.path("missing/../occupied"))
            )
        );
        assert!(repo.path("missing").is_dir());
    }
    #[cfg(windows)]
    {
        assert!(error.starts_with("[WinError "), "{error}");
        assert!(error.contains("occupied"), "{error}");
    }
    assert!(!target.exists());
    assert_eq!(repo.get("occupied"), b"fabricated directory-conflict sentinel\n");
    for (name, bytes) in before {
        assert_eq!(repo.get(name), bytes, "{name}");
    }
}

#[test]
fn record_path_propagates_real_filesystem_errors_without_changing_artifacts() {
    let repo = Repo::new();
    repo.put("in.md", b"Plain workpaper.\n");
    let before = repo.seed_outputs_and_snapshot();
    repo.put("occupied", b"fabricated record-path sentinel\n");
    #[cfg(unix)]
    let name = "occupied/child";
    #[cfg(windows)]
    let name = "bad|record.disclosure.json";
    let path = repo.path(name);
    #[cfg(unix)]
    {
        assert_eq!(
            evatt::files::record_path(&path).unwrap_err(),
            format!("[Errno 20] Not a directory: '{}'", path.display())
        );
    }
    #[cfg(windows)]
    {
        let error = evatt::files::record_path(&path).unwrap_err();
        assert!(error.starts_with("[WinError 123]"), "{error}");
        assert!(error.contains(name), "{error}");
    }
    let refused = repo.run(&[
        "disclosure-record",
        "--in",
        "in.md",
        "--map",
        "entities.json",
        "--destination",
        "model:sample",
        "--decision-ref",
        "sample:42",
        "--out",
        name,
    ]);
    assert_eq!(code(&refused), 1);
    assert!(refused.stdout.is_empty());
    assert_eq!(
        stderr(&refused),
        native_output("error: cannot read or create disclosure files; existing files are never overwritten\n")
    );
    assert_eq!(repo.get("occupied"), b"fabricated record-path sentinel\n");
    for (name, bytes) in before {
        assert_eq!(repo.get(name), bytes, "{name}");
    }
}

#[cfg(windows)]
#[test]
fn windows_record_paths_refuse_real_file_and_directory_links() {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let repo = Repo::new();
    let before = repo.seed_outputs_and_snapshot();
    std::fs::create_dir(repo.path("records")).unwrap();
    repo.put("records/record.json", b"fabricated disclosure evidence\n");
    let file_link = repo.path("file-link.json");
    let directory_link = repo.path("directory-link");
    symlink_file(repo.path("records/record.json"), &file_link).unwrap();
    symlink_dir(repo.path("records"), &directory_link).unwrap();
    for (link, record) in [
        (&file_link, file_link.clone()),
        (&directory_link, directory_link.join("record.json")),
    ] {
        let target = std::fs::read_link(link).unwrap();
        assert_eq!(
            evatt::files::record_path(&record).unwrap_err(),
            "disclosure record paths must not use links"
        );
        assert_eq!(std::fs::read_link(link).unwrap(), target);
        assert!(std::fs::symlink_metadata(link).unwrap().file_type().is_symlink());
        assert_eq!(repo.get("records/record.json"), b"fabricated disclosure evidence\n");
    }
    for (name, bytes) in before {
        assert_eq!(repo.get(name), bytes, "{name}");
    }
}

#[test]
fn malformed_entity_dates_and_kinds_preserve_input_and_existing_output() {
    for (old, value, diagnostic) in [
        (
            "\"2026-10-13\"",
            "null",
            "entity added date must be YYYY-MM-DD, got None",
        ),
        (
            "\"2026-10-13\"",
            "\"2026-1x-13\"",
            "entity added date must be YYYY-MM-DD, got '2026-1x-13'",
        ),
        (
            "\"2026-10-13\"",
            "{\"sample\":[null,false,1]}",
            "entity added date must be YYYY-MM-DD, got {'sample': [None, False, 1]}",
        ),
        (
            "\"person\"",
            "{\"sample\":[null,false,1]}",
            "unknown entity kind {'sample': [None, False, 1]}",
        ),
    ] {
        let repo = Repo::new();
        let map = MAP.replace(old, value);
        repo.put("entities.json", map.as_bytes());
        repo.put("out.md", b"fabricated previous output\r\n");
        let input = repo.get("in.md");
        let output = repo.run(&repo.normal("restore"));
        assert_eq!(code(&output), 1);
        assert!(output.stdout.is_empty());
        assert_eq!(stderr(&output), native_output(&format!("error: {diagnostic}\n")));
        assert_eq!(repo.get("in.md"), input);
        assert_eq!(repo.get("entities.json"), map.as_bytes());
        assert_eq!(repo.get("out.md"), b"fabricated previous output\r\n");
    }
}

#[test]
fn restore_creates_missing_output_parents_and_preserves_original_line_endings() {
    let repo = Repo::new();
    repo.put("in.md", b"PERSON_01\r\n");
    let relative = PathBuf::from("new").join("deep").join("restored.md");
    let output = repo.run(&[
        "restore",
        "--in",
        "in.md",
        "--map",
        "entities.json",
        "--out",
        relative.to_str().unwrap(),
    ]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        native_output(&format!("wrote {}\n", relative.display()))
    );
    assert_eq!(std::fs::read(repo.root.join(&relative)).unwrap(), b"Jane Roe\r\n");
    assert_eq!(repo.get("in.md"), b"PERSON_01\r\n");
    assert_eq!(repo.get("entities.json"), MAP.as_bytes());
    assert!(!repo.root.join(relative.with_extension("md.manifest.json")).exists());
    assert!(!repo.root.join(relative.with_extension("md.triage.md")).exists());
}

#[test]
fn disclosure_findings_refuse_before_touching_an_existing_record() {
    let repo = Repo::new();
    repo.put("out.disclosure.json", b"fabricated previous record\n");
    let input = repo.get("in.md");
    let output = repo.disclosure("disclosure-record");
    assert_eq!(code(&output), 2);
    assert!(output.stdout.is_empty());
    assert_eq!(
        stderr(&output),
        native_output("refused: the disclosure payload has verifier findings\n")
    );
    assert_eq!(repo.get("out.disclosure.json"), b"fabricated previous record\n");
    assert_eq!(repo.get("in.md"), input);
    assert_eq!(repo.get("entities.json"), MAP.as_bytes());
}

#[test]
fn disclosure_records_cannot_replace_the_payload_map_or_redaction_artifacts() {
    for path in ["in.md", "entities.json", "in.md.manifest.json", "in.md.triage.md"] {
        let repo = Repo::new();
        let mut ignored = repo.get(".gitignore");
        ignored.extend_from_slice(b"in.md\nin.md.manifest.json\n");
        repo.put(".gitignore", &ignored);
        repo.git(&["check-ignore", "-q", path]);
        repo.put("in.md", b"PERSON_01\n");
        for name in ["in.md.manifest.json", "in.md.triage.md"] {
            repo.put(name, name.as_bytes());
        }
        let before =
            ["in.md", "entities.json", "in.md.manifest.json", "in.md.triage.md"].map(|name| (name, repo.get(name)));
        let output = repo.run(&[
            "disclosure-record",
            "--in",
            "in.md",
            "--map",
            "entities.json",
            "--destination",
            "model:sample",
            "--decision-ref",
            "sample:42",
            "--out",
            path,
        ]);
        assert_eq!(code(&output), 1, "{path}");
        assert!(output.stdout.is_empty());
        assert_eq!(
            stderr(&output),
            native_output("error: invalid disclosure input or record path; use local ignored, untracked records\n")
        );
        for (name, expected) in before {
            assert_eq!(repo.get(name), expected, "{name}");
        }
    }
}

#[test]
fn verify_reports_the_original_line_of_numbers_crossing_list_markers() {
    for (input, expected) in [
        (
            "tfn: 1234567\n82. next",
            "number: line 1\n1 finding(s); this file is not ready to send\n",
        ),
        (
            "tfn: 1234567\n82. next\ntfn: 1234567\n82. next",
            "number: line 1\nnumber: line 3\n2 finding(s); this file is not ready to send\n",
        ),
    ] {
        let repo = Repo::new();
        repo.put("in.md", input.as_bytes());
        let output = repo.run(&repo.normal("verify"));
        assert_eq!(code(&output), 2);
        assert!(output.stderr.is_empty());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), native_output(expected));
        assert_eq!(repo.get("in.md"), input.as_bytes());
        assert_eq!(repo.get("entities.json"), MAP.as_bytes());
        assert!(!repo.path("out.md").exists());
    }
}

#[test]
fn disclosure_is_private_exclusive_versioned_and_bound_to_unchanged_bytes() {
    let repo = Repo::new();
    repo.put("in.md", b"PERSON_01\r\n");
    assert_eq!(code(&repo.disclosure("disclosure-record")), 0);
    let record = repo.get("out.disclosure.json");
    assert!(
        String::from_utf8(record.clone())
            .unwrap()
            .contains("\"tool_version\": \"1.0.0\"")
    );
    assert_eq!(code(&repo.disclosure("disclosure-check")), 0);
    assert_eq!(code(&repo.disclosure("disclosure-record")), 1);
    assert_eq!(repo.get("out.disclosure.json"), record);
    repo.put("in.md", b"PERSON_01\n");
    assert_eq!(code(&repo.disclosure("disclosure-check")), 2);
    repo.put("in.md", b"PERSON_01\r\n");
    let old = String::from_utf8(record)
        .unwrap()
        .replace("\"tool_version\": \"1.0.0\"", "\"tool_version\": \"0.2.0\"");
    repo.put("out.disclosure.json", old.as_bytes());
    assert_eq!(code(&repo.disclosure("disclosure-check")), 2);
    repo.put("out.disclosure.json", b"{\"Sample Sensitive Sentinel\":NaN}");
    let output = repo.disclosure("disclosure-check");
    assert_eq!(code(&output), 1);
    assert!(!stderr(&output).contains("Sensitive"));
    for argv in [
        vec!["--dest", "Sample Sensitive Sentinel"],
        vec!["disclosure-reocrd", "--decision", "Sample Sensitive Sentinel"],
        vec!["disclosure-record", "--d", "Sample Sensitive Sentinel"],
    ] {
        let output = repo.run(&argv);
        assert_eq!(code(&output), 1);
        assert!(stderr(&output).contains("invalid disclosure arguments"));
        assert!(!stderr(&output).contains("Sensitive"));
    }
}

#[test]
fn disclosure_refuses_an_invalid_entity_map_without_changing_evidence() {
    let repo = Repo::new();
    let payload = b"PERSON_01\n";
    repo.put("in.md", payload);
    assert_eq!(code(&repo.disclosure("disclosure-record")), 0);
    let record = repo.get("out.disclosure.json");
    let invalid_map = b"Sample Sensitive Sentinel: {";
    repo.put("entities.json", invalid_map);

    for command in ["disclosure-record", "disclosure-check"] {
        let output = repo.disclosure(command);
        assert_eq!(code(&output), 1, "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            stderr(&output),
            native_output("error: cannot use entity map; it must be valid, ignored and untracked\n")
        );
        assert_eq!(repo.get("out.disclosure.json"), record);
        assert_eq!(repo.get("in.md"), payload);
        assert_eq!(repo.get("entities.json"), invalid_map);
    }
}

#[test]
fn disclosure_check_reports_a_missing_record_without_creating_it() {
    let repo = Repo::new();
    let payload = b"PERSON_01\n";
    repo.put("in.md", payload);

    let output = repo.disclosure("disclosure-check");
    assert_eq!(code(&output), 1, "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        stderr(&output),
        native_output("error: cannot read or create disclosure files; existing files are never overwritten\n")
    );
    assert!(!repo.path("out.disclosure.json").exists());
    assert_eq!(repo.get("in.md"), payload);
    assert_eq!(repo.get("entities.json"), MAP.as_bytes());
}

#[test]
fn surrogate_restore_leaves_the_same_empty_file_and_one_error_line() {
    let repo = Repo::new();
    repo.put("in.md", b"PERSON_01");
    repo.put("entities.json", MAP.replace("Jane Roe", r"Jane \ud800Roe").as_bytes());
    let output = repo.run(&repo.normal("restore"));
    assert_eq!(code(&output), 1);
    assert_eq!(repo.get("out.md"), b"");
    assert_eq!(stderr(&output).lines().count(), 1);
    assert!(stderr(&output).starts_with("error: "));
    assert_eq!(code(&repo.run(&repo.normal("verify"))), 0);
}

#[cfg(unix)]
#[test]
fn record_static_links_missing_dotdot_and_fifo_are_refused() {
    use std::os::unix::fs::symlink;
    let repo = Repo::new();
    repo.put("in.md", b"PERSON_01");
    std::fs::create_dir(repo.path("records")).unwrap();
    symlink("records", repo.path("linked")).unwrap();
    for path in ["linked/out.disclosure.json", "missing/../linked/../out.disclosure.json"] {
        let output = repo.run(&[
            "disclosure-record",
            "--in",
            "in.md",
            "--map",
            "entities.json",
            "--destination",
            "model:sample",
            "--decision-ref",
            "sample:42",
            "--out",
            path,
        ]);
        assert_eq!(code(&output), 1);
        assert!(!repo.path("missing").exists());
    }
    assert_eq!(code(&repo.disclosure("disclosure-record")), 0);
    std::fs::hard_link(repo.path("out.disclosure.json"), repo.path("alias.disclosure.json")).unwrap();
    assert_eq!(code(&repo.disclosure("disclosure-check")), 1);
    std::fs::remove_file(repo.path("alias.disclosure.json")).unwrap();
    std::fs::remove_file(repo.path("out.disclosure.json")).unwrap();
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(repo.path("out.disclosure.json").as_os_str().as_bytes()).unwrap();
    // SAFETY: the path is NUL terminated and refers only to this fabricated test directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    assert_eq!(code(&repo.disclosure("disclosure-check")), 1);
}

#[cfg(unix)]
#[test]
fn relative_git_path_is_pinned_before_changing_to_the_map_directory() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    std::fs::create_dir(repo.path("bin")).unwrap();
    std::fs::create_dir(repo.path("nested")).unwrap();
    repo.put("nested/entities.json", MAP.as_bytes());
    repo.put(
        "bin/git",
        b"#!/bin/sh\ncase $1 in ls-files) exit 1;; check-ignore) exit 0;; esac\nexit 3\n",
    );
    std::fs::set_permissions(repo.path("bin/git"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = repo
        .command(&["verify", "--in", "in.md", "--map", "nested/entities.json"])
        .env("PATH", "bin")
        .output()
        .unwrap();
    assert_eq!(code(&output), 2);
    let missing = repo
        .command(&repo.normal("verify"))
        .env("PATH", repo.path("no-bin"))
        .output()
        .unwrap();
    assert_eq!(code(&missing), 1);
    assert!(stderr(&missing).contains("git is not on PATH"));
}

#[test]
fn wide_triage_shares_one_context_and_quotes_it_once() {
    let repo = Repo::new();
    let text = (10000000..10002000)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(";");
    repo.put("in.md", format!("{text}\nJohn Smith\n").as_bytes());
    assert_eq!(code(&repo.run(&repo.normal("redact"))), 2);
    let triage = String::from_utf8(repo.get("out.md.triage.md")).unwrap();
    let quoted: Vec<_> = triage.lines().filter_map(|line| line.strip_prefix("  > ")).collect();
    assert_eq!(quoted, [text.as_str(), "John Smith"]);
    let found = evatt::redact::residual(&text).unwrap();
    assert!(
        found
            .iter()
            .all(|u| std::sync::Arc::ptr_eq(&found[0].context, &u.context))
    );
}

#[cfg(unix)]
fn closed_pipe() -> std::process::Stdio {
    // Prevent a concurrently spawned test process from holding the reader open.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    std::process::Stdio::from(writer)
}

#[cfg(unix)]
#[test]
fn closed_pipes_keep_buffered_and_argparse_unbuffered_exit_codes() {
    let repo = Repo::new();
    for (unbuffered, expected, message) in [("0", 120, "error: cannot flush CLI diagnostic\n"), ("1", 0, "")] {
        let output = repo
            .command(&["--version"])
            .env("PYTHONUNBUFFERED", unbuffered)
            .stdout(closed_pipe())
            .output()
            .unwrap();
        assert_eq!(code(&output), expected);
        assert_eq!(stderr(&output), message);
    }
    for (unbuffered, expected) in [("0", 120), ("1", 1)] {
        let output = repo
            .command(&[])
            .env("PYTHONUNBUFFERED", unbuffered)
            .stderr(closed_pipe())
            .output()
            .unwrap();
        assert_eq!(code(&output), expected);
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn stream_settings_cpython_refuses_at_start_up_write_nothing() {
    let repo = Repo::new();
    let cases: [&[(&str, &str)]; 8] = [
        &[("PYTHONUTF8", "2"), ("PYTHONIOENCODING", "utf-8")],
        &[("PYTHONUTF8", "2"), ("PYTHONIOENCODING", "utf-8:strict")],
        &[("PYTHONUTF8", "2"), ("PYTHONIOENCODING", "cp1252")],
        &[("PYTHONIOENCODING", "bogus")],
        // CPython drops the non-ASCII letter and looks up "asci", which fails.
        &[("PYTHONIOENCODING", "asci\u{130}")],
        // Handlers not implemented here are refused before any command runs.
        &[("PYTHONIOENCODING", "ascii:xmlcharrefreplace")],
        &[("PYTHONIOENCODING", "utf-8:namereplace")],
        &[("PYTHONIOENCODING", "utf-8:bogus")],
    ];
    for env in cases {
        for args in [vec!["--version"], repo.normal("redact")] {
            let mut command = repo.command(&args);
            command.envs(env.iter().copied());
            let output = command.output().unwrap();
            assert_eq!(code(&output), 1, "{env:?} {args:?}");
            assert!(output.stdout.is_empty(), "{env:?} {args:?}");
            assert!(
                stderr(&output).starts_with("error: unsupported stream encoding"),
                "{env:?}"
            );
            assert!(!repo.path("out.md").exists() && !repo.path("out.md.manifest.json").exists());
        }
    }
}

#[test]
fn every_implemented_stdout_error_handler_starts_normally() {
    let repo = Repo::new();
    let plain = repo.run(&["--version"]);
    assert_eq!(code(&plain), 0);
    for handler in [
        "strict",
        "surrogateescape",
        "surrogatepass",
        "ignore",
        "replace",
        "backslashreplace",
    ] {
        let output = repo
            .command(&["--version"])
            .env("PYTHONIOENCODING", format!("utf-8:{handler}"))
            .output()
            .unwrap();
        assert_eq!(code(&output), 0, "{handler}");
        assert_eq!(output.stdout, plain.stdout, "{handler}");
    }
}

#[cfg(unix)]
#[test]
fn undecodable_python_variables_refuse_and_pathext_is_ignored_on_posix() {
    use std::os::unix::ffi::OsStringExt;
    let repo = Repo::new();
    let raw = |bytes: &[u8]| std::ffi::OsString::from_vec(bytes.to_vec());
    for (name, value) in [
        ("PYTHONUTF8", raw(b"\xff")),
        ("PYTHONIOENCODING", raw(b"bogus\xff")),
        ("PYTHONIOENCODING", raw(b"utf-8\xff")),
        ("PYTHONIOENCODING", raw(b"utf-8:\xff")),
    ] {
        let mut command = repo.command(&repo.normal("redact"));
        command.env(name, &value);
        let output = command.output().unwrap();
        assert_eq!(code(&output), 1, "{name}");
        assert!(!repo.path("out.md").exists(), "{name}");
    }
    let mut command = repo.command(&repo.normal("verify"));
    command.env("PATHEXT", raw(b"\xff"));
    assert_eq!(code(&command.output().unwrap()), 2);
    // CPython prints locale coercion warnings to stderr under this setting.
    let mut command = repo.command(&repo.normal("redact"));
    command.env("PYTHONCOERCECLOCALE", "warn");
    assert_eq!(code(&command.output().unwrap()), 1);
    assert!(!repo.path("out.md").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn c_locale_requires_coercion_when_utf8_mode_is_disabled() {
    let repo = Repo::new();
    for (all, utf8_mode, coerce, expected) in [
        ("", "0", "1", 0),
        ("", "0", "0", 1),
        ("C", "0", "1", 1),
        ("C", "1", "1", 0),
    ] {
        let output = repo
            .command(&["--help"])
            .env("LANG", "C")
            .env("LC_ALL", all)
            .env_remove("LC_CTYPE")
            .env("PYTHONUTF8", utf8_mode)
            .env("PYTHONCOERCECLOCALE", coerce)
            .env_remove("PYTHONIOENCODING")
            .env("COLUMNS", "80")
            .env("LINES", "24")
            .output()
            .unwrap();
        assert_eq!(
            code(&output),
            expected,
            "LC_ALL={all:?}, UTF-8 mode={utf8_mode}, coercion={coerce}"
        );
        if expected == 0 {
            assert!(output.stdout.starts_with(b"usage: evatt"));
            assert!(output.stderr.is_empty());
        } else {
            assert!(output.stdout.is_empty());
            assert!(stderr(&output).starts_with("error: unsupported stream encoding"));
        }
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn utf8_locale_aliases_keep_cpythons_distinct_stdout_error_handlers() {
    use std::os::unix::ffi::OsStrExt;

    // Older glibc installations may have no UTF-8 locale under this name.
    let alias = Command::new("locale").arg("charmap").env("LC_ALL", "C.UTF8").output();
    if !alias.is_ok_and(|out| out.status.success() && out.stdout == b"UTF-8\n") {
        return;
    }

    for (locale, expected_code, expected_stdout, expected_stderr) in [
        ("C.UTF-8", 0, &b"wrote out\xe9.md\n"[..], ""),
        ("C.UTF8", 1, &b""[..], "error: stdout cannot encode supplied text\n"),
    ] {
        let repo = Repo::new();
        repo.put("in.md", b"PERSON_01\n");
        let out = std::ffi::OsStr::from_bytes(b"out\xe9.md");
        let result = repo
            .command(&["restore", "--in", "in.md", "--map", "entities.json", "--out"])
            .arg(out)
            .env("LANG", locale)
            .env("LC_ALL", locale)
            .env_remove("LC_CTYPE")
            .env("PYTHONUTF8", "0")
            .env("PYTHONCOERCECLOCALE", "0")
            .env_remove("PYTHONIOENCODING")
            .output()
            .unwrap();
        assert_eq!(code(&result), expected_code, "{locale}: {}", stderr(&result));
        assert_eq!(result.stdout, expected_stdout, "{locale}");
        assert_eq!(stderr(&result), expected_stderr, "{locale}");
        assert_eq!(std::fs::read(repo.root.join(out)).unwrap(), b"Jane Roe\n", "{locale}");
    }
}

#[cfg(windows)]
#[test]
fn legacy_windows_stream_modes_refuse_and_empty_values_count_as_unset() {
    let repo = Repo::new();
    for name in ["PYTHONLEGACYWINDOWSFSENCODING", "PYTHONLEGACYWINDOWSSTDIO"] {
        let mut command = repo.command(&repo.normal("redact"));
        command.env(name, "1");
        let output = command.output().unwrap();
        assert_eq!(code(&output), 1, "{name}");
        assert!(output.stdout.is_empty() && !repo.path("out.md").exists(), "{name}");
        let mut command = repo.command(&["--version"]);
        command.env(name, "");
        assert_eq!(code(&command.output().unwrap()), 0, "{name} empty");
    }
}

#[cfg(windows)]
#[test]
fn default_windows_stdout_escapes_a_lone_low_surrogate_like_cpython() {
    use std::os::windows::ffi::OsStringExt;
    let repo = Repo::new();
    repo.put("in.md", b"Hello world.\n");
    // "out" + U+DCE9 + ".md": CPython 3.14.8 writes b"wrote out\xe9.md\r\n", exit 0.
    let out = std::ffi::OsString::from_wide(&[111, 117, 116, 0xDCE9, 46, 109, 100]);
    let mut command = repo.configured(child_profile::command(env!("CARGO_BIN_EXE_evatt")));
    command
        .args(["redact", "--in", "in.md", "--map", "entities.json", "--out"])
        .arg(&out)
        .env_remove("PYTHONIOENCODING")
        .env_remove("PYTHONUTF8");
    let output = command.output().unwrap();
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(output.stdout, b"wrote out\xe9.md\r\n");
}

#[test]
fn named_ascii_stdout_refuses_unicode_after_a_successful_restore() {
    let repo = Repo::new();
    repo.put("in.md", b"PERSON_01\n");
    let before = repo.seed_outputs_and_snapshot();
    let output = repo
        .command(&[
            "restore",
            "--in",
            "in.md",
            "--map",
            "entities.json",
            "--out",
            "résumé.md",
        ])
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "ascii")
        .env("PYTHONUNBUFFERED", "0")
        .output()
        .unwrap();
    assert_eq!(code(&output), 1);
    assert!(output.stdout.is_empty());
    assert_eq!(
        stderr(&output),
        native_output("error: stdout cannot encode supplied text\n")
    );
    assert_eq!(repo.get("résumé.md"), b"Jane Roe\n");
    for (name, expected) in before {
        assert_eq!(repo.get(name), expected, "{name}");
    }
}

#[test]
fn utf8_signature_is_emitted_once_across_verify_writes() {
    let repo = Repo::new();
    let input = b"tfn: 1234567\n82. next\ntfn: 1234567\n82. next";
    repo.put("in.md", input);
    let mut expected = b"\xef\xbb\xbf".to_vec();
    expected.extend_from_slice(
        native_output("number: line 1\nnumber: line 3\n2 finding(s); this file is not ready to send\n").as_bytes(),
    );
    for unbuffered in ["0", "1"] {
        let output = repo
            .command(&repo.normal("verify"))
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8-sig")
            .env("PYTHONUNBUFFERED", unbuffered)
            .output()
            .unwrap();
        assert_eq!(code(&output), 2, "{unbuffered}");
        assert!(output.stderr.is_empty(), "{unbuffered}");
        assert_eq!(output.stdout, expected, "{unbuffered}");
        assert_eq!(repo.get("in.md"), input);
        assert_eq!(repo.get("entities.json"), MAP.as_bytes());
        for name in ["out.md", "out.md.manifest.json", "out.md.triage.md"] {
            assert!(!repo.path(name).exists(), "{name}");
        }
    }
}

#[cfg(unix)]
#[test]
fn unbuffered_verify_write_failure_overrides_the_command_outcome() {
    let repo = Repo::new();
    let before = repo.seed_outputs_and_snapshot();
    let output = repo
        .command(&repo.normal("verify"))
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8:strict")
        .env("PYTHONUNBUFFERED", "1")
        .stdout(closed_pipe())
        .output()
        .unwrap();
    assert_eq!(code(&output), 1);
    assert_eq!(stderr(&output), native_output("error: cannot write CLI diagnostic\n"));
    for (name, expected) in before {
        assert_eq!(repo.get(name), expected, "{name}");
    }
}

#[cfg(windows)]
#[test]
fn utf8_mode_writes_redirected_windows_stdout_as_utf8() {
    let repo = Repo::new();
    repo.put("in.md", b"PERSON_01\n");
    let output = repo
        .command(&["restore", "--in", "in.md", "--map", "entities.json", "--out", "outé.md"])
        .env("PYTHONUTF8", "1")
        .env_remove("PYTHONIOENCODING")
        .output()
        .unwrap();
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(output.stdout, "wrote outé.md\r\n".as_bytes());
    assert_eq!(repo.get("outé.md"), b"Jane Roe\n");
}

#[cfg(unix)]
#[test]
fn an_uncreatable_output_directory_stops_the_triage_and_the_disclosure_record() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    std::fs::create_dir(repo.path("sealed")).unwrap();
    std::fs::set_permissions(repo.path("sealed"), std::fs::Permissions::from_mode(0o500)).unwrap();
    // A privileged user creates directories anywhere, so nothing is refused.
    let privileged = std::fs::create_dir(repo.path("sealed/probe")).is_ok();
    repo.put("in.md", b"John Smith\n");
    let triage = repo.run(&[
        "redact",
        "--in",
        "in.md",
        "--map",
        "entities.json",
        "--out",
        "sealed/new/out.md",
    ]);
    repo.put("in.md", b"PERSON_01\n");
    let record = repo.run(&[
        "disclosure-record",
        "--in",
        "in.md",
        "--map",
        "entities.json",
        "--destination",
        "model:sample",
        "--decision-ref",
        "sample:42",
        "--out",
        "sealed/new/out.disclosure.json",
    ]);
    std::fs::set_permissions(repo.path("sealed"), std::fs::Permissions::from_mode(0o700)).unwrap();
    // The disclosure record states its refusal without the system detail.
    for (output, expected) in [
        (triage, "[Errno 13] Permission denied: 'sealed/new'"),
        (
            record,
            "cannot read or create disclosure files; existing files are never overwritten",
        ),
    ] {
        assert!(
            privileged || (code(&output) == 1 && output.stdout.is_empty() && stderr(&output).contains(expected)),
            "{output:?}"
        );
    }
    assert!(privileged || !repo.path("sealed/new").exists());
}
