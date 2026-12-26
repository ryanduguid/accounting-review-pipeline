// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Local filesystem and git guard, preserving checks and their order.
use crate::{entities, oserror, patterns::Result, pyjson, pypath};
use std::{
    borrow::Cow,
    ffi::OsString,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

pub use crate::pypath::text;

pub fn resolve(path: &Path) -> Result<PathBuf> {
    pypath::resolve(path, false).map_err(|_| "cannot resolve path".into())
}

pub fn suffix(path: &Path, suffix: &str) -> Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has an empty name", text(path)))?;
    let mut name = name.to_os_string();
    name.push(suffix);
    Ok(path.with_file_name(name))
}

pub fn mkdir(path: &Path) -> Result<()> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty() && *p != path) {
                mkdir(parent)?;
            }
            match std::fs::create_dir(path) {
                Ok(()) => Ok(()),
                Err(_) if path.is_dir() => Ok(()),
                Err(e) => Err(oserror::os_error(&e, &text(path), None)),
            }
        }
        Err(_) if path.is_dir() => Ok(()),
        Err(e) => Err(oserror::os_error(&e, &text(path), None)),
    }
}

pub fn write(path: &Path, content: &str, ending: &str) -> Result<()> {
    mkdir(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let content = if ending == "\n" {
        Cow::Borrowed(content)
    } else {
        Cow::Owned(content.replace('\n', ending))
    };
    let file = std::fs::File::create(path).map_err(|e| oserror::file_error(&e, &text(path)))?;
    crate::persist::text(file, content.as_bytes()).map_err(|e| oserror::file_error(&e, &text(path)))
}

pub fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(oserror::os_error(&e, &text(path), None)),
    }
}

pub fn bytes(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| oserror::file_error(&e, &text(path)))
}

pub fn read(path: &Path) -> Result<(String, &'static str)> {
    let raw = String::from_utf8(bytes(path)?).map_err(|e| utf8_error(e.as_bytes(), e.utf8_error()))?;
    // LF input already has the internal line endings.
    let crlf = raw.matches("\r\n").count();
    if crlf == 0 {
        return Ok((raw, "\n"));
    }
    let ending = if crlf > raw.matches('\n').count() - crlf {
        "\r\n"
    } else {
        "\n"
    };
    Ok((raw.replace("\r\n", "\n"), ending))
}

pub fn utf8_error(bytes: &[u8], error: std::str::Utf8Error) -> String {
    let pos = error.valid_up_to();
    let size = error.error_len().unwrap_or(bytes.len() - pos);
    let reason = if error.error_len().is_none() {
        "unexpected end of data"
    } else if size == 1 && (bytes[pos] < 0xC2 || bytes[pos] > 0xF4) {
        "invalid start byte"
    } else {
        "invalid continuation byte"
    };
    if size == 1 {
        format!(
            "'utf-8' codec can't decode byte 0x{:02x} in position {pos}: {reason}",
            bytes[pos]
        )
    } else {
        format!(
            "'utf-8' codec can't decode bytes in position {pos}-{}: {reason}",
            pos + size - 1
        )
    }
}

pub fn load(path: &Path) -> Result<Vec<entities::Entity>> {
    let raw = bytes(path).map_err(|error| format!("cannot read entity map {}: {error}", self::text(path)))?;
    let text = String::from_utf8(raw).map_err(|e| utf8_error(e.as_bytes(), e.utf8_error()))?;
    let text = if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    };
    let document = pyjson::loads_plain(&text).map_err(|e| entity_map_error(e, path))?;
    entities::load(&document)
}

/// How the script reported an entity map that `json.loads` refused.
fn entity_map_error(error: pyjson::LoadError, path: &Path) -> String {
    match error {
        pyjson::LoadError::Crash(message) => message,
        pyjson::LoadError::Decode(message) => format!("cannot read entity map {}: {message}", self::text(path)),
        _ => format!("cannot read entity map {}: invalid JSON", self::text(path)),
    }
}

