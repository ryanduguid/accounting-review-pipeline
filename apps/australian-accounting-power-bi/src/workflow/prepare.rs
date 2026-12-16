// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::{Result, files};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const PBIP: &str = "australian-accounting-power-bi.pbip";

fn selected(name: &str) -> bool {
    if name.contains(['\\', ':', '\0'])
        || name.split('/').any(|s| {
            matches!(s, "" | "." | "..") || s.eq_ignore_ascii_case(".pbi") || cfg!(windows) && s.ends_with([' ', '.'])
        })
    {
        return false;
    }
    let Some((root, tail)) = name.split_once('/') else {
        return name.eq_ignore_ascii_case(PBIP);
    };
    if root.eq_ignore_ascii_case("samples") {
        let file = tail.to_ascii_lowercase();
        return !file.contains('/') && file.starts_with("sample-") && file.ends_with(".csv");
    }
    let file = tail.rsplit('/').next().unwrap_or(tail);
    (root.eq_ignore_ascii_case("australian-accounting-power-bi.Report")
        || root.eq_ignore_ascii_case("australian-accounting-power-bi.SemanticModel"))
        && (file.eq_ignore_ascii_case(".platform")
            || file.rsplit_once('.').is_some_and(|(_, ext)| {
                ["json", "pbir", "pbism", "tmdl"]
                    .iter()
                    .any(|item| ext.eq_ignore_ascii_case(item))
            }))
}

fn fingerprint(path: &Path, buffer: &mut [u8]) -> Result<sha2::digest::Output<Sha256>> {
    let mut input = files::open_regular(path)?;
    let mut hash = Sha256::new();
    loop {
        let n = input.read(buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(hash.finalize());
        }
        hash.update(&buffer[..n]);
    }
}

