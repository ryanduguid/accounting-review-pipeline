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
        tag(r#"{"client_tfn":"HOOK_TFN_01","abn":"HOOK_ABN_01","medicare":"HOOK_MEDICARE_01/1"}"#)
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
fn redact_placeholders_are_read_like_any_digits_and_never_restored() {
    let mut map = test_map();
    let masked = mask_tool_result("TFN_01 is TFN 123456782", &mut map).unwrap();
    assert_eq!(masked, tag("TFN_01 is TFN HOOK_TFN_01"));
    assert_eq!(
        restore_tool_arguments(&tag("TFN_01 and HOOK_TFN_01"), &map).unwrap(),
        RestoreOutcome::Restored("TFN_01 and 123456782".into())
    );
    // No exception: digits the reader joins to the placeholder's go into one
    // placeholder with them; joined to none, the placeholder is left whole.
    for (input, want) in [
        ("TFN_01 123456782", "TFN_HOOK_NUMBER_01"),
        ("TFN_01 12345678 x", "TFN_HOOK_NUMBER_01 x"),
        ("ABN_51 824 753 556", "ABN_HOOK_ABN_01"),
        ("TFN_12 345 678", "TFN_HOOK_NUMBER_01"),
        ("TFN_12 345 678 2024", "TFN_HOOK_NUMBER_01"),
        ("TFN_123456782", "TFN_HOOK_TFN_01"),
        ("TFN_01 TFN_02 123456782", "TFN_01 TFN_HOOK_NUMBER_01"),
        ("TFN_01", "TFN_01"),
        ("TFN_01 TFN_02", "TFN_01 TFN_02"),
        ("TFN 123456782 TFN_01", "TFN HOOK_TFN_01 TFN_01"),
        // A letter, or 2 separators, ends the reader's run.
        ("TFN_01 x 123456782", "TFN_01 x HOOK_TFN_01"),
        ("TFN_01, 123456782", "TFN_01, HOOK_TFN_01"),
    ] {
        let mut map = test_map();
        let masked = mask_tool_result(input, &mut map).unwrap();
        assert_eq!(masked, tag(want), "{input}");
        assert_eq!(
            restore_tool_arguments(&masked, &map).unwrap(),
            RestoreOutcome::Restored(input.into())
        );
    }
    let held = "TFN_01 HOOK_0000000B_TFN_01";
    assert_eq!(mask_tool_result(held, &mut test_map()).unwrap(), held);
}

/// A placeholder of this map's generation that the map has not issued was typed:
/// no identifier is ever issued it, in the same call or a later one, and restore
/// gives the text back exactly.
#[test]
fn a_typed_placeholder_of_this_generation_is_never_issued_and_restores_as_typed() {
    let restored = |text: &str, map: &SessionMap| restore_tool_arguments(text, map).unwrap();
    // With `TFN_01` issued, the next TFN was issued the typed `TFN_02`, so restore
    // turned the typed text into the identifier.
    let mut map = test_map();
    mask_tool_result("TFN 123456782", &mut map).unwrap();
    let input = tag("note HOOK_TFN_02 and TFN 123456715");
    let masked = mask_tool_result(&input, &mut map).unwrap();
    assert_eq!(masked, tag("note HOOK_TFN_02 and TFN HOOK_TFN_03"));
    assert_eq!(restored(&masked, &map), RestoreOutcome::Restored(input));

    for (kind, text, clear) in [
        ("TFN", "123 456 782", "123 456 782"),
        ("ABN", "51 824 753 556", "51 824 753 556"),
        ("ACN", "ACN 004 085 616", "004 085 616"),
        ("MEDICARE", "Medicare 2123 45670 1/1", "2123 45670 1"),
        ("NUMBER", "TFN_12 345 678", "12 345 678"),
    ] {
        let (first, second) = (tag(&format!("HOOK_{kind}_01")), tag(&format!("HOOK_{kind}_02")));
        let typed = format!("{first} {second} {first}");
        let input = format!("{typed}, {kind}_01, HOOK_{kind}_01, {text}");
        for earlier in [false, true] {
            let mut map = test_map();
            if earlier {
                assert_eq!(mask_tool_result(&typed, &mut map).unwrap(), typed);
            }
            let masked = mask_tool_result(&input, &mut map).unwrap();
            assert!(
                masked.starts_with(&typed) && !masked.contains(clear),
                "{input} -> {masked}"
            );
            assert!(
                map.entries
                    .iter()
                    .all(|e| e.value == e.placeholder || (e.placeholder != first && e.placeholder != second)),
                "{input}"
            );
            assert_eq!(restored(&masked, &map), RestoreOutcome::Restored(input.clone()));
            assert_eq!(restored(&typed, &map), RestoreOutcome::Restored(typed.clone()));
        }
    }
}

/// A typed placeholder never moves its kind's next ordinal, even at the largest
/// ordinal, where moving it would overflow.
#[test]
fn a_typed_placeholder_never_moves_the_next_ordinal() {
    for typed in [tag("HOOK_TFN_50"), tag(&format!("HOOK_TFN_{}", usize::MAX))] {
        let mut map = test_map();
        assert_eq!(mask_tool_result(&typed, &mut map).unwrap(), typed);
        assert_eq!(
            mask_tool_result("TFN 123456782", &mut map).unwrap(),
            tag("TFN HOOK_TFN_01")
        );
        let input = format!("{typed} TFN 123456782");
        let mut map = test_map();
        let masked = mask_tool_result(&input, &mut map).unwrap();
        assert_eq!(masked, format!("{typed} {}", tag("TFN HOOK_TFN_01")));
        assert_eq!(
            restore_tool_arguments(&masked, &map).unwrap(),
            RestoreOutcome::Restored(input)
        );
    }
}

/// A label glued to the digit or letter before it is still a label, on its line
/// (any kind) and in every labelled match (across a line break, joined by points);
/// so is one after a JSON escape, which ends in a letter.
#[test]
fn a_label_glued_to_a_digit_or_letter_is_read() {
    let mut rows = Vec::new();
    for before in ["2024", "client", r"x\n"] {
        for label in [
            "tfn",
            "abn",
            "acn",
            "medicare",
            "Tax file number",
            "business number",
            "company number",
        ] {
            rows.push((format!("{before}{label}: 12345678 x"), "12345678"));
            rows.push((format!("12345678 ({before}{label})"), "12345678"));
        }
        for (label, number) in [
            ("TFN", "12.345.678"),
            ("ABN", "12.345.678.901"),
            ("ACN", "123.456.781"),
            ("Medicare", "1234.56789.0"),
        ] {
            rows.push((format!("{before}{label}:\n{number}"), number));
        }
    }
    rows.push(("51824753556tfn: 12345678".into(), "12345678"));
    assert_identifiers_masked(&rows.iter().map(|(input, id)| (input.as_str(), *id)).collect::<Vec<_>>());
}

#[test]
fn a_label_with_a_plural_or_number_word_glued_after_it_is_read() {
    let mut rows = Vec::new();
    for label in [
        "TFN",
        "abn",
        "Acn",
        "medicare",
        "tax file",
        "business number",
        "company number",
    ] {
        for after in ["s", "Number", "_no", "No", "nos", "num", "Numbers"] {
            rows.push((format!("{label}{after}: 12345678 x"), "12345678"));
            rows.push((format!("12345678 ({label}{after})"), "12345678"));
        }
    }
    rows.push((r#"{"clientTfnNumber":"12345678"}"#.into(), "12345678"));
    assert_identifiers_masked(&rows.iter().map(|(input, id)| (input.as_str(), *id)).collect::<Vec<_>>());
}

/// Masks each input on a fresh map: its identifier must lie inside one placeholder
/// and the text restore exactly, unless it holds another map's placeholder.
fn assert_identifiers_masked(rows: &[(&str, &str)]) {
    for &(input, identifier) in rows {
        let mut map = test_map();
        let masked = mask_tool_result(input, &mut map).unwrap();
        let at = input.find(identifier).unwrap();
        assert!(
            inside(&covered(input, &masked, &map), (at, at + identifier.len())),
            "{input:?} -> {masked:?}"
        );
        let restored = restore_tool_arguments(&masked, &map).unwrap();
        if !input.contains("HOOK_") {
            assert_eq!(restored, RestoreOutcome::Restored(input.into()), "{input:?}");
        }
    }
}

/// A checked identifier that starts in a `redact` placeholder's digits
/// keeps its first digit masked in a grouping the table does not list, and when the
/// reader's group runs past the placeholder through a zero-width character, soft
/// hyphen, reference or escape.
#[test]
fn an_identifier_in_any_grouping_starting_in_a_redact_placeholder_is_masked() {
    assert_identifiers_masked(&[
        ("ABN_51 824753556 001", "51 824753556"),
        ("ABN_51 8247 53556 2024.pdf", "51 8247 53556"),
        ("ABN_51-824753556-001", "51-824753556"),
        ("ENTITY_51 824753556 001 ABN", "51 824753556"),
        ("TFN_12 3456 782 2024", "12 3456 782"),
        ("TFN_123 456782 2024", "123 456782"),
        ("TFN_123 456782 30/06/2026", "123 456782"),
        ("TFN_12-3456-782-2024.pdf", "12-3456-782"),
        ("client TFN PERSON_123 456782 2024", "123 456782"),
        ("PERSON_123 456782 2024 (TFN)", "123 456782"),
        ("ACN_004 085616 2024", "004 085616"),
        ("MEDICARE_21 2345 6701 2024", "21 2345 6701"),
        ("MEDICARE_212 3456701 1", "212 3456701"),
        ("TFN_12\u{200b}3456782000", "12\u{200b}3456782"),
        ("TFN_12\u{ad}3456782\u{ad}2024", "12\u{ad}3456782"),
        ("TFN_12&#51;456782000", "12&#51;456782"),
        ("TFN_12\x5cu0033456782000", "12\x5cu0033456782"),
        ("TFN_123456782000", "123456782"),
        ("ABN_51\u{200b}824753556001", "51\u{200b}824753556"),
        ("PERSON_12\u{200b}3456782000", "12\u{200b}3456782"),
    ]);
}

/// Round 6 M1: a checked identifier that starts in a `redact` placeholder's digits
/// keeps its first digit masked, whatever digits, decimals, dates or file names
/// follow it.
#[test]
fn an_identifier_starting_in_a_redact_placeholder_is_masked_whatever_follows() {
    assert_identifiers_masked(&[
        ("TFN_123 456 782.50", "123 456 782"),
        ("TFN_123 456 782 2024.pdf", "123 456 782"),
        ("TFN_123-456-782-2024.pdf", "123-456-782"),
        ("TFN_123 456 782 2026-06-30", "123 456 782"),
        ("ABN_51 824 753 556 001", "51 824 753 556"),
        ("ABN_51 824 753 556.50", "51 824 753 556"),
        ("ABN_51-824-753-556-001", "51-824-753-556"),
        ("ENTITY_51 824 753 556 001", "51 824 753 556"),
        ("ACN_004 085 616 2024", "004 085 616"),
        ("PERSON_123 456 782.50", "123 456 782"),
        ("TFN_123 456 782 30/06/2026", "123 456 782"),
        ("TFN_123 456 782,450.00", "123 456 782"),
        ("TFN_123456782 12345678", "123456782"),
        ("TFN_123456782.50", "123456782"),
        ("MEDICARE_2123 45670 1 2024", "2123 45670 1"),
        ("TFN_123 456 782 51 824 753 556", "123 456 782"),
        ("TFN_123 456 782 51 824 753 556", "51 824 753 556"),
        ("TFN_01 123 456 782 2024.pdf", "123 456 782"),
        ("TFN_123 456 782 HOOK_0000000B_TFN_01", "123 456 782"),
        // The reader's digits, not the text's: a reference, a zero-width space, a wrap.
        ("TFN_12&#51; 456 782.50", "12&#51; 456 782"),
        ("TFN_12\u{200b}3 456 782.50", "12\u{200b}3 456 782"),
        ("TFN_123\n456 782 2024", "123\n456 782"),
    ]);
    // The control rows: the identifier alone, and a placeholder no identifier starts
    // in, masked with the number it is joined to.
    for (input, want) in [
        ("TFN_123 456 782", "TFN_HOOK_TFN_01"),
        ("TFN_01 123 456 782 2024.pdf", "TFN_HOOK_NUMBER_01.pdf"),
    ] {
        assert_eq!(mask_tool_result(input, &mut test_map()).unwrap(), tag(want), "{input}");
    }
}

/// Round 6 S1: a placeholder already in the text is read whole even when markup
/// opens straight before it, so a generation in decimal digits is never masked.
#[test]
fn a_placeholder_behind_markup_is_never_read_as_digits() {
    let mut map = SessionMap {
        generation: "12345678".into(),
        entries: Vec::new(),
    };
    assert_eq!(
        mask_tool_result("TFN 123456782", &mut map).unwrap(),
        "TFN HOOK_12345678_TFN_01"
    );
    for input in [
        "TFN: <HOOK_12345678_TFN_01>",
        "TFN: </HOOK_12345678_TFN_01>",
        "TFN: <xHOOK_12345678_TFN_01>",
        "ABN <HOOK_12345678_TFN_01@example.com>",
        "TFN: HOOK_12345678_TFN_01",
        "<a href=\"HOOK_12345678_TFN_01\">TFN</a>",
    ] {
        assert_eq!(mask_tool_result(input, &mut map).unwrap(), input);
        assert_eq!(map.entries.len(), 1, "{input}");
    }
    assert_eq!(
        mask_tool_result("TFN: <HOOK_12345678_TFN_01> 123 456 715", &mut map).unwrap(),
        "TFN: <HOOK_12345678_TFN_01> HOOK_12345678_TFN_02"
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

/// Round 5 N2: before the first `post-tool`, `pre-tool` reads the missing map as
/// empty: text with no placeholder passes, a placeholder is refused, nothing is made.
#[test]
fn hook_file_io_round_trip_and_missing_session_map() {
    let tmp = ignored_repo();
    let session = tmp.path().join("session.json");
    let input = tmp.path().join("in.json");
    let masked_path = tmp.path().join("masked.json");
    let restored_path = tmp.path().join("restored.json");
    fs::write(&input, "ACN 004 085 616\n").unwrap();

    for (args, code, written) in [
        ("HOOK_0000000A_ACN_01", 2, ""),
        (r#"{"path":"notes.txt"}"#, 0, r#"{"path":"notes.txt"}"#),
    ] {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(
            run_hook_io("pre-tool", &session, None, None, args.as_bytes(), &mut out, &mut err),
            code
        );
        assert_eq!(String::from_utf8(out).unwrap(), written);
        assert!(!session.exists());
    }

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
    Assigner::new(&mut new).assign("tfn", "123456707".into(), "123 456 707");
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

/// A session map that cannot be saved fails post-tool before any output, and the
/// fault comes before the first write, so the saved map is unchanged.
#[test]
fn a_session_map_that_cannot_be_saved_fails_post_tool() {
    let tmp = ignored_repo();
    let session = tmp.path().join("session.json");
    post_tool(&session, "TFN 123456782");
    let saved = fs::read(&session).unwrap();
    let _hook = crate::faults::install(crate::faults::failing("write_session_map"));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_hook_io(
        "post-tool",
        &session,
        None,
        None,
        "TFN 123456715".as_bytes(),
        &mut out,
        &mut err,
    );
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert_eq!(String::from_utf8(err).unwrap(), "error: injected\n");
    assert_eq!(fs::read(&session).unwrap(), saved);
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

const T: &str = "123456782";
const T2: &str = "123456715";
const A: &str = "51824753556";
const C: &str = "004085616";
const M: &str = "2123456701";

/// Each identifier kind beside separators and neighbours a tool result can hold.
/// None of the listed digits may come out in clear, and pre-tool restores each
/// input exactly.
const ADVERSARIAL: &[(&str, &str, &[&str])] = &[
    // Round 1: JSON escapes, a full stop glued to a word, paths and file names.
    (
        "json escaped newline after",
        r#"{"output":"TFN: 123456782\nName: Jane Citizen"}"#,
        &[T],
    ),
    (
        "json escaped newline before",
        r#"{"output":"Name: Jane Citizen\n123456782 is her TFN"}"#,
        &[T],
    ),
    ("json escaped tab", r#"{"stdout":"Jane\t123456782\tNSW"}"#, &[T]),
    ("json escaped quote", r#"{"text":"TFN \"123456782\" on file"}"#, &[T]),
    ("json number", r#"{"tfn":123456782,"name":"x"}"#, &[T]),
    ("full stop glued to a word", "Her TFN is 123456782.Please confirm", &[T]),
    ("windows path", r"C:\clients\123456782\return.pdf", &[T]),
    ("unix path", "/work/51824753556/tb.csv", &[A]),
    ("file name", "Scan_123456782.pdf", &[T]),
    ("url path", "https://example.com/clients/123456782", &[T]),
    ("url query", "https://example.com/c?tfn=123456782&x=y", &[T]),
    ("email local part", "123456782@example.com", &[T]),
    ("abn email local part", "51824753556@example.com", &[A]),
    // Round 1: another number beside the identifier.
    ("csv then amount", "Jane Citizen,123456782,45000.00", &[T]),
    (
        "csv tfn abn date",
        "Jane Citizen,123456782,51824753556,2026-06-30",
        &[T, A],
    ),
    ("tsv", "Jane Citizen\t123456782\t30/06/2026", &[T]),
    ("json array", "[123456782, 51824753556]", &[T, A]),
    ("followed by a year", "TFN 123456782 2026 return lodged", &[T]),
    ("comma list", "TFNs: 123456782, 123456715", &[T, T2]),
    ("id column first", "17,123456782,Jane", &[T]),
    ("row number first", "1. 123456782 Jane", &[T]),
    ("slash then label", "TFN:123456782/DOB:1980", &[T]),
    ("csv acn", "x,004085616,7", &[C]),
    ("csv spaced abn", "x,51 824 753 556,7", &[A]),
    ("tsv medicare", "Jane\t2123456701\t2026", &[M]),
    ("dollar sign", "$123456782", &[T]),
    // Round 1: wrapped across a line break and ending a sentence.
    (
        "wrapped sentence end",
        "Her tax file number is 123 456\n782.\nShe lodged late.",
        &[T],
    ),
    ("wrapped end of text", "TFN: 123 456\n782.", &[T]),
    (
        "wrapped abn",
        "The trust's ABN is 51 824 753\n556. It is registered for GST.",
        &[A],
    ),
    ("wrapped mid sentence", "client 123 456\n782 here", &[T]),
    ("wrapped across crlf", "client 123 456\r\n782 here", &[T]),
    // Round 1: reference numbers on a card.
    (
        "medicare 2 references",
        "Medicare 2123 45670 1/1 and spouse 2123 45670 1/2",
        &[M],
    ),
    ("medicare then reference", "2123456701 then 2123456701/3", &[M]),
    // Round 1: a labelled number of 8 digits, or failing its check.
    ("labelled 8 digits", "TFN: 12345678", &["12345678"]),
    ("labelled failing check", "TFN: 123456789", &["123456789"]),
    ("labelled failing check then year", "TFN 123456789 2026", &["123456789"]),
    // Round 1: glued to a word character.
    ("glued letter before", r#"{"id":"C123456782"}"#, &[T]),
    ("glued underscore before", "ref_123456782", &[T]),
    ("glued letters after", "123456782abc", &[T]),
    ("glued label", "TFN123456782", &[T]),
    // Round 1: separators.
    ("spaces", "client 123 456 782 here", &[T]),
    ("hyphens", "client 123-456-782 here", &[T]),
    ("en dashes", "client 123\u{2013}456\u{2013}782 here", &[T]),
    ("dots", "client 123.456.782 here", &[T]),
    ("no-break spaces", "client 123\u{a0}456\u{a0}782 here", &[T]),
    ("thin spaces", "client 123\u{2009}456\u{2009}782 here", &[T]),
    ("narrow no-break spaces", "client 123\u{202f}456\u{202f}782 here", &[T]),
    ("zero-width space", "client 123\u{200b}456782 here", &[T]),
    (
        "full-width digits",
        "client \u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff18}\u{ff12} here",
        &["\u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff18}\u{ff12}"],
    ),
    ("hyphenated abn", "ABN 51-824-753-556", &[A]),
    ("spaced acn", "ACN 004 085 616", &[C]),
    ("medicare no-break spaces", "card 2123\u{a0}45670\u{a0}1", &[M]),
    // Round 2: an amount under 1,000 after an identifier.
    ("tfn then cents", "Jane Citizen,123456782,450.00", &[T]),
    ("spaced tfn then cents", "Jane Citizen,123 456 782,450.00", &[T]),
    (
        "header then tfn and cents",
        "Name,TFN,Tax withheld\nJane Citizen,123456782,450.00",
        &[T],
    ),
    (
        "tfn abn then cents",
        "Name,TFN,ABN,Amount\nJane Citizen,123456782,51824753556,999.00",
        &[T, A],
    ),
    ("medicare then cents", "Jane,2123456701,450.00", &[M]),
    ("acn then cents", "Acme,004085616,999.99", &[C]),
    ("json array tfn then cents", "[123456782,450.00]", &[T]),
    ("tfn written with cents", "Ref 123456782.15 on file", &[T]),
    ("spaced medicare then cents", "Jane,2123 45670 1,450.00", &[M]),
    // Round 2: a TFN or ABN inside a longer unbroken run masks the whole run.
    ("10-digit run holding a tfn", "ref 9123456782", &["9123456782"]),
    ("12-digit run holding a tfn", "invoice 912345678234", &["912345678234"]),
    (
        "payment reference number",
        "EFT code 551001397796607701",
        &["551001397796607701"],
    ),
    (
        "labelled payment reference number",
        "PRN: 551002639012917521",
        &["551002639012917521"],
    ),
    (
        "fixed-width record",
        "628DINBS12345678201011980CITIZEN",
        &["12345678201011980"],
    ),
    ("tfn glued to a year", "key 1234567822026", &[T]),
    ("tfn after leading zeros", "id 00123456782", &[T]),
    // Round 2: an identifier beside another group.
    ("tfn then a group", "ids 123 456 782 004 end", &[T]),
    ("abn then branch", "ABN 51 824 753 556 001", &[A]),
    ("unlabelled abn then branch", "Acme 51 824 753 556 001", &[A]),
    // Round 2: escapes and character references between digit groups.
    ("json escaped wrap", r#"{"t":"TFN: 123 456\n782."}"#, &[T]),
    (
        "json escaped wrap mid sentence",
        r#"{"t":"Her tax file number is 123 456\n782 and she lodged late."}"#,
        &[T],
    ),
    ("json escaped tabs", r#"{"t":"client 123\t456\t782 here"}"#, &[T]),
    (
        "json escaped no-break spaces",
        r#"{"t":"client 123\u00a0456\u00a0782 here"}"#,
        &[T],
    ),
    (
        "numeric character references",
        "client 123&#160;456&#160;782 here",
        &[T],
    ),
    // Round 3 M1: a field ending in a digit before the identifier, and gaps
    // written as escapes before an amount.
    ("date of birth first", "Jane,01/02/1980,123 456 782,450.00", &[T]),
    ("year first", "Jane,2000,51 824 753 556,450.00", &[A]),
    ("date then spaced medicare", "05/03/2007,2123 45670 1,469.68", &[M]),
    ("row number, name and year first", "7,Jane,2000,123 456 782,450", &[T]),
    ("named no-break spaces", "Jane,123&nbsp;456&nbsp;782,450.00", &[T]),
    ("hex character references", "Jane,123&#xA0;456&#xA0;782,450.00", &[T]),
    (
        "json no-break spaces then cents",
        r#"{"r":"Jane,123\u00a0456\u00a0782,450.00"}"#,
        &[T],
    ),
    ("json tabs then cents", r#"{"r":"Jane,123\t456\t782,450.00"}"#, &[T]),
    ("ideographic spaces", "Jane,123\u{3000}456\u{3000}782,450.00", &[T]),
    ("tab-joined medicare", "Jane\t2123\t45670\t1\t450.00", &[M]),
    // Round 3 M2: a date, row number or amount before the identifier, and an
    // identifier written with thousands separators.
    ("iso date first", "2026-06-30,123 456 782,Jane", &[T]),
    ("row number before a spaced tfn", "17,123 456 782,Jane", &[T]),
    ("financial year first", "FY26,123 456 782,Jane", &[T]),
    ("address first", "1 Main St,Unit 7,123 456 782", &[T]),
    ("phone first", "+61 412 345 678,123 456 782", &[T]),
    ("amount first", "Client,12,345,123 456 782", &[T]),
    ("quoted grouped tfn", r#"Jane,"123,456,782",450.00"#, &[T]),
    ("tab-separated grouped tfn", "Jane\t123,456,782\t450.00", &[T]),
    ("grouped tfn with cents", r#"Jane,"123,456,782.00",450.00"#, &[T]),
    ("grouped tfn inside a larger amount", "Total 1,123,456,782 2026", &[T]),
    ("grouped abn", "Acme 51,824,753,556 x", &[A]),
    ("grouped medicare", "card 2,123,456,701 x", &[M]),
    // Round 3 M4, and escaped digits.
    (
        "full-width medicare",
        "card \u{ff12}\u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff10}\u{ff11} x",
        &["\u{ff12}\u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}\u{ff17}\u{ff10}\u{ff11}"],
    ),
    ("escaped digit", "client &#49;23456782 here", &["23456782"]),
    (
        "json escaped digit",
        r#"{"t":"client \u003123456782 here"}"#,
        &["23456782"],
    ),
    // Round 4: any grouping inside one quoted, markup or table cell.
    ("quoted cell grouping", r#"Jane,"1234 56782",450.00"#, &[T]),
    ("markup cell grouping", "<td>12 3456 782</td>", &[T]),
    ("table cell grouping", "| 1234-56782 | x |", &[T]),
    (
        "markup around groups",
        "<span>123</span> <span>456</span> <span>782</span>",
        &[T],
    ),
    (
        "named references",
        "Tom &amp; Co &quot;123 456 782&quot; &ensp;&#; & y;",
        &[T],
    ),
    // Round 5 M1: a tag, reference or escape never hides the digits it holds or
    // the digits after it, attributes included.
    (
        "address in angle brackets",
        "Jane Citizen <jane123456782@example.com>",
        &[T],
    ),
    ("abn address in angle brackets", "Jane <j51824753556@example.com>", &[A]),
    ("path in angle brackets", "<clients/123456782/notes.txt>", &[T]),
    ("tag-like name", "<x123456782>", &[T]),
    ("labelled tag-like name", "TFN <x123456782>", &[T]),
    ("medicare in a tag-like name", "see <ref2123456701> card", &[M]),
    ("groups in a tag-like name", "<b123 456 782>", &[T]),
    ("generic type", "Vec<u123456782>", &[T]),
    ("comparison", "if a<b123456782 then", &[T]),
    ("attribute", r#"<td data-id="123456782">x</td>"#, &[T]),
    ("reference-like digits", "Smith&123456782;450", &[T]),
    ("reference-like word", "x&123456782;y", &[T]),
    ("reference-like name", "&t123456782;", &[T]),
    ("escape-like path", r"C:\clients\u123456782\notes.txt", &[T]),
    ("escape-like abn path", r"D:\users\u51824753556.pdf", &[A]),
    ("escape-like digits", r"\u123456782", &[T]),
];

/// Inputs the hook must leave unchanged: numbers it must not join, and each
/// residue README.md states.
const CLEAR: &[&str] = &[
    // Columns and amounts are never joined into one number.
    "Sales\t5,928,990\t86,932,803",
    "Sales 1,123,456 782,000",
    "| Sales | 1,123 | 456,782 | 9 |",
    "INV 1234502 30/06/2026 paid",
    "Total 45000.00 on 30/06/2026",
    "Sales\t376005\t359994",
    "Sales 376005 359994",
    "ratio 0.123456782",
    // No check and no label, so nothing says it is an identifier.
    "batch 12345678",
    "invoice 123456789",
    "ref 1111111111 paid",
    // A word that starts with a label but goes on past a plural or number word.
    "abnormal 12345678",
    "acne 12345678",
    "tax filer 12345678",
    "tfnotes 12345678",
    "tfnId: 12345678",
    "TFNs: 12.345.678",
    // Residues: groups split by a field delimiter, 2 spaces or a comma out of
    // comma form; an unusual grouping outside a cell; a TFN inside a longer
    // number printed in groups; digits glued to a placeholder.
    "| 123 | 456 | 782 |",
    "client 123  456  782 here",
    "Client,123456,782,450.00",
    "Jane,1234 56782,450.00",
    "EFT code 5510 0946 1697 9040 21",
    "HOOK_12345678_TFN_01123 456 782",
    // Round 5 N4: groupings and encodings rule 2 does not join, and digits after
    // a point in a file name.
    "Tax file number: 123/456/782",
    "report.2026.123456782.csv",
    "card 21234567011",
    "card 2123 45670 11",
    "Jane\t1234 56782\t450.00",
    "> TFN is 123 456\n> 782",
    "id 123+456+782",
    "id 51%20824%20753%20556",
    "id 123&ndash;456&ndash;782",
    "id 123&numsp;456&numsp;782",
    "id 123&shy;456&shy;782",
    "id 123\u{200e}456\u{200e}782",
    "id 123\u{2063}456\u{2063}782",
    r"id \u00a123456782",
    r"id \u2123\u200745670\u20071",
];

#[test]
fn adversarial_inputs_are_masked_and_restore_exactly_never_clear() {
    let mut failures = Vec::new();
    for &(name, input, digits) in ADVERSARIAL {
        let mut map = test_map();
        let masked = mask_tool_result(input, &mut map).unwrap();
        let left = patterns::digits(&HOOK_PLACEHOLDER.replace_all(&masked, "#"));
        if digits.iter().any(|d| left.contains(d))
            || restore_tool_arguments(&masked, &map).unwrap() != RestoreOutcome::Restored(input.into())
        {
            failures.push(format!("{name}: {input:?} -> {masked:?}"));
        }
    }
    for &input in CLEAR {
        let masked = mask_tool_result(input, &mut test_map()).unwrap();
        if masked != input {
            failures.push(format!("clear: {input:?} -> {masked:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_placeholder_never_cuts_an_amount_a_date_or_decimals() {
    for (input, want) in [
        (
            "ABN 51 824 753 556    52,300.00    11,167.00    41,133.00",
            "ABN HOOK_ABN_01    52,300.00    11,167.00    41,133.00",
        ),
        (
            "TFN 123 456 782  1,450.00  2,300.00",
            "TFN HOOK_TFN_01  1,450.00  2,300.00",
        ),
        ("Jane Citizen,123456782,450.00", "Jane Citizen,HOOK_TFN_01,450.00"),
        ("Jane Citizen,123 456 782,450.00", "Jane Citizen,HOOK_TFN_01,450.00"),
        ("Units 310 311 267,365.39", "Units HOOK_ACN_01,365.39"),
        ("2000-06-15,842 331 580,224820.70", "2000-06-15,HOOK_TFN_01,224820.70"),
        ("Ph 0412 345 678 912-751-830", "Ph HOOK_NUMBER_01"),
        ("1300 123 456 826 305 300", "HOOK_NUMBER_01"),
        ("Client,12,345,123 456 782", "Client,HOOK_NUMBER_01"),
        ("Ref 123456782.15 on file", "Ref HOOK_TFN_01 on file"),
        ("ids 123 456 782 004 end", "ids HOOK_NUMBER_01 end"),
        ("seen 30-06-2026 12344 1 x", "seen HOOK_NUMBER_01 x"),
        ("dated 2026-06-12 000 000 041 x", "dated HOOK_NUMBER_01 x"),
        // Round 5 S1: a comma run is an amount only where a field starts, and a
        // short date, a time, a BSB and a hyphenated phone are read whole.
        ("Jane,30/06/26,123 456 782,450.00", "Jane,30/06/26,HOOK_TFN_01,450.00"),
        ("17:10,123 456 782", "17:10,HOOK_TFN_01"),
        ("FY81,123 456 782", "FY81,HOOK_TFN_01"),
        ("on 30/06/51 824 753 556", "on HOOK_NUMBER_01"),
        ("at 17:51 824 753 556", "at HOOK_NUMBER_01"),
        ("220-123 456 782 x", "HOOK_NUMBER_01 x"),
        ("0412-123-456 782", "HOOK_NUMBER_01"),
        // The TFN's last group ends a phone number and starts a BSB: both are taken in.
        ("Ph 61 123 456 782-555", "Ph HOOK_NUMBER_01"),
    ] {
        assert_eq!(mask_tool_result(input, &mut test_map()).unwrap(), tag(want), "{input}");
    }
    // A placeholder of the hook's shape already in the text is left whole.
    let own = "see HOOK_12345678_TFN_01 above";
    assert_eq!(mask_tool_result(own, &mut test_map()).unwrap(), own);
}

/// Round 3 S2: a labelled number with no check beside a placeholder masks.
#[test]
fn a_labelled_number_beside_a_placeholder_masks() {
    for (input, want) in [
        (
            "TFN: HOOK_0A0A0A0A_TFN_01 12345678",
            "TFN: HOOK_0A0A0A0A_TFN_01 HOOK_0000000A_NUMBER_01",
        ),
        (
            "TFN HOOK_0A0A0A0A_TFN_01 123456789",
            "TFN HOOK_0A0A0A0A_TFN_01 HOOK_0000000A_NUMBER_01",
        ),
        // Round 3 M1: a placeholder in the field before an identifier.
        (
            "HOOK_ABCDEF12_NUMBER_07,123 456 782 x",
            "HOOK_ABCDEF12_NUMBER_07,HOOK_0000000A_TFN_01 x",
        ),
    ] {
        assert_eq!(mask_tool_result(input, &mut test_map()).unwrap(), want, "{input}");
    }
    // A scan span crossing a placeholder keeps the digits either side of it.
    let text = "12 HOOK_0A0A0A0A_TFN_01 34";
    assert_eq!(
        outside(text, vec![(0, text.len(), "number")], &[(3, 23)]),
        [(0, 2, "number"), (24, 26, "number")]
    );
    // A part with no digit left beside the placeholder is dropped.
    let text = "ab HOOK_0A0A0A0A_TFN_01 34";
    assert_eq!(
        outside(text, vec![(0, text.len(), "number")], &[(3, 23)]),
        [(24, 26, "number")]
    );
}

/// A span in an identifier's printed form is keyed on its digits; any other on
/// its exact text, so a spelling holding a field delimiter restores as itself.
#[test]
fn a_span_with_a_delimiter_restores_its_own_spelling_only() {
    let mut map = test_map();
    let inputs = [
        "x,123,456,782,y",
        "TFN: 123456782",
        "a|123\t456\t782|b",
        "id 123 456 782",
    ];
    let masked: Vec<String> = inputs.iter().map(|i| mask_tool_result(i, &mut map).unwrap()).collect();
    assert_eq!(
        masked,
        [
            "x,HOOK_TFN_01,y",
            "TFN: HOOK_TFN_02",
            "a|HOOK_TFN_03|b",
            "id HOOK_TFN_02"
        ]
        .map(tag)
    );
    for (input, masked) in inputs.iter().zip(&masked).take(3) {
        assert_eq!(
            restore_tool_arguments(masked, &map).unwrap(),
            RestoreOutcome::Restored((*input).into())
        );
    }
}

/// `n` with a comma every 3 digits, as an amount is printed.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A row naming a client, one identifier in one of 2 spellings and one amount, in
/// either order, with one of 6 separators: the row, its amount and its identifier.
fn mixed_row(next: &mut impl FnMut(u64) -> u64) -> (String, String, &'static str) {
    let ids = [
        (T, "123 456 782"),
        (T2, "123 456 715"),
        (A, "51 824 753 556"),
        (C, "004 085 616"),
        (M, "2123 45670 1"),
    ];
    let separators = [",", "\t", " | ", "  ", " ", ";"];
    let (digits, spaced) = ids[next(5) as usize];
    let spelling = if next(2) == 0 { digits } else { spaced };
    let separator = separators[next(6) as usize];
    let amount = match next(3) {
        0 => grouped(1 + next(99_999_999)),
        1 => format!("{}.{:02}", grouped(1 + next(9_999_999)), next(100)),
        _ => format!("{}.{:02}", next(100_000), next(100)),
    };
    // A CSV writer quotes a field that holds its delimiter.
    let field = if separator == "," && amount.contains(',') {
        format!("\"{amount}\"")
    } else {
        amount.clone()
    };
    let row = if next(2) == 0 {
        format!("Client{separator}{spelling}{separator}{field}")
    } else {
        format!("Client{separator}{field}{separator}{spelling}")
    };
    (row, amount, spelling)
}

/// The byte ranges of `input` that placeholders in `masked` stand for.
fn covered(input: &str, masked: &str, map: &SessionMap) -> Vec<(usize, usize)> {
    let values = map.by_placeholder();
    let (mut ranges, mut at, mut from) = (Vec::new(), 0, 0);
    for m in HOOK_PLACEHOLDER.find_iter(masked) {
        let m = m.unwrap();
        at += m.start() - from;
        let length = values.get(m.as_str()).map_or(m.as_str().len(), |v| v.len());
        if values.contains_key(m.as_str()) {
            ranges.push((at, at + length));
        }
        at += length;
        from = m.end();
    }
    assert_eq!(at + masked.len() - from, input.len(), "{input:?} -> {masked:?}");
    ranges
}

/// Whether `range` lies wholly inside one of `ranges`.
fn inside(ranges: &[(usize, usize)], range: (usize, usize)) -> bool {
    ranges.iter().any(|&(s, e)| s <= range.0 && range.1 <= e)
}

/// Whether `range` meets none of `ranges`.
fn untouched(ranges: &[(usize, usize)], range: (usize, usize)) -> bool {
    !ranges.iter().any(|&(s, e)| s < range.1 && range.0 < e)
}

/// A seeded generator for the row tests: `next(n)` is below `n`.
fn xorshift(mut seed: u64) -> impl FnMut(u64) -> u64 {
    move |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    }
}

/// The reviewer's random rows (seed 735) and rows mixing identifiers with amounts:
/// each restores byte for byte, masks each identifier and masks an amount only whole.
#[test]
fn random_rows_restore_exactly_and_never_cut_an_amount() {
    let mut next = xorshift(735);
    for row in 0..2400 {
        let mut amounts = Vec::new();
        let mut secrets = Vec::new();
        let input = match row % 3 {
            0 => {
                amounts = vec![grouped(1000 + next(99_999_000)), grouped(1000 + next(99_999_000))];
                format!("Sales\t{}\t{}", amounts[0], amounts[1])
            }
            1 => {
                for _ in 0..3 {
                    amounts.push(format!("{}.{:02}", grouped(1 + next(999_999)), next(100)));
                }
                format!("Medicare levy  {}  {}  {}", amounts[0], amounts[1], amounts[2])
            }
            _ => {
                let (input, amount, secret) = mixed_row(&mut next);
                amounts.push(amount);
                secrets.push(secret);
                input
            }
        };
        let mut map = test_map();
        let masked = mask_tool_result(&input, &mut map).unwrap();
        assert_eq!(
            restore_tool_arguments(&masked, &map).unwrap(),
            RestoreOutcome::Restored(input.clone()),
            "{input:?} -> {masked:?}"
        );
        let ranges = covered(&input, &masked, &map);
        let range = |part: &str| {
            let start = input.find(part).unwrap();
            (start, start + part.len())
        };
        for amount in &amounts {
            let amount = range(amount);
            assert!(
                inside(&ranges, amount) || untouched(&ranges, amount),
                "{input:?} -> {masked:?}"
            );
        }
        for secret in secrets {
            assert!(inside(&ranges, range(secret)), "{input:?} -> {masked:?}");
        }
    }
}

/// One read crosses a whole result with no identifier in it, as in a large
/// export of whole numbers.
#[test]
fn the_reader_reads_a_megabyte_of_whole_numbers() {
    let csv = "123456789,".repeat(110_000);
    assert!(reader::identifiers(&csv, &[]).unwrap().is_empty());
}

#[test]
fn post_tool_refuses_a_result_over_the_size_limit() {
    let tmp = ignored_repo();
    let session = tmp.path().join("big-session.json");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let input = "x".repeat(MAX_RESULT_BYTES + 1);
    let code = run_hook_io("post-tool", &session, None, None, input.as_bytes(), &mut out, &mut err);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(String::from_utf8(err).unwrap().contains("withhold it"));
}

/// Round 5 N1: git is asked before the map's folder is made, so a refused path
/// leaves no folder behind: not ignored, inside `.git` or outside any work tree.
#[test]
fn post_tool_asks_git_before_making_the_map_folder() {
    let tmp = ignored_repo();
    let session = tmp.path().join("dir-session").join("s.json");
    assert_eq!(
        post_tool(&session, "TFN 123456782"),
        tag_in(&session, "TFN HOOK_TFN_01")
    );
    let outside = TempDir::new().unwrap();
    for (made, session) in [
        (tmp.path().join("open"), tmp.path().join("open/deep/s.txt")),
        (tmp.path().join(".git/evatt"), tmp.path().join(".git/evatt/s.json")),
        (outside.path().join("new"), outside.path().join("new/deep/s.json")),
    ] {
        let mut err = Vec::new();
        let code = run_hook_io(
            "post-tool",
            &session,
            None,
            None,
            "TFN 123456782".as_bytes(),
            &mut Vec::new(),
            &mut err,
        );
        assert_eq!(code, 1, "{}", String::from_utf8_lossy(&err));
        assert!(!made.exists(), "{}", made.display());
    }
}

/// Round 5 S2: cutting placeholders out of spans takes time linear in both, so
/// 200,000 of each take well under the bound (the old filter took seconds).
#[test]
fn cutting_placeholders_out_of_spans_is_linear() {
    let line = "TFN: 123456782 HOOK_0000000A_TFN_01\n";
    let text = line.repeat(200_000);
    let held: Vec<(usize, usize)> = (0..200_000)
        .map(|k| (k * line.len() + 15, k * line.len() + 35))
        .collect();
    let spans = (0..200_000)
        .map(|k| (k * line.len() + 5, k * line.len() + 35, "number"))
        .collect();
    let started = std::time::Instant::now();
    let kept = outside(&text, spans, &held);
    assert!(started.elapsed().as_secs_f64() < 2.0, "{:?}", started.elapsed());
    assert_eq!(kept.len(), 200_000);
    assert_eq!(&text[kept[7].0..kept[7].1], "123456782");
}

/// Round 5 S2: on the release build, time grows linearly with a result of the
/// shape the old placeholder filter took quadratic time on: 4 times the text
/// takes under 6 times as long (the filter took 10.7 times), and a result just
/// under the size limit is masked within 60 s on any machine CI runs on.
#[test]
#[cfg_attr(debug_assertions, ignore = "a release-build bound: cargo test --release")]
fn post_tool_time_grows_linearly_up_to_the_limit() {
    let tmp = ignored_repo();
    let mut next = xorshift(4);
    let mut took = Vec::new();
    for (k, size) in [MAX_RESULT_BYTES / 4, MAX_RESULT_BYTES - 64].into_iter().enumerate() {
        let mut text = String::new();
        while text.len() < size {
            let tfn = valid_identifier("tfn", &mut next);
            text.push_str(&format!("TFN: {tfn} HOOK_0000000A_TFN_{:02}\n", 1 + next(99)));
        }
        let started = std::time::Instant::now();
        post_tool(&tmp.path().join(format!("timed-{k}.json")), &text);
        took.push(started.elapsed().as_secs_f64());
        eprintln!("{} bytes in {:.2} s", text.len(), took[k]);
    }
    assert!(took[1] < 6.0 * took[0] && took[1] < 60.0, "{took:?}");
}

#[test]
fn medicare_reference_numbers_stay_beside_one_placeholder() {
    let mut map = test_map();
    let masked = mask_tool_result("2123 45670 1/1 and 2123 45670 1/2", &mut map).unwrap();
    assert_eq!(masked, tag("HOOK_MEDICARE_01/1 and HOOK_MEDICARE_01/2"));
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

/// Rows of whole-dollar amounts (1,000 to 999,999, no thousands separators) are
/// rarely touched, and never with one placeholder across columns.
#[test]
fn whole_dollar_rows_are_rarely_touched_and_never_joined() {
    let mut next = xorshift(2026);
    for width in [2, 6, 12] {
        for separator in ["\t", " ", "  ", ",", " | "] {
            let mut map = test_map();
            let mut touched = 0;
            for _ in 0..600 {
                let cells: Vec<String> = (0..width).map(|_| (1000 + next(999_000)).to_string()).collect();
                let row = format!("Sales{separator}{}", cells.join(separator));
                touched += usize::from(mask_tool_result(&row, &mut map).unwrap() != row);
            }
            eprintln!("whole-dollar rows, {width} columns, {separator:?}: {touched} of 600 touched");
            assert!(touched * 20 < 600, "{width} columns {separator:?}: {touched}");
            let delimiter = separator
                .trim()
                .chars()
                .next()
                .unwrap_or(separator.chars().next().unwrap());
            assert!(map.entries.iter().all(|e| !e.value.contains(delimiter)));
        }
    }
}

/// A valid identifier of `kind`.
fn valid_identifier(kind: &str, next: &mut impl FnMut(u64) -> u64) -> String {
    let length = match kind {
        "abn" => 11,
        "medicare" => 10,
        _ => 9,
    };
    loop {
        let mut digits: Vec<u32> = (0..length).map(|_| next(10) as u32).collect();
        if kind == "medicare" {
            digits[0] = 2 + next(5) as u32;
        }
        let weighted = |weights: &[u32]| digits.iter().zip(weights).map(|(d, w)| d * w).sum::<u32>();
        match kind {
            "acn" => digits[8] = (10 - weighted(&[8, 7, 6, 5, 4, 3, 2, 1]) % 10) % 10,
            "medicare" => digits[8] = weighted(&[1, 3, 7, 9, 1, 3, 7, 9]) % 10,
            _ => {}
        }
        let text: String = digits.iter().map(|d| char::from_digit(*d, 10).unwrap()).collect();
        if patterns::valid(kind, &text).unwrap() {
            return text;
        }
    }
}

/// Separators a tool result can join an identifier's groups with: space-like
/// characters, a tab, hyphens, and their character references and JSON escapes.
const SEPARATORS: [&str; 14] = [
    " ", "\t", "-", "\u{2013}", "\u{a0}", "\u{2007}", "\u{2009}", "\u{202f}", "\u{3000}", "&nbsp;", "&#160;", "&#xA0;",
    r"\u00a0", r"\t",
];

/// `digits` in one spelling: unbroken, a usual grouping with one separator, or
/// the kind's comma form; in ASCII, full-width or Arabic-Indic digits.
fn spelling(kind: &str, digits: &str, next: &mut impl FnMut(u64) -> u64) -> String {
    let pick = |forms: [(&str, &'static [usize]); 4]| forms.iter().find(|(k, _)| *k == kind).unwrap().1;
    let (sizes, separator) = match next(4) {
        0 => (&[digits.len()][..], ""),
        1 => (pick(reader::COMMA_FORMS), ","),
        _ => (
            pick(reader::GROUPINGS),
            SEPARATORS[next(SEPARATORS.len() as u64) as usize],
        ),
    };
    let mut parts = Vec::new();
    let mut at = 0;
    for size in sizes {
        parts.push(&digits[at..at + size]);
        at += size;
    }
    let base = [0x30, 0xFF10, 0x0660][next(3) as usize];
    let shift = |c: char| char::from_u32(base + c.to_digit(10).unwrap()).unwrap();
    let parts: Vec<String> = parts.iter().map(|part| part.chars().map(shift).collect()).collect();
    parts.join(separator)
}

/// A field that often sits beside an identifier.
fn neighbour(next: &mut impl FnMut(u64) -> u64) -> String {
    match next(10) {
        0 => format!("{:04}-{:02}-{:02}", 1960 + next(67), 1 + next(12), 1 + next(28)),
        1 => format!("{:02}/{:02}/{:04}", 1 + next(28), 1 + next(12), 1960 + next(67)),
        2 => format!("{}.{:02}", next(1_000_000), next(100)),
        3 => next(1_000_000).to_string(),
        4 => format!("{}.{:02}", grouped(1000 + next(99_999_000)), next(100)),
        5 => format!("04{:02} {:03} {:03}", next(100), next(1000), next(1000)),
        6 => format!("(0{}) {:04} {:04}", 2 + next(7), next(10_000), next(10_000)),
        7 => format!("{:03}-{:03}", next(1000), next(1000)),
        8 => format!("{:08}", next(100_000_000)),
        _ => "Jane Citizen".into(),
    }
}

/// `fields` as one row of CSV (plain or quoted), tab-separated, pipe-separated,
/// fixed-width or JSON text, with the byte range of field `id` in it.
fn row_of(fields: &[String], id: usize, format: u64) -> (String, (usize, usize)) {
    let (open, between, close) = match format {
        0 => ("", ",", ""),
        1 => ("\"", "\",\"", "\""),
        2 => ("", "\t", ""),
        3 => ("| ", " | ", " |"),
        4 => ("", "", ""),
        _ => ("{\"a\":\"", "\",\"b\":\"", "\"}"),
    };
    let mut row = open.to_owned();
    let mut range = (0, 0);
    for (k, field) in fields.iter().enumerate() {
        if k > 0 {
            row.push_str(between);
        }
        // A plain CSV writer quotes a field holding a comma.
        let quote = format == 0 && field.contains(',');
        row.push_str(if quote { "\"" } else { "" });
        if k == id {
            range = (row.len(), row.len() + field.len());
        }
        row.push_str(field);
        row.push_str(if quote { "\"" } else { "" });
        if format == 4 {
            row.push_str(&" ".repeat(2 + 30usize.saturating_sub(field.chars().count())));
        }
    }
    row.push_str(close);
    (row, range)
}

/// Generated rows: a valid identifier of each kind, in each spelling and separator,
/// in each column among dates, amounts, phone, BSB and account numbers, in each
/// format. Every identifier is masked and every row restores byte for byte.
/// `EVATT_PROPERTY_CASES` sets the count (2,000 by default); the seed is 73529.
#[test]
fn generated_rows_mask_every_identifier_and_restore_exactly() {
    let cases: u64 = std::env::var("EVATT_PROPERTY_CASES").map_or(2000, |n| n.parse().unwrap());
    let mut next = xorshift(73529);
    let kinds = ["tfn", "abn", "acn", "medicare"];
    for case in 0..cases {
        let kind = kinds[(case % 4) as usize];
        let digits = valid_identifier(kind, &mut next);
        let mut fields: Vec<String> = (0..2 + next(4)).map(|_| neighbour(&mut next)).collect();
        let id = next(fields.len() as u64 + 1) as usize;
        fields.insert(id, spelling(kind, &digits, &mut next));
        let (row, range) = row_of(&fields, id, next(6));
        let mut map = test_map();
        let masked = mask_tool_result(&row, &mut map).unwrap();
        assert_eq!(
            restore_tool_arguments(&masked, &map).unwrap(),
            RestoreOutcome::Restored(row.clone()),
            "case {case}: {row:?} -> {masked:?}"
        );
        assert!(
            inside(&covered(&row, &masked, &map), range),
            "case {case}: {row:?} -> {masked:?}"
        );
    }
    eprintln!("generated rows: {cases} cases, seed 73529");
}

/// Round 5 M1: a valid identifier in any spelling, wrapped in or prefixed with the
/// start of a tag, a character reference or a JSON escape, in any combination, is
/// masked whole and restores exactly. `EVATT_PROPERTY_CASES` sets the count.
#[test]
fn identifiers_behind_markup_references_and_escapes_are_masked() {
    let cases: u64 = std::env::var("EVATT_PROPERTY_CASES").map_or(2000, |n| n.parse().unwrap());
    let starts = [
        "<", "</", "<x", "<ref", "&", "&#", "&#x", "&t", r"\u", r"\\u", r"\", "j", " ",
    ];
    let ends = [">", ";", "@example.com>", "/notes.txt>", r"\notes.txt", "", " x"];
    let mut next = xorshift(1735);
    let kinds = ["tfn", "abn", "acn", "medicare"];
    for case in 0..cases {
        let kind = kinds[(case % 4) as usize];
        let digits = valid_identifier(kind, &mut next);
        let spelled = spelling(kind, &digits, &mut next);
        let start: String = (0..1 + next(3))
            .map(|_| starts[next(starts.len() as u64) as usize])
            .collect();
        let end: String = (0..next(3)).map(|_| ends[next(ends.len() as u64) as usize]).collect();
        let row = format!("{start}{spelled}{end}");
        let mut map = test_map();
        let masked = mask_tool_result(&row, &mut map).unwrap();
        assert_eq!(
            restore_tool_arguments(&masked, &map).unwrap(),
            RestoreOutcome::Restored(row.clone()),
            "case {case}: {row:?} -> {masked:?}"
        );
        let range = (start.len(), start.len() + spelled.len());
        assert!(
            inside(&covered(&row, &masked, &map), range),
            "case {case}: {row:?} -> {masked:?}"
        );
    }
}