/// os.path.abspath: lexical normalisation, without following links.
pub fn absolute(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path).map_err(|e| oserror::os_error(&e, &text(path), None))?;
    let mut out = PathBuf::new();
    for part in path.components().filter(|part| *part != std::path::Component::CurDir) {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => out.push(part.as_os_str()),
        }
    }
    #[cfg(unix)]
    if path.as_os_str().as_encoded_bytes().starts_with(b"//") {
        // Components collapses a double root, which POSIX abspath preserves.
        let mut double_root = OsString::from("/");
        double_root.push(out);
        return Ok(PathBuf::from(double_root));
    }
    Ok(out)
}

/// shutil's `_access_check`: the path exists, is not a directory and, on POSIX, passes X_OK.
fn executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if metadata.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        {
            use std::os::unix::ffi::OsStrExt;
            // A path holding NUL cannot name a file.
            std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
                // SAFETY: path is a valid NUL-terminated pathname; access only checks it.
                unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
            })
        }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The directories CPython 3.14's `shutil.which("git")` searches, in order.
///
/// An unset PATH falls back to `os.confstr("CS_PATH")` on POSIX and `os.defpath`
/// on Windows; an empty PATH searches nothing. The list is split on the bare
/// separator, as `str.split(os.pathsep)` does. Unlike CPython on Windows, the
/// current directory is never added.
fn which_dirs(path: Option<OsString>) -> Vec<PathBuf> {
    let path = path.unwrap_or_else(default_search_path);
    if path.is_empty() {
        return Vec::new();
    }
    // Split the OS string itself: a lossy decode could turn an undecodable
    // directory name into a different, existing one.
    split_search_path(&path)
}

/// `os.confstr("CS_PATH")` on POSIX, or `os.defpath` on Windows. Empty when
/// confstr has no value, which CPython treats as an empty search path.
fn default_search_path() -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        // SAFETY: a null buffer with length 0 asks only for the required size.
        let size = unsafe { libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0) };
        let mut buffer = vec![0u8; size];
        // SAFETY: buffer has exactly the size confstr reported, including its NUL;
        // a size of 0 (no value) lets confstr write nothing.
        unsafe { libc::confstr(libc::_CS_PATH, buffer.as_mut_ptr().cast(), size) };
        buffer.truncate(size.saturating_sub(1));
        OsString::from_vec(buffer)
    }
    #[cfg(not(unix))]
    {
        OsString::from(".;C:\\bin")
    }
}

/// `str.split(os.pathsep)` on the undecoded value: raw bytes on POSIX, UTF-16 on Windows.
fn split_search_path(path: &std::ffi::OsStr) -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        path.as_bytes()
            .split(|&byte| byte == b':')
            .map(|part| PathBuf::from(OsString::from_vec(part.to_vec())))
            .collect()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let wide: Vec<u16> = path.encode_wide().collect();
        wide.split(|&unit| unit == u16::from(b';'))
            .map(|part| PathBuf::from(OsString::from_wide(part)))
            .collect()
    }
}

/// The file names `shutil.which("git")` tries in each directory.
fn which_names(pathext: Option<String>) -> Vec<String> {
    if !cfg!(windows) {
        return vec!["git".into()];
    }
    let source = pathext
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WS;.MSC".into());
    let extensions: Vec<&str> = source
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| ext.trim_end_matches('.'))
        .collect();
    let mut names: Vec<String> = extensions.iter().map(|ext| format!("git{ext}")).collect();
    if extensions.iter().any(|ext| "GIT".ends_with(&ext.to_uppercase())) {
        names.insert(0, "git".into());
    }
    names
}

fn find_git_executable() -> Option<PathBuf> {
    let dirs = which_dirs(std::env::var_os("PATH")).into_iter();
    // An empty or relative entry resolves against the current directory, which may
    // hold someone else's files.
    #[cfg(windows)]
    let dirs = dirs.filter(|dir| dir.is_absolute());
    // shutil.which reads PATHEXT on Windows only.
    #[cfg(windows)]
    let names = match std::env::var("PATHEXT") {
        Ok(value) => which_names(Some(value)),
        Err(std::env::VarError::NotPresent) => which_names(None),
        // CPython would try extensions holding lone surrogates; refuse instead of guessing.
        Err(std::env::VarError::NotUnicode(_)) => return None,
    };
    #[cfg(not(windows))]
    let names = which_names(None);
    for dir in dirs {
        for name in &names {
            let candidate = dir.join(name);
            if executable(&candidate) {
                return absolute(&candidate).ok();
            }
        }
    }
    None
}