// CopyFile retains Windows file attributes, timestamps and additional data streams.
// Its final argument makes a collision fail inside the operating-system copy.
#[cfg(windows)]
fn copy_new(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::CopyFileW;
    // ordinary() supplies normalised, local absolute paths. The verbatim prefix also
    // supports deep Report and SemanticModel trees without following the names again.
    let wide = |p: &Path| {
        [92, 92, 63, 92]
            .into_iter()
            .chain(p.as_os_str().encode_wide())
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = wide(source);
    let to = wide(target);
    // SAFETY: the vectors are live, nul-terminated UTF-16 paths for the duration of the call.
    if unsafe { CopyFileW(from.as_ptr(), to.as_ptr(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn create_private(target: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)
}

#[cfg(unix)]
fn copy_new(source: &Path, target: &Path) -> io::Result<()> {
    let mut input = files::open_regular(source).map_err(io::Error::other)?;
    let metadata = input.metadata()?;
    let mut output = create_private(target)?;
    io::copy(&mut input, &mut output)?;
    output.set_modified(metadata.modified()?)?;
    output.set_permissions(metadata.permissions())
}

fn verified_copy(
    from: &Path,
    to: &Path,
    buffer: &mut [u8],
    copy: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<sha2::digest::Output<Sha256>> {
    let hash = fingerprint(from, buffer)?;
    copy(from, to).map_err(|e| e.to_string())?;
    if fingerprint(to, buffer)? != hash || fingerprint(from, buffer)? != hash {
        return Err("Source changed during preparation.".into());
    }
    Ok(hash)
}

fn disposable_project(source: &Path, project: &Path) -> Result<PathBuf> {
    let project = files::ordinary(project)?;
    if project.file_name().is_none_or(|name| name != "project") || project.starts_with(source) {
        return Err("Destination must be a disposable project outside the source.".into());
    }
    for directory in project.ancestors() {
        if directory.join(".git").try_exists().map_err(|e| e.to_string())? {
            return Err("Destination must be outside version control.".into());
        }
    }
    if fs::read_dir(&project).map_err(|e| e.to_string())?.next().is_some() {
        return Err("Destination must be new.".into());
    }
    Ok(project)
}

fn supported_selection(source: &Path, names: &[String]) -> bool {
    let mut unique = HashSet::with_capacity(names.len());
    source.is_dir()
        && names.iter().any(|s| s.eq_ignore_ascii_case(PBIP))
        && names.iter().all(|s| {
            selected(s)
                && files::ordinary(&source.join(s))
                    .is_ok_and(|p| p.starts_with(source) && files::open_regular(&p).is_ok() && unique.insert(p))
        })
}

/// Copy PowerShell's ordered selection and return one lowercase SHA-256 for each file.
/// A false result permits fallback and guarantees that this invocation wrote nothing.
pub fn prepare_files(source: &Path, project: &Path, input: impl Read, mut output: impl Write) -> Result<bool> {
    let Ok(names) = serde_json::from_reader::<_, Vec<String>>(input) else {
        return Ok(false);
    };
    let Ok(source) = files::ordinary(source) else {
        return Ok(false);
    };
    let project = disposable_project(&source, project)?;
    if !supported_selection(&source, &names) {
        return Ok(false);
    }
    let mut buffer = vec![0; 64 * 1024];
    for name in names {
        let from = files::ordinary(&source.join(&name))?;
        let to = files::ordinary(&project.join(&name))?;
        fs::create_dir_all(to.parent().expect("a selected file has a parent")).map_err(|e| e.to_string())?;
        let hash = verified_copy(&from, &to, &mut buffer, copy_new)?;
        writeln!(output, "{}", super::hex_digest(&hash)).map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn directories() -> (files::Temporary, std::path::PathBuf, std::path::PathBuf) {
        let temp = files::Temporary::new("pbi-prepare").unwrap();
        let source = temp.0.join("source");
        let project = temp.0.join("destination").join("project");
        fs::create_dir_all(source.join("samples")).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(source.join(PBIP), b"{}").unwrap();
        (temp, source, project)
    }

    #[test]
    fn preparation_keeps_order_and_hashes_the_original_bytes() {
        let (_temp, source, project) = directories();
        let relative = "samples/sample-révision.csv";
        let bytes = vec![0x93; 65_537];
        fs::write(source.join(relative), &bytes).unwrap();
        let payload = json!([relative, PBIP]).to_string();
        let mut stdout = Vec::new();
        assert!(prepare_files(&source, &project, payload.as_bytes(), &mut stdout).unwrap());
        assert_eq!(
            stdout,
            format!("{}\n{}\n", super::super::digest(&bytes), super::super::digest(b"{}")).as_bytes()
        );
        assert_eq!(fs::read(project.join(relative)).unwrap(), bytes);
        assert_eq!(fs::read(project.join(PBIP)).unwrap(), b"{}");
        assert_eq!(
            prepare_files(&source, &project, payload.as_bytes(), Vec::new()).unwrap_err(),
            "Destination must be new."
        );
    }

    #[test]
    fn incomplete_or_ambiguous_selections_leave_the_disposable_tree_empty() {
        let (_temp, source, project) = directories();
        let mut stdout = Vec::new();
        for bad in [
            "{".into(),
            json!([]).to_string(),
            json!([PBIP, PBIP]).to_string(),
            json!([PBIP, "samples/sample-missing.csv"]).to_string(),
            json!([PBIP, "samples/../other.json"]).to_string(),
        ] {
            assert!(
                !prepare_files(&source, &project, bad.as_bytes(), &mut stdout).unwrap(),
                "{bad}"
            );
        }
        assert!(stdout.is_empty() && fs::read_dir(&project).unwrap().next().is_none());
        let inside = source.join("project");
        fs::create_dir(&inside).unwrap();
        let input = json!([PBIP]).to_string();
        assert!(!prepare_files(Path::new("Z:/source"), &project, input.as_bytes(), Vec::new()).unwrap());
        assert!(prepare_files(&source, &inside, input.as_bytes(), Vec::new()).is_err());
        fs::write(project.parent().unwrap().join(".git"), "fabricated").unwrap();
        assert_eq!(
            prepare_files(&source, &project, input.as_bytes(), Vec::new()).unwrap_err(),
            "Destination must be outside version control."
        );
    }

    #[test]
    fn selection_matches_the_source_file_types_and_excludes_cache_and_traversal() {
        for name in [
            PBIP,
            "SAMPLES/SAMPLE-a.CsV",
            "australian-accounting-power-bi.Report/sections/a.PBIR",
            "australian-accounting-power-bi.SemanticModel/definition/a.TMDL",
            "australian-accounting-power-bi.Report/.platform",
            "australian-accounting-power-bi.SemanticModel/file.pbism",
            "australian-accounting-power-bi.Report/x.json",
        ] {
            assert!(selected(name), "{name}");
        }
        for name in [
            "x.pbip",
            "/samples/sample-a.csv",
            "samples/./sample-a.csv",
            "samples/a/sample-b.csv",
            "samples/other.csv",
            "samples/sample-a.csv:other",
            "samples\\sample-a.csv",
            "samples/sample-\0.csv",
            "australian-accounting-power-bi.Report/.PBI/a.json",
            "australian-accounting-power-bi.Report/hidden.txt",
            "australian-accounting-power-bi.SemanticModel/../x.json",
            "australian-accounting-power-bi.Report//a.json",
        ] {
            assert!(!selected(name), "{name}");
        }
    }

    #[test]
    fn an_existing_copy_is_never_overwritten() {
        let (_temp, source, project) = directories();
        fs::write(project.join(PBIP), b"owner").unwrap();
        let error = copy_new(&source.join(PBIP), &project.join(PBIP)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(project.join(PBIP)).unwrap(), b"owner");
        assert!(fingerprint(&source.join("missing"), &mut [0; 64]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn unix_copies_start_private_and_finish_with_the_source_mode() {
        use std::os::unix::fs::PermissionsExt;
        let (_temp, source, project) = directories();
        let pending = create_private(&project.join("pending")).unwrap();
        assert_eq!(pending.metadata().unwrap().permissions().mode() & 0o077, 0);
        let from = source.join(PBIP);
        fs::set_permissions(&from, fs::Permissions::from_mode(0o640)).unwrap();
        let to = project.join(PBIP);
        copy_new(&from, &to).unwrap();
        assert_eq!(fs::metadata(to).unwrap().permissions().mode() & 0o777, 0o640);
    }

    #[test]
    fn either_file_changing_prevents_a_verified_digest() {
        for change_source in [true, false] {
            let (_temp, source, project) = directories();
            let result = verified_copy(&source.join(PBIP), &project.join(PBIP), &mut [0; 64], |from, to| {
                copy_new(from, to)?;
                fs::write(if change_source { from } else { to }, b"changed")
            });
            assert_eq!(result.unwrap_err(), "Source changed during preparation.");
        }
        let (_temp, source, project) = directories();
        let no_space: &mut [u8] = &mut [];
        assert!(prepare_files(&source, &project, json!([PBIP]).to_string().as_bytes(), no_space).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_literal_backslash_cannot_select_a_different_source() {
        let (_temp, source, project) = directories();
        let report = source.join("australian-accounting-power-bi.Report");
        fs::create_dir_all(report.join("nested")).unwrap();
        fs::write(report.join(r"nested\.hidden.json"), b"selected file").unwrap();
        fs::write(report.join("nested/.hidden.json"), b"different file").unwrap();
        let paths = json!([PBIP, r"australian-accounting-power-bi.Report/nested\.hidden.json"]).to_string();
        assert!(!prepare_files(&source, &project, paths.as_bytes(), Vec::new()).unwrap());
        assert!(fs::read_dir(project).unwrap().next().is_none());
    }
}
