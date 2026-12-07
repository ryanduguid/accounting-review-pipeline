//! Copied from apps/grant-acquittal-workpapers/src/oserror.rs; adapted for evatt CPython 3.14.
//! How CPython prints a path and an `OSError` raised for it.

use std::io;

pub use crate::pypath::{decode_os, display, encode_os, text as path_text};
use crate::pytext;

/// `str(Path(raw) / name)` for a plain file name: `os.path.join(raw, name)`, then parsed.
pub fn join(raw: &str, name: &str) -> String {
    if !cfg!(windows) {
        let joined = if raw.is_empty() || raw.ends_with('/') {
            format!("{raw}{name}")
        } else {
            format!("{raw}/{name}")
        };
        return display(&joined);
    }
    let raw = raw.replace('/', "\\");
    let (drive, root, path) = crate::pypath::splitroot(&raw);
    let mut path = path.to_string();
    if !path.is_empty() && !path.ends_with('\\') {
        path.push('\\');
    }
    path.push_str(name);
    // ntpath.join adds a separator between a UNC drive and a relative path.
    let joined = if root.is_empty() && !drive.is_empty() && !drive.ends_with([':', '\\']) {
        format!("{drive}\\{path}")
    } else {
        format!("{drive}{root}{path}")
    };
    display(&joined)
}

fn quoted(path: &str) -> String {
    pytext::repr_os(path)
}

fn message(error: &io::Error) -> String {
    let mut text = error.to_string();
    if let Some(at) = text.rfind(" (os error ") {
        text.truncate(at);
    }
    text
}

/// An `OSError` from `open()` and file reads and writes, which report a C
/// runtime errno on every platform (Windows maps its system error codes).
pub fn file_error(error: &io::Error, path: &str) -> String {
    match error.raw_os_error() {
        Some(code) if cfg!(windows) => {
            let (errno, text) = match code {
                2 | 3 | 15 | 161 => (2, "No such file or directory"),
                5 | 32 | 33 | 19 => (13, "Permission denied"),
                80 | 183 => (17, "File exists"),
                267 => (20, "Not a directory"),
                112 => (28, "No space left on device"),
                _ => (22, "Invalid argument"),
            };
            format!("[Errno {errno}] {text}: {}", quoted(path))
        }
        Some(code) => format!("[Errno {code}] {}: {}", message(error), quoted(path)),
        None => message(error),
    }
}