fn git_executable() -> Option<PathBuf> {
    static CACHED: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHED.get_or_init(find_git_executable).clone()
}

fn git_argv(executable: &Path, subcommand: &[&str], name: &std::ffi::OsStr) -> String {
    let mut argv = vec![crate::pytext::repr_os(&text(executable))];
    argv.extend(subcommand.iter().map(|s| crate::pytext::repr(s)));
    argv.push("'--'".into());
    argv.push(crate::pytext::repr_os(&text(Path::new(name))));
    format!("[{}]", argv.join(", "))
}

fn exit_code(status: std::process::ExitStatus) -> i64 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        i64::from(status.code().unwrap_or_else(|| -status.signal().unwrap_or(1)))
    }
    #[cfg(not(unix))]
    {
        // CPython exposes Windows' unsigned DWORD exit code.
        i64::from(status.code().unwrap_or(1) as u32)
    }
}

fn git(subcommand: &[&str], target: &Path) -> Result<i64> {
    // Asked from the nearest folder that exists, so a path is checked before any
    // folder on it is made.
    let parent = target.ancestors().skip(1).find(|p| p.is_dir()).unwrap_or(target);
    let name = target.strip_prefix(parent).unwrap_or(Path::new("")).as_os_str();
    let preface = || format!("cannot ask git about {} in {}: ", text(Path::new(name)), text(parent));
    let ending = "; put git on PATH and re-run once the repository is idle";
    let executable = git_executable().ok_or_else(|| format!("{}git is not on PATH{ending}", preface()))?;
    let mut command = Command::new(&executable);
    command
        .args(subcommand)
        .arg("--")
        .arg(name)
        .current_dir(parent)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(var);
    }
    #[cfg(test)]
    let spawned = crate::faults::check("spawn_git", &executable).and_then(|()| command.spawn());
    #[cfg(not(test))]
    let spawned = command.spawn();
    let mut child =
        spawned.map_err(|e| format!("{}{}{ending}", preface(), oserror::file_error(&e, &text(&executable))))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("{}{e}{ending}", preface()))? {
            return Ok(exit_code(status));
        }
        if started.elapsed() >= Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{}Command '{}' timed out after 30 seconds{ending}",
                preface(),
                git_argv(&executable, subcommand, name)
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn ignored(path: &Path, description: &str) -> Result<()> {
    let target = resolve(path)?;
    let tracked = git(&["ls-files", "--error-unmatch"], &target)?;
    let ignored = git(&["check-ignore", "--quiet"], &target)?;
    let Some(problem) = git_problem(tracked, ignored) else {
        return Ok(());
    };
    Err(format!(
        "{description} must never be committed. {}: {problem}",
        text(&target)
    ))
}

fn git_problem(tracked: i64, ignored: i64) -> Option<String> {
    Some(if tracked == 0 {
        "git already tracks it; run git rm --cached, then purge it from history".into()
    } else if tracked == 128 {
        "it is not inside a git work tree; move it into the repository that ignores it".into()
    } else if tracked != 1 || ![0, 1].contains(&ignored) {
        format!("git answered unexpectedly: ls-files {tracked}, check-ignore {ignored}")
    } else if ignored == 1 {
        "git does not ignore it; add a covering rule to .gitignore".into()
    } else {
        return None;
    })
}

#[cfg(any(windows, test))]
fn attribute_requires_lstat(attributes: u32, last_error: Option<i32>) -> std::result::Result<bool, io::Error> {
    if attributes == u32::MAX {
        if [Some(2), Some(3)].contains(&last_error) {
            return Ok(false);
        }
        return Err(io::Error::from_raw_os_error(last_error.unwrap_or(0)));
    }
    if attributes & 0x400 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "disclosure record paths must not use links",
        ));
    }
    Ok(true)
}

