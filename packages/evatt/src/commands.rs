// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! CLI workflows in evatt/cli.py order, including leftover-file behaviour.
use crate::{
    cli::Parsed,
    disclosure,
    entities::Entity,
    files,
    patterns::{self, Result},
    pyjson::{self, Json},
    pypath,
    redact::{self, Redaction},
    verify,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Write,
    path::Path,
};

fn fail(stderr: &mut dyn Write, message: &str) -> i32 {
    let message = crate::credentials::diagnostic(message);
    let _ = writeln!(stderr, "error: {message}");
    1
}

fn collision(args: &Parsed) -> Result<Option<String>> {
    if args.command == "verify" {
        return Ok(None);
    }
    let mut protected = vec![
        (files::resolve(&args.path("--map"))?, "the entity map"),
        (files::resolve(&args.path("--in"))?, "the input"),
    ];
    let out = args.path("--out");
    let mut written = vec![("--out", out.clone())];
    if args.command == "redact" {
        written.push((
            "the manifest path --out derives",
            files::suffix(&out, ".manifest.json")?,
        ));
        written.push(("the triage path --out derives", files::suffix(&out, ".triage.md")?));
    }
    for (name, path) in written {
        let resolved = files::resolve(&path)?;
        for (candidate, description) in &protected {
            let same = pypath::same_path(&resolved, candidate)
                || resolved.exists()
                    && candidate.exists()
                    && pypath::file_id(&resolved)
                        .and_then(|a| pypath::file_id(candidate).map(|b| a == b))
                        .map_err(|e| e.to_string())?;
            if same {
                return Ok(Some(format!(
                    "{name} is {description}, {}; refusing to overwrite it",
                    crate::credentials::path_text(&files::text(&resolved))
                )));
            }
        }
        protected.push((resolved, name));
    }
    Ok(None)
}

fn halt_message(result: &Redaction) -> String {
    format!(
        "{} unclassified candidate(s); nothing was written",
        result.unknowns.len()
    )
}

fn triage(result: &Redaction) -> String {
    let mut lines = vec![
        "# Triage".into(),
        "".into(),
        format!("{}.", halt_message(result)),
        "".into(),
        "Classify every candidate, then run redact again.".into(),
        "Map a false positive as an entity; it will also be replaced and restored.".into(),
        "For a number: rewrite a TFN, ABN, ACN or Medicare number in a recognised spelling".into(),
        "so pass one replaces it one-way; map any other number as an entity.".into(),
        "".into(),
    ];
    let mut unknowns: Vec<_> = result.unknowns.iter().collect();
    unknowns.sort_by_key(|u| (u.line, &u.kind, &u.value));
    let mut quoted_line = None;
    for u in unknowns {
        let value = u
            .value
            .split(|c: char| crate::pytext::is_space(c as u32))
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(format!("- **{value}** ({}, line {})", u.kind, u.line));
        if quoted_line != Some(u.line) {
            lines.push(format!("  > {}", u.context));
            quoted_line = Some(u.line);
        }
    }
    lines.join("\n") + "\n"
}