/// An `OSError` from an `os` function (`os.mkdir`, `os.lstat`, `os.rename`),
/// which reports the system error code itself on Windows.
pub fn os_error(error: &io::Error, path: &str, other: Option<&str>) -> String {
    let Some(code) = error.raw_os_error() else {
        return message(error);
    };
    let (tag, text) = if cfg!(windows) {
        let text = message(error);
        (
            format!("[WinError {code}]"),
            text.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
                .to_string(),
        )
    } else {
        (format!("[Errno {code}]"), message(error))
    };
    match other {
        Some(other) => format!("{tag} {text}: {} -> {}", quoted(path), quoted(other)),
        None => format!("{tag} {text}: {}", quoted(path)),
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn paths_print_like_pathlib() {
        assert_eq!(display("in//./x/"), "in/x");
        assert_eq!(join("in/", "agreements.json"), "in/agreements.json");
        assert_eq!(join(".", "x"), "x");
        assert_eq!(display(""), ".");
        // Roots, from Python 3.15's pathlib on Linux.
        for (raw, shown, joined) in [
            ("/", "/", "/agreements.json"),
            ("//", "//", "//agreements.json"),
            ("///", "/", "/agreements.json"),
            ("//x/./y", "//x/y", "//x/y/agreements.json"),
            ("..", "..", "../agreements.json"),
        ] {
            assert_eq!(display(raw), shown, "{raw}");
            assert_eq!(join(raw, "agreements.json"), joined, "{raw}");
        }
    }

    #[test]
    fn undecodable_arguments_round_trip_like_surrogateescape() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;
        let raw = OsStr::from_bytes(b"in\xff");
        let text = decode_os(raw);
        assert_eq!(pytext::repr_os(&text), "'in\\udcff'");
        assert_eq!(encode_os(&text), raw);
        assert_eq!(path_text(Path::new(raw)), text);
        // A genuine private-use character from the carrier's range stays itself.
        let genuine = OsStr::from_bytes("in\u{10FCFF}\u{10F7FF}".as_bytes());
        let genuine_text = decode_os(genuine);
        assert_ne!(genuine_text, text);
        assert_eq!(encode_os(&genuine_text), genuine);
        assert_eq!(pytext::repr_os(&genuine_text), "'in\\U0010fcff\\U0010f7ff'");
    }

    #[test]
    fn os_errors_print_like_cpython() {
        let missing = io::Error::from_raw_os_error(2);
        assert_eq!(
            file_error(&missing, "in/agreements.json"),
            "[Errno 2] No such file or directory: 'in/agreements.json'"
        );
        let exists = io::Error::from_raw_os_error(17);
        assert_eq!(os_error(&exists, "out", None), "[Errno 17] File exists: 'out'");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn paths_print_like_pathlib() {
        // From Python 3.15's pathlib on Windows.
        for (raw, shown, joined) in [
            ("/", r"\", r"\agreements.json"),
            ("C:", "C:", "C:agreements.json"),
            ("C:/", r"C:\", r"C:\agreements.json"),
            ("C:x", "C:x", r"C:x\agreements.json"),
            ("//server/share", r"\\server\share\", r"\\server\share\agreements.json"),
            ("//server", r"\\server", r"\\server\agreements.json\"),
            (
                r"\\?\UNC\server\share",
                r"\\?\UNC\server\share\",
                r"\\?\UNC\server\share\agreements.json",
            ),
            ("./C:review", r".\C:review", r".\C:review\agreements.json"),
            ("a/", "a", r"a\agreements.json"),
            ("/a//b/.", r"\a\b", r"\a\b\agreements.json"),
        ] {
            assert_eq!(display(raw), shown, "{raw}");
            assert_eq!(join(raw, "agreements.json"), joined, "{raw}");
        }
    }

    #[test]
    fn unpaired_surrogates_round_trip() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use std::path::Path;
        let raw = OsString::from_wide(&[0x69, 0x6E, 0xD800]);
        let text = decode_os(&raw);
        assert_eq!(pytext::repr_os(&text), r"'in\ud800'");
        assert_eq!(encode_os(&text), raw);
        assert_eq!(path_text(Path::new(&raw)), text);
    }
}

#[cfg(test)]
mod error_contract_tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("evatt-oserror-{}-{nonce}-{sequence}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn errors_without_os_codes_preserve_their_native_message() {
        let open = fs::File::open("sample\0name").unwrap_err();
        let rename = fs::rename("sample\0name", "unused").unwrap_err();
        assert_eq!(open.raw_os_error(), None);
        assert_eq!(rename.raw_os_error(), None);
        assert_eq!(file_error(&open, "sample\0name"), open.to_string());
        assert_eq!(os_error(&rename, "sample\0name", Some("unused")), rename.to_string());
    }

    #[cfg(windows)]
    #[test]
    fn a_full_disk_and_unmapped_system_errors_use_cpython_file_errnos() {
        // ERROR_DISK_FULL, then ERROR_INVALID_FUNCTION, which the C runtime maps to EINVAL.
        for (code, expected) in [
            (112, "[Errno 28] No space left on device: 'out.md'"),
            (1, "[Errno 22] Invalid argument: 'out.md'"),
        ] {
            assert_eq!(file_error(&io::Error::from_raw_os_error(code), "out.md"), expected);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_lone_high_surrogate_encodes_as_the_replacement_character() {
        use std::os::unix::ffi::OsStrExt;
        let mut text = String::from("in");
        pytext::push_code_point(&mut text, 0xD800);
        assert_eq!(encode_os(&text), std::ffi::OsStr::from_bytes("in\u{FFFD}".as_bytes()));
    }

    #[cfg(windows)]
    #[test]
    fn real_filesystem_errors_use_cpython_file_errnos() {
        let scratch = Scratch::new();
        let existing = scratch.0.join("existing");
        fs::write(&existing, b"fabricated file").unwrap();
        let missing = fs::File::open(scratch.0.join("missing")).unwrap_err();
        let exists = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&existing)
            .unwrap_err();
        let not_directory = fs::read_dir(&existing).unwrap_err();
        for (error, label, codes, expected) in [
            (
                missing,
                "missing",
                vec![2],
                "[Errno 2] No such file or directory: 'missing'",
            ),
            (exists, "existing", vec![80, 183], "[Errno 17] File exists: 'existing'"),
            (
                not_directory,
                "existing",
                vec![267],
                "[Errno 20] Not a directory: 'existing'",
            ),
        ] {
            assert!(codes.contains(&error.raw_os_error().unwrap()), "{error:?}");
            assert_eq!(file_error(&error, label), expected);
        }
        assert_eq!(fs::read(&existing).unwrap(), b"fabricated file");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn real_rename_errors_include_both_supplied_paths() {
        let scratch = Scratch::new();
        let error = fs::rename(scratch.0.join("missing"), scratch.0.join("destination")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(2));
        assert_eq!(
            os_error(&error, "missing", Some("destination")),
            "[Errno 2] No such file or directory: 'missing' -> 'destination'"
        );
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
    }
}