fn inspect(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: path is NUL terminated and the API only reads its attributes.
        let attr = unsafe { GetFileAttributesW(wide.as_ptr()) };
        let last = if attr == INVALID_FILE_ATTRIBUTES {
            io::Error::last_os_error().raw_os_error()
        } else {
            None
        };
        if !attribute_requires_lstat(attr, last).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidInput && e.raw_os_error().is_none() {
                e.to_string()
            } else {
                oserror::os_error(&e, &text(path), None)
            }
        })? {
            return Ok(());
        }
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err("disclosure record paths must not use links".into()),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(oserror::os_error(&e, &text(path), None)),
    }
}

pub fn record_path(path: &Path) -> Result<()> {
    let lexical: Vec<_> = path
        .ancestors()
        .map(|p| {
            if p.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                p.to_path_buf()
            }
        })
        .collect();
    for candidate in &lexical {
        inspect(candidate)?;
    }
    let normalised = lexical.iter().map(|p| absolute(p)).collect::<Result<Vec<_>>>()?;
    for candidate in &normalised {
        inspect(candidate)?;
    }
    for parent in normalised.last().unwrap().ancestors().skip(1) {
        inspect(parent)?;
    }
    Ok(())
}

fn one_link_before(path: &Path, metadata: &std::fs::Metadata) -> Result<bool> {
    if !metadata.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok(metadata.nlink() == 1)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
        let opened = std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path);
        #[cfg(test)]
        let opened = crate::faults::check("one_link_before", path).and(opened);
        let file = opened.map_err(|e| oserror::os_error(&e, &text(path), None))?;
        one_link_open(&file)
    }
}

pub(crate) fn one_link_open(file: &std::fs::File) -> Result<bool> {
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(metadata.nlink() == 1)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the file owns this handle and info is writable, correctly sized storage.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } != 0;
        ok.then_some(()).ok_or_else(|| io::Error::last_os_error().to_string())?;
        Ok(info.nNumberOfLinks == 1 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
}

fn open_record(path: &Path) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    // Validate the same handle that will supply the record data.
    let file = options.open(path).map_err(|e| oserror::file_error(&e, &text(path)))?;
    if !one_link_open(&file)? {
        return Err("disclosure record must be a regular file with one link".into());
    }
    Ok(file)
}