fn halt(out: &Path, manifest: &Path, path: &Path, result: &Redaction, stdout: &mut dyn Write) -> Result<i32> {
    files::remove(out)?;
    files::remove(manifest)?;
    files::mkdir(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    files::ignored(path, "the triage file")?;
    files::write(path, &triage(result), "\n")?;
    let _ = writeln!(
        stdout,
        "halted: {}. See {}",
        halt_message(result),
        crate::credentials::path_text(&files::text(path))
    );
    Ok(2)
}

fn clean(
    out: &Path,
    manifest: &Path,
    triage: &Path,
    result: &Redaction,
    ending: &str,
    stdout: &mut dyn Write,
) -> Result<i32> {
    files::write(out, &result.text, ending)?;
    let counts = Json::Object(
        result
            .counts
            .iter()
            .map(|(k, n)| (k.as_str().into(), Json::int(*n as i64)))
            .collect(),
    );
    let document = Json::object([("schema_version", Json::int(1)), ("counts", counts)]);
    let result =
        files::write(manifest, &(pyjson::pretty_ordered(&document) + "\n"), "\n").and_then(|()| files::remove(triage));
    if let Err(error) = result {
        // The first failed cleanup stops the second, as in the Python block.
        let _ = files::remove(out).and_then(|()| files::remove(manifest));
        return Err(error);
    }
    let _ = writeln!(stdout, "wrote {}", crate::credentials::path_text(&files::text(out)));
    Ok(0)
}

fn redact_command(args: &Parsed, text: &str, entries: &[Entity], ending: &str, stdout: &mut dyn Write) -> Result<i32> {
    let out = args.path("--out");
    let manifest = files::suffix(&out, ".manifest.json")?;
    let triage = files::suffix(&out, ".triage.md")?;
    let result = redact::redact(text, entries)?;
    if !result.unknowns.is_empty() {
        halt(&out, &manifest, &triage, &result, stdout)
    } else {
        clean(&out, &manifest, &triage, &result, ending, stdout)
    }
}

fn ambiguous_locations(text: &str) -> Result<HashMap<String, VecDeque<usize>>> {
    let lines = redact::Lines::new(text);
    let mut found = HashMap::new();
    let mut seen = HashSet::new();
    for a in patterns::ambiguous(text)? {
        let (line, _) = lines.locate(a.digit_start);
        if seen.insert((line, a.value.clone())) {
            found.entry(a.value).or_insert_with(VecDeque::new).push_back(line);
        }
    }
    Ok(found)
}

fn can_match_earlier(text: &str, needle: &str, at: usize) -> bool {
    if at == 0 {
        return false;
    }
    if !needle.is_ascii() {
        return true;
    }
    let lead = needle
        .as_bytes()
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    let limit = (at + lead - 1).min(text.len());
    let Some(hay) = text.get(..limit).filter(|s| s.is_ascii()) else {
        return true;
    };
    let first = &needle.as_bytes()[..lead];
    hay.as_bytes().windows(lead).any(|w| w.eq_ignore_ascii_case(first))
}

fn literal_find(text: &str, needle: &str) -> Option<usize> {
    if needle.is_empty()
        || needle.starts_with(['*', '_'])
        || needle.ends_with(['*', '_'])
        || !needle.as_bytes()[0].is_ascii_alphanumeric()
    {
        return None;
    }
    let mut from = 0;
    while let Some(offset) = text[from..].find(needle) {
        let at = from + offset;
        let end = at + needle.len();
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(|c| crate::pytext::is_word(c as u32))
            && !after.is_some_and(|c| crate::pytext::is_word(c as u32))
        {
            return (!can_match_earlier(text, needle, at)).then_some(at);
        }
        from = at + text[at..].chars().next().unwrap().len_utf8();
    }
    None
}

fn verify_command(text: &str, entries: &[Entity], stdout: &mut dyn Write) -> Result<i32> {
    let found = verify::findings_with_lines(text, entries)?;
    if found.is_empty() {
        let _ = writeln!(stdout, "no findings");
        return Ok(0);
    }
    let mut ambiguous = ambiguous_locations(text)?;
    let mut block_lines = None;
    for (finding, hint_line) in &found {
        let locations = if finding.kind == "number" {
            ambiguous.get_mut(&finding.value)
        } else {
            None
        };
        let line = locations.and_then(|q| q.pop_front()).or(*hint_line);
        let location = if let Some(line) = line {
            format!("line {line}")
        } else {
            let start = match literal_find(text, &finding.value) {
                Some(at) => Some(at),
                None => patterns::value_pattern(&finding.value)?
                    .find(text)
                    .map_err(patterns::runtime)?
                    .map(|m| m.start()),
            };
            start.map_or_else(
                || "detected in input".into(),
                |at| {
                    let lines = block_lines.get_or_insert_with(|| verify::block_lines(text));
                    format!("line {}", verify::line_at(text, lines, at))
                },
            )
        };
        let _ = writeln!(stdout, "{}: {location}", finding.kind);
    }
    let _ = writeln!(stdout, "{} finding(s); this file is not ready to send", found.len());
    Ok(2)
}

fn normal(args: &Parsed, stdout: &mut dyn Write) -> Result<i32> {
    if let Some(message) = collision(args)? {
        return Err(message);
    }
    files::ignored(&args.path("--map"), "the entity map")?;
    let entries = files::load(&args.path("--map"))?;
    let (text, ending) = files::read(&args.path("--in"))?;
    match args.command {
        "redact" => redact_command(args, &text, &entries, ending, stdout),
        "restore" => {
            let out = args.path("--out");
            let restored = match verify::restore(&text, &entries) {
                Ok(text) => text,
                Err(error) => {
                    // Python opens/truncates the file before UTF-8 encoding fails.
                    let truncate = error.contains("lone surrogate");
                    truncate.then(|| files::write(&out, "", ending)).transpose()?;
                    return Err(error);
                }
            };
            files::write(&out, &restored, ending)?;
            let _ = writeln!(stdout, "wrote {}", crate::credentials::path_text(&files::text(&out)));
            Ok(0)
        }
        _ => verify_command(&text, &entries, stdout),
    }
}

fn record_write(path: &Path, record: &[u8]) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    crate::persist::record(file, record).map_err(|e| e.to_string())
}

