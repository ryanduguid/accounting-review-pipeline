use super::*;

#[test]
#[should_panic(expected = "fixture must be an object")]
fn changing_a_scalar_as_a_fixture_reports_the_shape() {
    set(&mut Json::Null, &["synthetic"], Json::Bool(true));
}

#[test]
#[should_panic(expected = "fixture findings must be an array")]
fn mutating_non_array_findings_reports_the_shape() {
    fixture_findings(&mut Json::object([("findings", Json::Null)]));
}

#[test]
fn missing_or_malformed_review_fixtures_identify_the_affected_file() -> Result<()> {
    let scratch = Scratch::new()?;
    let example = scratch.0.join("document-review.example.json");
    let missing = review_fixture(&scratch.0).unwrap_err().to_string();
    assert!(missing.starts_with(&format!(
        "cannot read review fixture {}: ",
        example.display()
    )));

    fs::write(&example, b"{")?;
    let malformed = review_fixture(&scratch.0).unwrap_err().to_string();
    assert!(malformed.starts_with(&format!("invalid review fixture {}: ", example.display())));
    assert_eq!(fs::read(&example)?, b"{");
    assert_eq!(fs::read_dir(&scratch.0)?.count(), 1);
    Ok(())
}

#[test]
fn malformed_pack_documents_do_not_leave_a_saved_fixture() -> Result<()> {
    let scratch = Scratch::new()?;
    for (document, expected) in [
        (Json::Null, "top level must be a JSON object"),
        (Json::object([]), "missing top-level member(s)"),
        (
            Json::object([("other", Json::Null)]),
            "unknown top-level member(s): other",
        ),
        (
            Json::object([
                ("overall_status", Json::Null),
                ("overall_status", Json::Null),
            ]),
            "member 'overall_status' appears more than once",
        ),
    ] {
        let failure = save_pack_document(&scratch.0, "malformed", &document).unwrap_err();
        assert!(failure.to_string().contains(expected), "{failure}");
    }
    assert_eq!(fs::read_dir(&scratch.0)?.count(), 0);
    Ok(())
}

#[test]
fn exchange_reports_the_real_child_stderr_and_reaps_successful_children() -> Result<()> {
    let version = Command::new("git").arg("--version").output()?;
    assert!(version.status.success());
    let mut command = Command::new("git");
    command.arg("--version");
    assert_eq!(exchange(command, "")?, String::from_utf8(version.stdout)?);
    let scratch = Scratch::new()?;
    let missing = scratch.0.join("missing");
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
    // Git exits before reading stdin. The corpus exceeds the pipe buffer.
    let corpus = "x".repeat(2 * 1024 * 1024);
    assert_eq!(
        exchange(git(), &corpus).unwrap_err().to_string(),
        format!(
            "comparison process failed: {}",
            String::from_utf8_lossy(&failure.stderr)
        )
    );
    Ok(())
}

#[test]
fn document_fixture_collisions_preserve_existing_files_and_abort_comparisons() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for blocked in [
        "unreviewed.txt",
        "bundle-unreviewed",
        "document-pack-absent",
    ] {
        let scratch = Scratch::new()?;
        let existing = scratch.0.join(blocked);
        fs::create_dir(&existing)?;
        let marker = existing.join("keep.txt");
        fs::write(&marker, b"fabricated existing output")?;
        let mut corpus = Corpus(Vec::new());

        let error = document_packs(&mut corpus, root, &scratch.0).unwrap_err();
        match blocked {
            "bundle-unreviewed" => assert_eq!(
                error.to_string(),
                "Document intake requires a new output directory; existing files stay intact."
            ),
            "document-pack-absent" => assert_eq!(
                error.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::AlreadyExists
            ),
            _ => assert!(error.downcast_ref::<std::io::Error>().is_some()),
        }
        assert!(corpus.0.is_empty(), "{blocked}");
        assert_eq!(fs::read(&marker)?, b"fabricated existing output");
        assert_eq!(fs::read_dir(&existing)?.count(), 1);
    }
    Ok(())
}

#[test]
fn mutable_fields_require_an_object_and_preserve_siblings() -> Result<()> {
    for mut value in [
        Json::Null,
        Json::Bool(false),
        Json::Array(Vec::new()),
        Json::str("object"),
    ] {
        let before = probe::encode(&value);
        assert!(value.get_mut("slot").is_none());
        assert_eq!(probe::encode(&value), before);
    }
    let mut value = probe::decode(r#"{"target":1,"sibling":{"value":2}}"#)?;
    assert!(value.get_mut("missing").is_none());
    *value.get_mut("target").unwrap() = Json::str("changed");
    assert_eq!(
        probe::encode(&value),
        r#"{"sibling":{"value":2},"target":"changed"}"#
    );
    Ok(())
}

#[test]
#[should_panic(expected = "fixture field findings is missing")]
fn a_missing_fixture_field_names_the_field() {
    fixture_field(&mut Json::object([("other", Json::Null)]), "findings");
}

#[test]
fn a_panicking_worker_is_reported_as_a_command_failure() {
    let panicked = thread::spawn(|| -> Result<()> { panic!("synthetic worker panic") }).join();
    assert_eq!(
        finish_worker(panicked).unwrap_err().to_string(),
        "differential command panicked"
    );
    assert!(finish_worker(thread::spawn(|| Ok(())).join()).is_ok());
}
