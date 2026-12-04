use super::*;

#[path = "temp.rs"]
mod temp;

#[test]
fn a_seed_that_is_not_a_number_is_refused() -> Result<()> {
    let root = temp::TempDir::new();
    fs::create_dir(root.join("closecontrol"))?;
    fs::write(root.join("closecontrol/cli.py"), "")?;
    let args = vec!["unused-python".into(), root.0.clone().into(), "x".into()];
    assert_eq!(
        run(args).unwrap_err().to_string(),
        "invalid digit found in string"
    );
    Ok(())
}

#[test]
fn oracle_hex_that_is_not_hexadecimal_is_refused() {
    assert_eq!(
        unhex(&Json::str("zz")).unwrap_err().to_string(),
        "invalid digit found in string"
    );
}

#[test]
fn an_oracle_file_the_native_writer_would_not_reproduce_is_refused() {
    let files = Json::object([("f.json", Json::str(&hex(br#"{"a":1}"#)))]);
    assert_eq!(
        explained_file(&files, "f.json").unwrap_err().to_string(),
        "The native writer differs from the oracle's drivers JSON."
    );
}

#[test]
fn a_panicking_worker_is_reported_as_a_command_failure() {
    let panicked = thread::spawn(|| -> Result<()> { panic!("synthetic worker panic") }).join();
    assert_eq!(
        finish_worker(panicked).unwrap_err().to_string(),
        "differential thread panicked"
    );
    assert!(finish_worker(thread::spawn(|| Ok(())).join()).is_ok());
}

fn rejected(
    check: fn(&Corpus, &[Json]) -> Result<()>,
    cases: &[(&str, &str)],
    expected: &str,
) -> Result<()> {
    let mut corpus = Corpus(Vec::new());
    let mut responses = Vec::new();
    for (name, body) in cases {
        corpus.0.push(Json::object([("name", Json::str(name))]));
        responses.push(probe::decode(body)?);
    }
    assert_eq!(
        check(&corpus, &responses).unwrap_err().to_string(),
        expected
    );
    Ok(())
}

#[test]
fn legacy_financial_assertions_refuse_missing_incorrect_and_incomplete_results() -> Result<()> {
    let name = "review-equity-legacy-nil-movement";
    rejected(
        assert_legacy_financial_cases,
        &[(
            "render-review-equity-legacy-example",
            r#"{"ok":["a","b","c"]}"#,
        )],
        "legacy equity rendering failed for render-review-equity-legacy-example",
    )?;
    rejected(
        assert_legacy_financial_cases,
        &[(name, r#"{"error":"fabricated refusal"}"#)],
        &format!("legacy financial case {name} did not produce a result"),
    )?;
    rejected(
        assert_legacy_financial_cases,
        &[(
            name,
            r#"{"ok":{"status":"PASS","equity_reconciliation":{"total":{"movement":"1"}}}}"#,
        )],
        &format!("legacy financial outcome assertion failed for {name}"),
    )?;
    rejected(
        assert_legacy_financial_cases,
        &[(
            name,
            r#"{"ok":{"status":"PASS","equity_reconciliation":{"total":{"movement":"0"}}}}"#,
        )],
        "expected 13 legacy financial cases and 8 equity renders, checked 1 and 0",
    )
}

#[test]
fn legacy_comparison_assertions_refuse_missing_unknown_and_incorrect_findings() -> Result<()> {
    let name = "core-legacy-april-may";
    rejected(
        assert_legacy_comparison_cases,
        &[(name, r#"{"ok":{}}"#)],
        &format!("legacy comparison {name} did not produce findings"),
    )?;
    rejected(
        assert_legacy_comparison_cases,
        &[("core-legacy-unknown", r#"{"ok":{"exceptions":[]}}"#)],
        "unrecognised legacy comparison core-legacy-unknown",
    )?;
    rejected(
        assert_legacy_comparison_cases,
        &[(
            name,
            r#"{"ok":{"exceptions":[{"control":"financial_year_reset"}]}}"#,
        )],
        &format!("legacy comparison outcome assertion failed for {name}"),
    )?;
    rejected(
        assert_legacy_comparison_cases,
        &[(name, r#"{"ok":{"exceptions":[]}}"#)],
        "expected 5 legacy comparisons, checked 1",
    )
}

#[test]
fn legacy_equity_verification_refuses_missing_documents_and_wrong_status() -> Result<()> {
    let name = "verify-render-review-equity-legacy-nil-movement";
    for body in [r#"{}"#, r#"{"ok":{"verified":[]}}"#] {
        rejected(
            assert_legacy_equity_verification,
            &[(name, body)],
            &format!("legacy equity saved-pack verification failed for {name}"),
        )?;
    }
    rejected(
        assert_legacy_equity_verification,
        &[(
            name,
            r#"{"ok":{"verified":[{"equity_reconciliation":{"status":"REVIEW"}}]}}"#,
        )],
        &format!("legacy equity saved-pack status assertion failed for {name}"),
    )?;
    rejected(
        assert_legacy_equity_verification,
        &[(
            "verify-render-review-equity-legacy-aggregate-tolerance",
            r#"{"ok":{"verified":[{"equity_reconciliation":{"status":"REVIEW"},"client_queries":[{}]}]}}"#,
        )],
        "aggregate-only equity finding must not draft a client query",
    )
}

#[test]
fn legacy_equity_verification_requires_all_recognised_packs() -> Result<()> {
    rejected(
        assert_legacy_equity_verification,
        &[
            ("unrelated", "{}"),
            ("verify-render-review-equity-legacy-unknown", "{}"),
        ],
        "expected 8 verified legacy equity packs, checked 0",
    )?;
    rejected(
        assert_legacy_equity_verification,
        &[(
            "verify-render-review-equity-legacy-nil-movement",
            r#"{"ok":{"verified":[{"equity_reconciliation":{"status":"PASS"}}]}}"#,
        )],
        "expected 8 verified legacy equity packs, checked 1",
    )
}

#[test]
fn failed_rendering_adds_no_derived_driver_or_read_utility_cases() -> Result<()> {
    let corpus = Corpus(vec![Json::object([(
        "name",
        Json::str("render-review-config-absolute-0"),
    )])]);
    let fixed = read_utility_cases(&Corpus(Vec::new()), &[])?;
    assert_eq!(fixed.0.len(), 28);
    let expected = probe::encode(&Json::Array(fixed.0));
    for body in [r#"{"error":"fabricated refusal"}"#, r#"{"ok":{}}"#] {
        let responses = [probe::decode(body)?];
        assert!(driver_cases(&corpus, &responses)?.0.is_empty());
        assert_eq!(
            probe::encode(&Json::Array(read_utility_cases(&corpus, &responses)?.0)),
            expected
        );
    }
    Ok(())
}

#[test]
fn fixture_field_updates_preserve_siblings_when_appending_and_replacing() -> Result<()> {
    let mut object = probe::decode(r#"{"keep":"sentinel","change":"old"}"#)?;
    put(&mut object, "new", Json::str("added"));
    put(&mut object, "change", Json::str("updated"));
    assert_eq!(
        probe::encode(&object),
        r#"{"change":"updated","keep":"sentinel","new":"added"}"#
    );
    Ok(())
}

fn refusal(prefix: &str, file: &str) -> Json {
    Json::str(&format!(
        "{prefix} JSON: {file}: member 'x' appears more than once
"
    ))
}

fn failed_cli(args: &[&str], stderr: Json) -> (Json, Json) {
    let args = Json::Array(args.iter().map(|arg| Json::str(arg)).collect());
    (
        Json::object([("op", Json::str("cli")), ("args", args)]),
        Json::object([(
            "ok",
            Json::object([("code", Json::int(1)), ("stderr", stderr)]),
        )]),
    )
}

#[test]
fn a_repeated_member_refusal_names_the_file_the_command_line_gave() {
    let response = "close-control compare: verification failed: Invalid response";
    let coding = "close-control classify: Invalid coding evidence";
    for (args, prefix, file) in [
        (
            ["compare", "--responses", "$TMP/responses.json"],
            response,
            "responses.json",
        ),
        (
            ["classify", "--coding-evidence", "$TMP/coding_evidence"],
            coding,
            "coding_evidence",
        ),
    ] {
        let (request, expected) = failed_cli(&args, refusal(prefix, "close-review-pack.json"));
        let (_, named) = failed_cli(&args, refusal(prefix, file));
        assert_eq!(
            with_faulty_file_named(&request, &expected).map(|amended| probe::encode(&amended)),
            Some(probe::encode(&named))
        );
    }
    let other = Json::str(
        "close-control compare: other refusal
",
    );
    let (request, unrelated) = failed_cli(&["compare", "--responses", "$TMP/r.json"], other);
    assert!(with_faulty_file_named(&request, &unrelated).is_none());
    let (request, expected) = failed_cli(&["compare"], refusal(response, "close-review-pack.json"));
    assert!(with_faulty_file_named(&request, &expected).is_none());
}

#[test]
fn a_repeated_member_refusal_from_a_direct_call_names_its_fixed_file() {
    let direct = Json::object([("op", Json::str("compare"))]);
    let error = |file: &str| Json::object([("error", refusal("Invalid response", file))]);
    assert_eq!(
        with_faulty_file_named(&direct, &error("close-review-pack.json"))
            .map(|named| probe::encode(&named)),
        Some(probe::encode(&error("responses.json")))
    );
}

#[test]
fn differential_refuses_wrong_argument_counts_and_missing_frozen_source() -> Result<()> {
    for count in [0, 1, 4] {
        let args = vec![std::ffi::OsString::from("unused"); count];
        assert_eq!(
            run(args).unwrap_err().to_string(),
            "usage: close-control-differential CPYTHON ORACLE_COMPONENT [SEED]"
        );
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(!root.join("closecontrol/cli.py").exists());
    assert_eq!(
        run(vec!["unused-python".into(), root.as_os_str().to_owned()])
            .unwrap_err()
            .to_string(),
        "frozen component source is missing"
    );
    Ok(())
}

#[test]
fn exchange_reports_the_real_child_stderr_and_reaps_successful_children() -> Result<()> {
    let version = Command::new("git").arg("--version").output()?;
    assert!(version.status.success());
    let mut command = Command::new("git");
    command.arg("--version");
    assert_eq!(
        exchange(command, "")?,
        String::from_utf8(version.stdout)?
            .lines()
            .collect::<Vec<_>>()
    );
    let missing = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("missing-differential-input-{}", std::process::id()));
    assert!(!missing.exists());
    let git = || {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&missing)
            .args(["rev-parse", "--show-toplevel"]);
        command
    };
    let failure = git().output()?;
    assert!(!failure.status.success());
    assert!(!failure.stderr.is_empty());
    assert_eq!(
        exchange(git(), "").unwrap_err().to_string(),
        format!(
            "comparison process failed: {}",
            String::from_utf8_lossy(&failure.stderr)
        )
    );
    Ok(())
}

#[test]
fn exchange_deadline_helper() {
    let Ok(mode) = env::var("CLOSE_CONTROL_DIFF_TEST_MODE") else {
        return;
    };
    let mut out = std::io::stdout().lock();
    match mode.as_str() {
        "steady" => {
            writeln!(out, "ready").unwrap();
            out.flush().unwrap();
            for tick in 0..6 {
                thread::sleep(Duration::from_millis(250));
                writeln!(out, "tick-{tick}").unwrap();
                out.flush().unwrap();
            }
        }
        "stall" => thread::sleep(Duration::from_secs(10)),
        "runaway" => {
            for tick in 0..200 {
                writeln!(out, "runaway-{tick}").unwrap();
                out.flush().unwrap();
                thread::sleep(Duration::from_millis(50));
            }
        }
        other => panic!("unexpected test mode: {other}"),
    }
}

#[test]
fn exchange_resets_idle_deadline_on_line_progress_and_enforces_both_deadlines() -> Result<()> {
    let helper = |mode: &str| -> Result<Command> {
        let mut command = Command::new(env::current_exe()?);
        command
            .args([
                "--exact",
                "--nocapture",
                "--test-threads=1",
                "tests::exchange_deadline_helper",
            ])
            .env("CLOSE_CONTROL_DIFF_TEST_MODE", mode);
        Ok(command)
    };
    let lines = exchange_with_deadlines(
        helper("steady")?,
        "",
        Duration::from_secs(1),
        Duration::from_secs(10),
    )?;
    for tick in 0..6 {
        assert!(lines.iter().any(|line| line == &format!("tick-{tick}")));
    }
    assert_eq!(
        exchange_with_deadlines(
            helper("stall")?,
            "",
            Duration::from_secs(1),
            Duration::from_secs(10),
        )
        .unwrap_err()
        .to_string(),
        "comparison process exceeded its 1-second deadline"
    );
    assert_eq!(
        exchange_with_deadlines(
            helper("runaway")?,
            "",
            Duration::from_secs(5),
            Duration::from_secs(1),
        )
        .unwrap_err()
        .to_string(),
        "comparison process exceeded its 1-second total deadline"
    );
    Ok(())
}