fn record(args: &Parsed, entries: &[Entity], payload: &[u8], stdout: &mut dyn Write) -> Result<()> {
    let content = disclosure::create(
        payload,
        entries,
        &args.values["--destination"],
        &args.values["--decision-ref"],
    )
    .map_err(|e| format!("disclosure:{e:?}"))?;
    let out = args.path("--out");
    let source = args.path("--in");
    let protected = [
        source.clone(),
        args.path("--map"),
        files::suffix(&source, ".manifest.json")?,
        files::suffix(&source, ".triage.md")?,
    ];
    let resolved = files::resolve(&out)?;
    for path in protected {
        if pypath::same_path(&resolved, &files::resolve(&path)?) {
            return Err("invalid:path".into());
        }
    }
    files::record_path(&out).map_err(|error| {
        if error.starts_with("disclosure record") {
            "invalid:path".to_string()
        } else {
            error
        }
    })?;
    files::mkdir(
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    files::ignored(&out, "the disclosure record").map_err(|_| "invalid:path".to_string())?;
    record_write(&out, &content)?;
    let _ = writeln!(
        stdout,
        "Local disclosure evidence recorded. External authorisation has not been checked."
    );
    Ok(())
}

fn disclosure_result(error: &str, stderr: &mut dyn Write) -> i32 {
    if error.contains("Refused(\"the disclosure payload has verifier findings\")") {
        let _ = writeln!(stderr, "refused: the disclosure payload has verifier findings");
        return 2;
    }
    if error.contains("Refused(\"disclosure evidence does not match the supplied context\")") {
        let _ = writeln!(
            stderr,
            "refused: disclosure evidence does not match the supplied context"
        );
        return 2;
    }
    if error.starts_with("invalid:") || error.starts_with("disclosure:") {
        fail(
            stderr,
            "invalid disclosure input or record path; use local ignored, untracked records",
        )
    } else {
        fail(
            stderr,
            "cannot read or create disclosure files; existing files are never overwritten",
        )
    }
}

fn disclosure_command(args: &Parsed, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let entries = files::ignored(&args.path("--map"), "the entity map").and_then(|()| files::load(&args.path("--map")));
    let Ok(entries) = entries else {
        return fail(stderr, "cannot use entity map; it must be valid, ignored and untracked");
    };
    let result = (|| -> Result<()> {
        let payload = files::bytes(&args.path("--in"))?;
        if args.command == "disclosure-record" {
            return record(args, &entries, &payload, stdout);
        }
        let path = args.path("--record");
        files::ignored(&path, "the disclosure record").map_err(|_| "invalid:path".to_string())?;
        let record = files::record_read(&path).map_err(|error| {
            if error.starts_with("disclosure record") {
                "invalid:path".to_string()
            } else {
                error
            }
        })?;
        disclosure::check(
            &payload,
            &entries,
            &record,
            &args.values["--destination"],
            &args.values["--decision-ref"],
        )
        .map_err(|e| format!("disclosure:{e:?}"))?;
        let _ = writeln!(
            stdout,
            "Local disclosure evidence matches. External authorisation has not been checked."
        );
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => disclosure_result(&error, stderr),
    }
}

pub fn run(args: &Parsed, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if args.command == "hook" {
        return crate::hook::run_hook_io(
            args.action.as_deref().unwrap_or(""),
            &args.path("--session"),
            args.optional_path("--in").as_deref(),
            args.optional_path("--out").as_deref(),
            std::io::stdin(),
            stdout,
            stderr,
        );
    }
    if args.command.starts_with("disclosure-") {
        return disclosure_command(args, stdout, stderr);
    }
    match normal(args, stdout) {
        Ok(code) => code,
        Err(error) => fail(stderr, &error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_identity_that_cannot_be_read_refuses_the_run() {
        let directory = tempfile::tempdir().unwrap();
        let path = |name: &str| directory.path().join(name).to_str().unwrap().to_owned();
        for name in ["in.md", "entities.json", "out.md"] {
            std::fs::write(path(name), b"x").unwrap();
        }
        let args = Parsed {
            command: "redact",
            action: None,
            values: std::collections::BTreeMap::from([
                ("--in", path("in.md")),
                ("--map", path("entities.json")),
                ("--out", path("out.md")),
            ]),
        };
        let _hook = crate::faults::install(crate::faults::failing("file_id"));
        assert_eq!(collision(&args).unwrap_err(), "injected");
    }

    #[test]
    fn a_wrapped_value_two_probes_read_at_one_place_is_located_once() {
        // Both Medicare probes read this number from the same digit.
        let found = ambiguous_locations("Medicare: 212345670\n1. Next item").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found["212345670\n1"], [1]);
    }
}

#[cfg(test)]
mod verify_tests {
    use super::*;

    #[test]
    fn verify_reports_original_lines_across_blocks_and_unmatched_normalised_values() {
        let entries = ["Harbour Workshop", "River Studio", "Café Office"]
            .into_iter()
            .enumerate()
            .map(|(i, value)| Entity {
                value: value.into(),
                placeholder: format!("CLIENT_{:02}", i + 1),
                kind: "client".into(),
                added: "2026-09-09".into(),
            })
            .collect::<Vec<_>>();
        let first_line = "Fabricated notice\r\n";
        let boundary_line = "Harbour Workshop\r\n";
        let text = format!(
            "{first_line}{} \u{2028}{boundary_line}{} \u{2028}River Studio\nCafe\u{301} Office",
            "x".repeat(4096 - first_line.len() - 4),
            "x".repeat(4096 - boundary_line.len() - 3)
        );
        let mut stdout = Vec::new();

        assert_eq!(verify_command(&text, &entries, &mut stdout).unwrap(), 2);
        assert_eq!(
            String::from_utf8(stdout).unwrap(),
            "client: line 2\nclient: line 3\nclient: detected in input\n3 finding(s); this file is not ready to send\n"
        );
    }

    #[test]
    fn literal_find_respects_boundaries_and_verify_reports_residual_and_case_fallback() {
        assert_eq!(literal_find("abc", ""), None);
        assert_eq!(literal_find("*abc*", "*abc*"), None);
        assert_eq!(literal_find(" \t", " \t"), None);
        assert_eq!(literal_find("Intro then Jane Roe.", "Jane Roe"), Some(11));
        assert_eq!(literal_find("XJane Roe then Jane Roe.", "Jane Roe"), None);
        assert_eq!(literal_find("caf\u{00e9} Jane Roe", "Jane Roe"), None);
        assert_eq!(literal_find("x Caf\u{00e9}", "Caf\u{00e9}"), None);
        assert_eq!(literal_find("jane roe", "Jane Roe"), None);
        assert_eq!(literal_find("Jane Roe", "Jane Roe"), Some(0));
        assert_eq!(
            literal_find("harbour workshop\nHarbour Workshop\n", "Harbour Workshop"),
            None
        );

        let entry = Entity {
            value: "Harbour Workshop".into(),
            placeholder: "CLIENT_01".into(),
            kind: "client".into(),
            added: "2026-09-09".into(),
        };
        let mut stdout = Vec::new();
        let text = "Intro line\nharbour workshop\nJane Roe\n";
        assert_eq!(
            verify_command(text, std::slice::from_ref(&entry), &mut stdout).unwrap(),
            2
        );
        assert_eq!(
            String::from_utf8(stdout).unwrap(),
            "client: line 2\nname: line 3\n2 finding(s); this file is not ready to send\n"
        );

        let mut stdout = Vec::new();
        let earlier = "harbour workshop\nHarbour Workshop\n";
        assert_eq!(verify_command(earlier, &[entry], &mut stdout).unwrap(), 2);
        assert_eq!(
            String::from_utf8(stdout).unwrap(),
            "client: line 1\n1 finding(s); this file is not ready to send\n"
        );
    }
}