pub fn record_read(path: &Path) -> Result<Vec<u8>> {
    record_path(path)?;
    let before = std::fs::symlink_metadata(path).map_err(|e| oserror::os_error(&e, &text(path), None))?;
    if !one_link_before(path, &before)? {
        return Err("disclosure record must be a regular file with one link".into());
    }
    let file = open_record(path)?;
    let mut bytes = Vec::new();
    let read = file
        .take((crate::disclosure::MAX_RECORD_BYTES + 1) as u64)
        .read_to_end(&mut bytes);
    #[cfg(test)]
    let read = crate::faults::check("record_read", path).and(read);
    read.map_err(|e| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_map_errors_name_the_map_unless_the_decoder_crashed() {
        let path = Path::new("map.json");
        let shown = text(path);
        let cases = [
            (pyjson::LoadError::Crash("boom".into()), "boom".to_string()),
            (
                pyjson::LoadError::Decode("Expecting value".into()),
                format!("cannot read entity map {shown}: Expecting value"),
            ),
            // loads_plain reports neither, but a strict decoder would.
            (
                pyjson::LoadError::Invalid,
                format!("cannot read entity map {shown}: invalid JSON"),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(entity_map_error(error, path), expected);
        }
    }

    #[cfg(unix)]
    #[test]
    fn absolute_preserves_a_posix_double_root_after_normalisation() {
        use std::os::unix::ffi::OsStrExt;

        for (raw, expected) in [
            (b"//".as_slice(), b"//".as_slice()),
            (b"//a/..", b"//"),
            (b"//a/../b/./fixture-\xff", b"//b/fixture-\xff"),
            (b"///a/../b", b"/b"),
        ] {
            let path = Path::new(std::ffi::OsStr::from_bytes(raw));
            assert_eq!(absolute(path).unwrap().as_os_str().as_bytes(), expected);
        }
    }

    #[test]
    fn read_preserves_the_dominant_line_ending_and_normalises_crlf() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fabricated.md");
        for (input, normalised, ending) in [
            ("", "", "\n"),
            ("first\nsecond\n", "first\nsecond\n", "\n"),
            ("first\rsecond", "first\rsecond", "\n"),
            ("first\r\nsecond\n", "first\nsecond\n", "\n"),
            ("first\r\nsecond\r\nthird\n", "first\nsecond\nthird\n", "\r\n"),
        ] {
            std::fs::write(&path, input).unwrap();
            assert_eq!(read(&path).unwrap(), (normalised.to_string(), ending));
        }
    }

    #[test]
    fn an_open_directory_is_not_a_regular_disclosure_record() {
        let owned = tempfile::tempdir().unwrap();
        let sentinel = owned.path().join("sentinel.txt");
        std::fs::write(&sentinel, b"fabricated directory contents\n").unwrap();
        #[cfg(unix)]
        let file = std::fs::File::open(owned.path()).unwrap();
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .access_mode(0)
                .custom_flags(0x0200_0000)
                .open(owned.path())
                .unwrap()
        };
        assert!(file.metadata().unwrap().is_dir());
        assert!(!one_link_open(&file).unwrap());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"fabricated directory contents\n");
        drop(file);
    }

    #[test]
    fn a_record_that_cannot_be_read_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let record = resolve(directory.path()).unwrap().join("record.json");
        std::fs::write(&record, b"{}").unwrap();
        let _hook = crate::faults::install(crate::faults::failing("record_read"));
        assert_eq!(record_read(&record).unwrap_err(), "injected");
        #[cfg(windows)]
        {
            let _hook = crate::faults::install(crate::faults::failing("one_link_before"));
            assert_eq!(record_read(&record).unwrap_err(), "injected");
        }
    }

    #[test]
    fn a_path_with_no_name_takes_no_suffix() {
        for path in ["..", ""] {
            let path = Path::new(path);
            assert_eq!(
                suffix(path, ".manifest.json").unwrap_err(),
                format!("{} has an empty name", text(path))
            );
        }
    }

    #[test]
    fn git_that_cannot_start_refuses_the_check() {
        let directory = tempfile::tempdir().unwrap();
        let target = resolve(&directory.path().join("out.md")).unwrap();
        let _hook = crate::faults::install(crate::faults::failing("spawn_git"));
        assert_eq!(
            ignored(&target, "the output").unwrap_err(),
            format!(
                "cannot ask git about out.md in {}: injected; put git on PATH and re-run once the repository is idle",
                text(target.parent().unwrap())
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_disclosure_record_handle_refuses_a_file_link() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("record.json");
        let link = directory.path().join("link.json");
        let contents = b"fabricated disclosure record";
        std::fs::write(&target, contents).unwrap();
        std::os::windows::fs::symlink_file(target.canonicalize().unwrap(), &link).unwrap();

        assert!(open_record(&target).is_ok());
        assert_eq!(
            open_record(&link).unwrap_err(),
            "disclosure record must be a regular file with one link"
        );
        let hard_link = directory.path().join("hard-link.json");
        std::fs::hard_link(&target, &hard_link).unwrap();
        assert_eq!(
            open_record(&target).unwrap_err(),
            "disclosure record must be a regular file with one link"
        );
        assert_eq!(std::fs::read(&target).unwrap(), contents);
    }

    #[test]
    fn missing_windows_entries_short_circuit_metadata_but_unknown_errors_do_not() {
        for code in [2, 3] {
            assert!(!attribute_requires_lstat(u32::MAX, Some(code)).unwrap());
        }
        for code in [0, 5, 32, 1920] {
            assert!(attribute_requires_lstat(u32::MAX, Some(code)).is_err());
        }
        for attributes in [0x400, 0x410, 0x420] {
            assert!(attribute_requires_lstat(attributes, None).is_err());
        }
        for attributes in [0x80, 0x10] {
            assert!(attribute_requires_lstat(attributes, None).unwrap());
        }
    }
    #[test]
    fn an_empty_path_searches_no_directory_not_even_the_current_one() {
        assert!(which_dirs(Some(OsString::new())).is_empty());
    }
    #[test]
    fn the_search_follows_shutil_which_without_adding_the_current_directory() {
        if cfg!(windows) {
            let dirs = which_dirs(Some(OsString::from("C:\\a;;D:\\b")));
            let expected = |items: &[&str]| items.iter().map(PathBuf::from).collect::<Vec<_>>();
            assert_eq!(dirs, expected(&["C:\\a", "", "D:\\b"]));
            assert_eq!(which_dirs(None), expected(&[".", "C:\\bin"]));
            let defaults = [
                "git.COM", "git.EXE", "git.BAT", "git.CMD", "git.VBS", "git.JS", "git.WS", "git.MSC",
            ];
            assert_eq!(which_names(None), defaults);
            assert_eq!(which_names(Some(String::new())), defaults);
            assert_eq!(which_names(Some(".exe.;;.cmd".into())), ["git.exe", "git.cmd"]);
            assert_eq!(which_names(Some(".;.EXE".into())), ["git", "git", "git.EXE"]);
        } else {
            let dirs = which_dirs(Some(OsString::from("/a::/b")));
            assert_eq!(dirs, ["/a", "", "/b"].map(PathBuf::from));
            // POSIX CS_PATH returned by confstr(3): macOS includes sbin and lists /usr/bin first.
            #[cfg(target_os = "macos")]
            assert_eq!(
                which_dirs(None),
                ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from)
            );
            #[cfg(not(target_os = "macos"))]
            assert_eq!(which_dirs(None), ["/bin", "/usr/bin"].map(PathBuf::from));
            assert_eq!(which_names(Some(".EXE".into())), ["git"]);
        }
    }
    #[test]
    fn undecodable_search_directories_keep_their_exact_names() {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};
            let dirs = which_dirs(Some(OsString::from_vec(b"/x\xff:/y\xef\xbf\xbd".to_vec())));
            assert_eq!(dirs[0].as_os_str().as_bytes(), b"/x\xff");
            assert_eq!(dirs[1].as_os_str().as_bytes(), "/y\u{fffd}".as_bytes());
            assert_ne!(dirs[0], dirs[1].with_file_name("x\u{fffd}"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::{OsStrExt, OsStringExt};
            let raw = [u16::from(b'C'), u16::from(b':'), 0xD800, u16::from(b';'), 0xFFFD];
            let dirs = which_dirs(Some(OsString::from_wide(&raw)));
            assert_eq!(dirs[0].as_os_str().encode_wide().collect::<Vec<_>>(), [67, 58, 0xD800]);
            assert_eq!(dirs[1].as_os_str().encode_wide().collect::<Vec<_>>(), [0xFFFD]);
        }
    }
    #[test]
    fn git_argv_timeout_text_preserves_the_complete_argument_list() {
        assert_eq!(
            git_argv(
                Path::new("/usr/bin/git"),
                &["ls-files", "--error-unmatch"],
                std::ffi::OsStr::new("entities.json")
            ),
            "['/usr/bin/git', 'ls-files', '--error-unmatch', '--', 'entities.json']"
        );
    }

    #[test]
    fn every_git_status_branch_preserves_priority_and_refuses_unexpected_answers() {
        for ignored in [0, 1, 3, 128, -15] {
            assert_eq!(
                git_problem(0, ignored).unwrap(),
                "git already tracks it; run git rm --cached, then purge it from history"
            );
            assert_eq!(
                git_problem(128, ignored).unwrap(),
                "it is not inside a git work tree; move it into the repository that ignores it"
            );
        }
        assert!(git_problem(1, 0).is_none());
        assert_eq!(
            git_problem(1, 1).unwrap(),
            "git does not ignore it; add a covering rule to .gitignore"
        );
        for (tracked, ignored) in [(1, 3), (3, 0), (3, 1), (-15, 0), (1, -15)] {
            assert_eq!(
                git_problem(tracked, ignored).unwrap(),
                format!("git answered unexpectedly: ls-files {tracked}, check-ignore {ignored}")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn empty_directory_operand_is_refused_with_its_original_spelling() {
        assert_eq!(
            mkdir(Path::new("")).unwrap_err(),
            "[Errno 2] No such file or directory: ''"
        );
    }
}
