// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use std::{io, process::Command};
use tempfile::TempDir;

const GENERATION: &str = "0000000A";

fn test_map() -> SessionMap {
    SessionMap {
        generation: GENERATION.into(),
        entries: Vec::new(),
    }
}

/// Writes `HOOK_TFN_01` style expectations with a map's generation.
fn tag(text: &str) -> String {
    text.replace("HOOK_", &format!("HOOK_{GENERATION}_"))
}

fn tag_in(session: &Path, text: &str) -> String {
    let generation = open_session_map(session, false).unwrap().1.generation;
    text.replace("HOOK_", &format!("HOOK_{generation}_"))
}

fn ignored_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    fs::write(dir.path().join(".gitignore"), "*.json\ndir-session/\n").unwrap();
    dir
}

struct FailingReader;
impl io::Read for FailingReader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("synthetic stdin failure"))
    }
}

struct FailingWriter;
impl io::Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("synthetic stdout failure"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn failure_mode_1_raw_string_keying_assigns_one_token_across_spellings() {
    let mut map = test_map();
    let first = mask_tool_result(
        r#"{"client_tfn":"123456782","abn":"51 824 753 556","medicare":"2123 45670 1/1"}"#,
        &mut map,
    )
    .unwrap();
    let second = mask_tool_result(
        r#"{"client_tfn":"123 456 782","abn":"51824753556","medicare":"2123-45670-1/1"}"#,
        &mut map,
    )
    .unwrap();
    assert_eq!(
        first,
        tag(r#"{"client_tfn":"HOOK_TFN_01","abn":"HOOK_ABN_01","medicare":"HOOK_MEDICARE_01"}"#)
    );
    assert_eq!(second, first);
    assert_eq!(map.entries.len(), 3);
    assert_eq!(
        restore_tool_arguments(&tag(r#"{"tfn":"HOOK_TFN_01","abn":"HOOK_ABN_01"}"#), &map).unwrap(),
        RestoreOutcome::Restored(r#"{"tfn":"123456782","abn":"51 824 753 556"}"#.into())
    );
}

#[test]
fn failure_mode_2_unmapped_placeholder_refuses_with_exit_2_and_reread_guidance() {
    let tmp = ignored_repo();
    let session = tmp.path().join("hook-session.json");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run_hook_io(
        "post-tool",
        &session,
        None,
        None,
        "TFN 123456782".as_bytes(),
        &mut out,
        &mut err,
    );
    assert_eq!(code, 0);
    assert_eq!(String::from_utf8(out).unwrap(), tag_in(&session, "TFN HOOK_TFN_01"));
    assert!(err.is_empty());

    let mut pre_out = Vec::new();
    let mut pre_err = Vec::new();
    let code = run_hook_io(
        "pre-tool",
        &session,
        None,
        None,
        tag_in(
            &session,
            r#"{"tfn":"HOOK_TFN_01","other":"HOOK_TFN_99","abn":"HOOK_ABN_02"}"#,
        )
        .as_bytes(),
        &mut pre_out,
        &mut pre_err,
    );
    assert_eq!(code, 2);
    assert!(pre_out.is_empty());
    let msg = String::from_utf8(pre_err).unwrap();
    assert!(msg.contains("_ABN_02") && msg.contains("_TFN_99") && msg.contains("re-read the source"));
}

#[test]
fn redact_placeholders_pass_through_and_are_never_restored() {
    let mut map = test_map();
    let masked = mask_tool_result("TFN_01 is TFN 123456782", &mut map).unwrap();
    assert_eq!(masked, tag("TFN_01 is TFN HOOK_TFN_01"));
    assert_eq!(
        restore_tool_arguments(&tag("TFN_01 and HOOK_TFN_01"), &map).unwrap(),
        RestoreOutcome::Restored("TFN_01 and 123456782".into())
    );
}

#[test]
fn paths_file_names_and_labelled_numbers_failing_their_check_mask_and_restore() {
    let mut map = test_map();
    // A number no check passes, near no label, stays: `Scan_20260630.pdf`.
    let input = concat!(
        r#"{"scan":"Scan_20260630.pdf","email":"demo@example.invalid","#,
        r#""win_path":"C:\clients\123456782\return.pdf","#,
        r#""unix_path":"/work/51824753556/tb.csv","#,
        r#""scan_tfn":"Scan_123456782.pdf","#,
        r#""invalid_tfn":"TFN: 123456789"}"#,
    );
    let masked = mask_tool_result(input, &mut map).unwrap();
    let expected = concat!(
        r#"{"scan":"Scan_20260630.pdf","email":"demo@example.invalid","#,
        r#""win_path":"C:\clients\HOOK_TFN_01\return.pdf","#,
        r#""unix_path":"/work/HOOK_ABN_01/tb.csv","#,
        r#""scan_tfn":"Scan_HOOK_TFN_01.pdf","#,
        r#""invalid_tfn":"TFN: HOOK_TFN_02"}"#,
    );
    assert_eq!(masked, tag(expected));
    assert_eq!(
        restore_tool_arguments(&masked, &map).unwrap(),
        RestoreOutcome::Restored(input.into())
    );
}

#[test]
fn an_identifier_inside_an_email_address_still_masks() {
    let mut map = test_map();
    let masked = mask_tool_result("123456782@example.technology 123456782@example.com", &mut map).unwrap();
    assert_eq!(masked, tag("HOOK_TFN_01@example.technology HOOK_TFN_01@example.com"));
}

fn vec_args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn hook_file_io_round_trip_and_missing_session_error() {
    let tmp = ignored_repo();
    let session = tmp.path().join("session.json");
    let input = tmp.path().join("in.json");
    let masked_path = tmp.path().join("masked.json");
    let restored_path = tmp.path().join("restored.json");
    fs::write(&input, "ACN 004 085 616\n").unwrap();

    let mut err = Vec::new();
    let code = run_hook_io(
        "pre-tool",
        &session,
        None,
        None,
        "HOOK_ACN_01".as_bytes(),
        &mut Vec::new(),
        &mut err,
    );
    assert_eq!(code, 1);
    assert!(String::from_utf8(err).unwrap().contains("does not exist"));

    let mask_args = vec_args(&[
        "hook",
        "post-tool",
        "--session",
        session.to_str().unwrap(),
        "--in",
        input.to_str().unwrap(),
        "--out",
        masked_path.to_str().unwrap(),
    ]);
    assert_eq!(crate::cli::main(&mask_args, &mut Vec::new(), &mut Vec::new()), 0);
    assert_eq!(
        fs::read_to_string(&masked_path).unwrap(),
        tag_in(&session, "ACN HOOK_ACN_01\n")
    );

    let restore_args = vec_args(&[
        "hook",
        "pre-tool",
        "--session",
        session.to_str().unwrap(),
        "--in",
        masked_path.to_str().unwrap(),
        "--out",
        restored_path.to_str().unwrap(),
    ]);
    assert_eq!(crate::cli::main(&restore_args, &mut Vec::new(), &mut Vec::new()), 0);
    assert_eq!(fs::read_to_string(&restored_path).unwrap(), "ACN 004 085 616\n");
}

#[test]
fn hook_session_map_persists_ordinals_across_invocations() {
    let tmp = ignored_repo();
    let session = tmp.path().join("session.json");
    let mut out1 = Vec::new();
    assert_eq!(
        run_hook_io(
            "post-tool",
            &session,
            None,
            None,
            "ACN 004 085 616".as_bytes(),
            &mut out1,
            &mut Vec::new(),
        ),
        0
    );
    assert_eq!(String::from_utf8(out1).unwrap(), tag_in(&session, "ACN HOOK_ACN_01"));

    let mut out2 = Vec::new();
    assert_eq!(
        run_hook_io(
            "post-tool",
            &session,
            None,
            None,
            "ACN 005 749 986".as_bytes(),
            &mut out2,
            &mut Vec::new(),
        ),
        0
    );
    assert_eq!(String::from_utf8(out2).unwrap(), tag_in(&session, "ACN HOOK_ACN_02"));
}

#[test]
fn hook_cli_help_and_mode_validation_errors() {
    let tmp = TempDir::new().unwrap();
    let session = tmp.path().join("session.json");
    let mut help_out = Vec::new();
    assert_eq!(
        crate::cli::main(&vec_args(&["hook", "--help"]), &mut help_out, &mut Vec::new()),
        0
    );
    assert!(String::from_utf8(help_out).unwrap().contains("{post-tool,pre-tool}"));
    let mut bad_err = Vec::new();
    assert_eq!(
        crate::cli::main(
            &vec_args(&["hook", "--session", session.to_str().unwrap()]),
            &mut Vec::new(),
            &mut bad_err
        ),
        1
    );
    assert!(String::from_utf8(bad_err).unwrap().contains("required: mode"));
    let mut bad_err = Vec::new();
    assert_eq!(
        crate::cli::main(
            &vec_args(&["hook", "bogus", "--session", session.to_str().unwrap()]),
            &mut Vec::new(),
            &mut bad_err,
        ),
        1
    );
    assert!(String::from_utf8(bad_err).unwrap().contains("invalid choice"));
    let mut err = Vec::new();
    assert_eq!(
        run_hook_io("other", &session, None, None, "".as_bytes(), &mut Vec::new(), &mut err),
        1
    );
    assert!(String::from_utf8(err).unwrap().contains("unknown hook mode"));
}

#[test]
fn hook_io_rejects_overwrite_and_stream_failures() {
    let tmp = ignored_repo();
    let session = tmp.path().join("session.json");
    let mut err = Vec::new();
    let code = run_hook_io(
        "post-tool",
        &session,
        None,
        Some(&session),
        "".as_bytes(),
        &mut Vec::new(),
        &mut err,
    );
    assert_eq!(code, 1);
    assert!(String::from_utf8(err).unwrap().contains("overwrite"));
    assert_eq!(
        run_hook_io(
            "post-tool",
            &session,
            None,
            None,
            FailingReader,
            &mut Vec::new(),
            &mut Vec::new()
        ),
        1
    );
    let mut writer = FailingWriter;
    assert!(writer.flush().is_ok());
    assert_eq!(
        run_hook_io(
            "post-tool",
            &session,
            None,
            None,
            "ok".as_bytes(),
            &mut writer,
            &mut Vec::new()
        ),
        1
    );
}

#[test]
fn hook_rejects_malformed_and_directory_session_maps() {
    let tmp = ignored_repo();
    let dir_session = tmp.path().join("dir-session");
    fs::create_dir(&dir_session).unwrap();
    assert!(open_session_map(&dir_session, true).is_err());

    let bad_session = tmp.path().join("bad-session.json");
    for payload in [
        "not json",
        r#"{"schema_version":2,"entries":[]}"#,
        r#"{"schema_version":1,"entries":[]}"#,
        r#"{"schema_version":1,"generation":"0000000a","entries":[]}"#,
        r#"{"schema_version":1,"generation":"0000000A","entries":"bad"}"#,
        r#"{"schema_version":1,"generation":"0000000A","entries":[{}]}"#,
        r#"{"schema_version":1,"generation":"0000000A","entries":[{"kind":"email","normalised":"a","placeholder":"HOOK_0000000A_TFN_01","value":"a"}]}"#,
        r#"{"schema_version":1,"entries":[{"kind":"tfn","normalised":"a","placeholder":"TFN_01","value":"a"}]}"#,
        r#"{"schema_version":1,"generation":"0000000A","entries":[{"kind":"tfn","normalised":"a","placeholder":"HOOK_0000000A_ABN_01","value":"a"}]}"#,
        // A torn rewrite of a compact map: valid JSON whose entry restores the wrong TFN.
        r#"{"schema_version":1,"generation":"0000000A","entries":[{"kind":"tfn","normalised":"123456782","placeholder":"HOOK_0000000A_TFN_01","ceholder":"HOOK_0000000A_TFN_02","value":"123456715"}]}"#,
        // Valid and consistent, but not the hook's own encoding.
        r#"{"schema_version":1,"generation":"0000000A","entries":[{"kind":"tfn","normalised":"123456782","placeholder":"HOOK_0000000A_TFN_01","value":"123456782"}]}"#,
    ] {
        write_restricted(&bad_session, payload);
        assert!(open_session_map(&bad_session, false).is_err(), "{payload}");
    }
    let outside = TempDir::new().unwrap();
    assert!(open_session_map(&outside.path().join("s.json"), true).is_err());
}

fn write_restricted(path: &Path, content: &str) {
    let _ = fs::remove_file(path);
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).unwrap();
    f.write_all(content.as_bytes()).unwrap();
}

#[cfg(unix)]
#[test]
fn unix_session_map_is_0600_and_refuses_group_or_world_readable_files() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = ignored_repo();
    let session = tmp.path().join("owner-only.json");
    let code = run_hook_io(
        "post-tool",
        &session,
        None,
        None,
        "TFN 123456782".as_bytes(),
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(code, 0);
    let mode = fs::metadata(&session).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    fs::set_permissions(&session, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(open_session_map(&session, false).unwrap_err().contains("0600"));
}

#[cfg(unix)]
#[test]
fn a_symlinked_session_map_is_refused_at_open() {
    let tmp = ignored_repo();
    let target = tmp.path().join("target.json");
    assert_eq!(post_tool(&target, "TFN 123456782"), tag_in(&target, "TFN HOOK_TFN_01"));
    let link = tmp.path().join("link.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(open_session_map(&link, false).is_err());
    assert!(open_session_map(&link, true).is_err());
}

#[test]
fn out_cannot_truncate_the_session_map_through_a_hard_link() {
    let tmp = ignored_repo();
    let session = tmp.path().join("linked-session.json");
    post_tool(&session, "TFN 123456782");
    let before = fs::read_to_string(&session).unwrap();
    let alias = tmp.path().join("alias.json");
    fs::hard_link(&session, &alias).unwrap();
    let mut err = Vec::new();
    let code = run_hook_io(
        "post-tool",
        &session,
        None,
        Some(&alias),
        io::empty(),
        &mut Vec::new(),
        &mut err,
    );
    assert_eq!(code, 1);
    assert!(String::from_utf8(err).unwrap().contains("one link"));
    assert_eq!(fs::read_to_string(&session).unwrap(), before);
}

/// Every prefix of an added-entry rewrite over the old map loads as the old map,
/// the new map or not at all, so a write cut short never misassigns a placeholder.
#[test]
fn a_rewrite_cut_short_at_any_byte_never_loads_a_different_map() {
    let tmp = ignored_repo();
    let session = tmp.path().join("torn-session.json");
    post_tool(&session, "TFN 123456782 and TFN 123456715");
    let old_text = fs::read_to_string(&session).unwrap();
    let old = open_session_map(&session, false).unwrap().1;
    let mut new = old.clone();
    new.assign("tfn", "123456707".into(), "123 456 707");
    let new_text = encode(&new);
    for k in 0..new_text.len() {
        let torn = format!("{}{}", &new_text[..k], old_text.get(k..).unwrap_or(""));
        write_restricted(&session, &torn);
        if let Ok((_, loaded)) = open_session_map(&session, false) {
            assert!(loaded == old || loaded == new, "cut at {k}: {torn}");
        }
    }
}

#[test]
fn a_map_that_repeats_a_placeholder_or_an_identifier_is_refused() {
    let tmp = ignored_repo();
    let session = tmp.path().join("repeat-session.json");
    let entry = |normalised: &str, placeholder: &str| SessionEntry {
        kind: "tfn".into(),
        normalised: normalised.into(),
        placeholder: tag(placeholder),
        value: normalised.into(),
    };
    for entries in [
        vec![entry("123456782", "HOOK_TFN_01"), entry("123456715", "HOOK_TFN_01")],
        vec![entry("123456782", "HOOK_TFN_01"), entry("123456782", "HOOK_TFN_02")],
    ] {
        let map = SessionMap {
            generation: GENERATION.into(),
            entries,
        };
        write_restricted(&session, &encode(&map));
        assert!(open_session_map(&session, false).unwrap_err().contains("repeats"));
    }
}

/// A map lost mid-session (deleted, or wiped by `git clean -X`) starts a new
/// generation, so a placeholder still in the model's context refuses instead of
/// restoring the identifier the new map numbered the same.
#[test]
fn a_placeholder_from_a_lost_map_is_unmapped_in_its_replacement() {
    let tmp = ignored_repo();
    let session = tmp.path().join("lost-session.json");
    let stale = post_tool(&session, "TFN 123456782");
    fs::remove_file(&session).unwrap();
    post_tool(&session, "TFN 123456715");
    let mut err = Vec::new();
    let code = run_hook_io(
        "pre-tool",
        &session,
        None,
        None,
        stale.as_bytes(),
        &mut Vec::new(),
        &mut err,
    );
    assert_eq!(code, 2, "{stale}");
    assert!(String::from_utf8(err).unwrap().contains("unmapped"));
}

type SaveHook = Box<dyn FnOnce(&Path)>;

thread_local! {
    /// Runs inside post-tool between loading and saving the session map.
    pub(super) static BEFORE_SAVE: std::cell::RefCell<Option<SaveHook>> = const { std::cell::RefCell::new(None) };
}

fn post_tool(session: &Path, input: &str) -> String {
    let mut out = Vec::new();
    let code = run_hook_io(
        "post-tool",
        session,
        None,
        None,
        input.as_bytes(),
        &mut out,
        &mut Vec::new(),
    );
    assert_eq!(code, 0);
    String::from_utf8(out).unwrap()
}

/// Replays the worst interleaving the lock allows: the second call runs inside the
/// first call's load-to-save window whenever the lock would admit it there.
#[test]
fn concurrent_post_tool_calls_never_share_a_placeholder_or_lose_an_entry() {
    let tmp = ignored_repo();
    let session = tmp.path().join("parallel-session.json");
    let inner = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = std::rc::Rc::clone(&inner);
    BEFORE_SAVE.set(Some(Box::new(move |path: &Path| {
        let admitted = fs::File::open(path).unwrap().try_lock().is_ok();
        *slot.borrow_mut() = admitted.then(|| post_tool(path, "TFN 123456715"));
    })));
    let first = post_tool(&session, "TFN 123456707");
    let second = inner.take().unwrap_or_else(|| post_tool(&session, "TFN 123456715"));
    assert_ne!(first, second);
    let (_lock, map) = open_session_map(&session, false).unwrap();
    assert_eq!(map.entries.len(), 2);
    for (output, tfn) in [(first, "123456707"), (second, "123456715")] {
        let placeholder = output.strip_prefix("TFN ").unwrap();
        assert_eq!(
            restore_tool_arguments(placeholder, &map).unwrap(),
            RestoreOutcome::Restored(tfn.to_owned())
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    /// None of the listed digits reach the model, and pre-tool restores the input exactly.
    Masked,
    /// The output is the input.
    Clear,
}

const T: &str = "123456782";
const T2: &str = "123456715";
const A: &str = "51824753556";
const C: &str = "004085616";
const M: &str = "2123456701";

/// Each identifier kind beside separators and neighbours a tool result can hold.
/// Nothing listed may come out in clear. The rows marked `Clear` hold no identifier
/// the hook claims to catch, and README.md lists each shape.
const ADVERSARIAL: &[(&str, &str, &[&str], Expect)] = &[
    // M1: JSON escapes, a full stop glued to a word, paths and file names.
    (
        "json escaped newline after",
        r#"{"output":"TFN: 123456782\nName: Jane Citizen"}"#,
        &[T],
        Expect::Masked,
    ),
    (
        "json escaped newline before",
        r#"{"output":"Name: Jane Citizen\n123456782 is her TFN"}"#,
        &[T],
        Expect::Masked,
    ),
    (
        "json escaped tab",
        r#"{"stdout":"Jane\t123456782\tNSW"}"#,
        &[T],
        Expect::Masked,
    ),
    (
        "json escaped quote",
        r#"{"text":"TFN \"123456782\" on file"}"#,
        &[T],
        Expect::Masked,
    ),
    ("json number", r#"{"tfn":123456782,"name":"x"}"#, &[T], Expect::Masked),
    (
        "full stop glued to a word",
        "Her TFN is 123456782.Please confirm",
        &[T],
        Expect::Masked,
    ),
    ("windows path", r"C:\clients\123456782\return.pdf", &[T], Expect::Masked),
    ("unix path", "/work/51824753556/tb.csv", &[A], Expect::Masked),
    ("file name", "Scan_123456782.pdf", &[T], Expect::Masked),
    (
        "url path",
        "https://example.com/clients/123456782",
        &[T],
        Expect::Masked,
    ),
    (
        "url query",
        "https://example.com/c?tfn=123456782&x=y",
        &[T],
        Expect::Masked,
    ),
    ("email local part", "123456782@example.com", &[T], Expect::Masked),
    ("abn email local part", "51824753556@example.com", &[A], Expect::Masked),
    // M2: another number beside the identifier.
    (
        "csv then amount",
        "Jane Citizen,123456782,45000.00",
        &[T],
        Expect::Masked,
    ),
    (
        "csv tfn abn date",
        "Jane Citizen,123456782,51824753556,2026-06-30",
        &[T, A],
        Expect::Masked,
    ),
    ("tsv", "Jane Citizen\t123456782\t30/06/2026", &[T], Expect::Masked),
    ("json array", "[123456782, 51824753556]", &[T, A], Expect::Masked),
    (
        "followed by a year",
        "TFN 123456782 2026 return lodged",
        &[T],
        Expect::Masked,
    ),
    ("comma list", "TFNs: 123456782, 123456715", &[T, T2], Expect::Masked),
    ("id column first", "17,123456782,Jane", &[T], Expect::Masked),
    ("row number first", "1. 123456782 Jane", &[T], Expect::Masked),
    ("slash then label", "TFN:123456782/DOB:1980", &[T], Expect::Masked),
    ("csv acn", "x,004085616,7", &[C], Expect::Masked),
    ("csv spaced abn", "x,51 824 753 556,7", &[A], Expect::Masked),
    ("tsv medicare", "Jane\t2123456701\t2026", &[M], Expect::Masked),
    ("dollar sign", "$123456782", &[T], Expect::Masked),
    // M3: wrapped across a line break and ending a sentence.
    (
        "wrapped sentence end",
        "Her tax file number is 123 456\n782.\nShe lodged late.",
        &[T],
        Expect::Masked,
    ),
    ("wrapped end of text", "TFN: 123 456\n782.", &[T], Expect::Masked),
    (
        "wrapped abn",
        "The trust's ABN is 51 824 753\n556. It is registered for GST.",
        &[A],
        Expect::Masked,
    ),
    ("wrapped mid sentence", "client 123 456\n782 here", &[T], Expect::Masked),
    // M4: 2 reference numbers on one card, and a bare card then a referenced one.
    (
        "medicare 2 references",
        "Medicare 2123 45670 1/1 and spouse 2123 45670 1/2",
        &[M],
        Expect::Masked,
    ),
    (
        "medicare bare then reference",
        "2123456701 then 2123 45670 1/3",
        &[M],
        Expect::Masked,
    ),
    // M5: a labelled number of 8 digits, or failing its check.
    ("labelled 8 digits", "TFN: 12345678", &["12345678"], Expect::Masked),
    (
        "labelled failing check",
        "TFN: 123456789",
        &["123456789"],
        Expect::Masked,
    ),
    (
        "labelled failing check then year",
        "TFN 123456789 2026",
        &["123456789"],
        Expect::Masked,
    ),
    // S1: glued to a word character.
    ("glued letter before", r#"{"id":"C123456782"}"#, &[T], Expect::Masked),
    ("glued underscore before", "ref_123456782", &[T], Expect::Masked),
    ("glued letters after", "123456782abc", &[T], Expect::Masked),
    ("glued label", "TFN123456782", &[T], Expect::Masked),
    // S4: separators.
    ("spaces", "client 123 456 782 here", &[T], Expect::Masked),
    ("hyphens", "client 123-456-782 here", &[T], Expect::Masked),
    (
        "en dashes",
        "client 123\u{2013}456\u{2013}782 here",
        &[T],
        Expect::Masked,
    ),
    ("dots", "client 123.456.782 here", &[T], Expect::Masked),
    (
        "no-break spaces",
        "client 123\u{a0}456\u{a0}782 here",
        &[T],
        Expect::Masked,
    ),
    (
        "thin spaces",
        "client 123\u{2009}456\u{2009}782 here",
        &[T],
        Expect::Masked,
    ),
    (
        "narrow no-break spaces",
        "client 123\u{202f}456\u{202f}782 here",
        &[T],
        Expect::Masked,
    ),
    (
        "zero-width space",
        "client 123\u{200b}456782 here",
        &[T],
        Expect::Masked,
    ),
    (
        "full-width digits",
        "client \u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff18}\u{ff12} here",
        &["\u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff18}\u{ff12}"],
        Expect::Masked,
    ),
    ("hyphenated abn", "ABN 51-824-753-556", &[A], Expect::Masked),
    ("spaced acn", "ACN 004 085 616", &[C], Expect::Masked),
    (
        "medicare no-break spaces",
        "card 2123\u{a0}45670\u{a0}1",
        &[M],
        Expect::Masked,
    ),
    // Clear: a check that passes only on a window starting or ending inside a digit
    // group belongs to a longer, different number; masking every such window would
    // mask most long numbers. README.md lists this.
    ("10-digit run holding a tfn", "ref 9123456782", &[], Expect::Clear),
    ("12-digit run holding a tfn", "invoice 912345678234", &[], Expect::Clear),
    // Clear: no check and no label, so nothing says it is an identifier.
    ("unlabelled 8 digits", "batch 12345678", &[], Expect::Clear),
    ("unlabelled failing check", "invoice 123456789", &[], Expect::Clear),
    ("amounts and a date", "Total 45000.00 on 30/06/2026", &[], Expect::Clear),
];

#[test]
fn adversarial_inputs_are_masked_and_restore_exactly_never_clear() {
    let mut failures = Vec::new();
    for &(name, input, digits, expect) in ADVERSARIAL {
        let mut map = test_map();
        let masked = mask_tool_result(input, &mut map).unwrap();
        let ok = match expect {
            Expect::Clear => masked == input,
            Expect::Masked => {
                let left = patterns::digits(&HOOK_PLACEHOLDER.replace_all(&masked, "#"));
                digits.iter().all(|d| !left.contains(d))
                    && restore_tool_arguments(&masked, &map).unwrap() == RestoreOutcome::Restored(input.into())
            }
        };
        if !ok {
            failures.push(format!("{name}: {input:?} -> {masked:?}"));
        }
    }
    assert!(ADVERSARIAL.len() >= 40);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn distinct_medicare_references_get_distinct_placeholders() {
    let mut map = test_map();
    let masked = mask_tool_result("2123 45670 1/1 and 2123 45670 1/2", &mut map).unwrap();
    assert_eq!(masked, tag("HOOK_MEDICARE_01 and HOOK_MEDICARE_02"));
}

#[test]
fn a_glued_placeholder_restores_or_refuses() {
    let mut map = test_map();
    let masked = mask_tool_result(r#"{"id":"C123456782"}"#, &mut map).unwrap();
    assert_eq!(masked, tag(r#"{"id":"CHOOK_TFN_01"}"#));
    assert_eq!(
        restore_tool_arguments(&tag("xHOOK_TFN_01y and HOOK_TFN_99z"), &map).unwrap(),
        RestoreOutcome::Unmapped(vec![tag("HOOK_TFN_99")])
    );
    assert_eq!(
        restore_tool_arguments(&tag("xHOOK_TFN_01y"), &map).unwrap(),
        RestoreOutcome::Restored("x123456782y".into())
    );
}

#[test]
fn a_number_beside_a_label_with_no_check_masks_as_number() {
    let mut map = test_map();
    let masked = mask_tool_result("TFN 123456789 2026", &mut map).unwrap();
    assert_eq!(masked, tag("TFN HOOK_NUMBER_01"));
}
