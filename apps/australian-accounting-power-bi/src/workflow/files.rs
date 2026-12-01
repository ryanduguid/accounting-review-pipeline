// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::Result;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

pub(super) fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn local_prefix(text: &str) -> bool {
    !text
        .as_bytes()
        .get(..2)
        .is_some_and(|prefix| prefix.iter().all(|byte| b"/\\".contains(byte)) || prefix.eq_ignore_ascii_case(b"Z:"))
}

pub fn ordinary(path: &Path) -> Result<PathBuf> {
    if !local_prefix(&path.as_os_str().to_string_lossy()) {
        return Err("Use a local directory.".into());
    }
    let absolute = std::path::absolute(path).map_err(|error| error.to_string())?;
    if !local_prefix(&absolute.as_os_str().to_string_lossy()) {
        return Err("Use a local directory.".into());
    }
    let (mut current, mut missing_depth) = (PathBuf::new(), 0usize);
    // A local absolute path is not verbatim, so its components hold no `.`.
    for component in absolute.components() {
        if component == Component::ParentDir {
            current.pop();
            missing_depth = missing_depth.saturating_sub(1);
            continue;
        }
        current.push(component.as_os_str());
        if missing_depth > 0 {
            missing_depth += 1;
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if linked(&metadata) => return Err("Linked paths are not admitted.".into()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing_depth = 1,
            Err(error) => return Err(error.to_string()),
        }
    }
    resolve_existing_prefix(current)
}

fn resolve_existing_prefix(mut path: PathBuf) -> Result<PathBuf> {
    let mut missing = Vec::new();
    loop {
        match fs::canonicalize(&path) {
            Ok(mut resolved) => {
                #[cfg(windows)]
                {
                    use std::os::windows::ffi::{OsStrExt, OsStringExt};
                    let wide: Vec<_> = resolved.as_os_str().encode_wide().collect();
                    // fs::canonicalize always returns a verbatim `\\?\` path on Windows.
                    resolved =
                        std::ffi::OsString::from_wide(wide.strip_prefix(&[92, 92, 63, 92]).unwrap_or(&wide)).into();
                }
                for component in missing.into_iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(path.file_name().ok_or("Cannot resolve the local path.")?.to_owned());
                let popped = path.pop();
                assert!(popped, "an absolute path with a final name has a parent");
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

pub fn new_output(path: &Path) -> Result<PathBuf> {
    let path = ordinary(path)?;
    if path.try_exists().map_err(|error| error.to_string())? {
        return Err("Output must be new.".into());
    }
    if path.ancestors().skip(1).any(|parent| {
        [".git", ".hg", ".svn", ".bzr"]
            .iter()
            .any(|marker| parent.join(marker).exists())
    }) {
        return Err("Generated reviews must be outside version control.".into());
    }
    Ok(path)
}

pub fn open_regular(path: &Path) -> Result<File> {
    let path = ordinary(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path).map_err(|error| error.to_string())?;
    if !file.metadata().map_err(|error| error.to_string())?.is_file() {
        return Err("Input must be a regular file.".into());
    }
    Ok(file)
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    open_regular(path)?
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    Ok(data)
}

pub fn bounded_read(path: &Path, maximum: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    open_regular(path)?
        .take(maximum as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() > maximum {
        return Err("Export archive exceeds the size limit.".into());
    }
    Ok(data)
}

#[derive(Debug, PartialEq, Eq)]
struct Identity(u64, u64);

#[cfg(unix)]
fn identity(file: &File) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    Ok(Identity(metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn information(file: &File) -> Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut information = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: the file owns its handle and the output has the required size.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), information.as_mut_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: the successful call initialised information.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    Ok(unsafe { information.assume_init() })
}

#[cfg(windows)]
fn identity(file: &File) -> Result<Identity> {
    let metadata = information(file)?;
    Ok(Identity(
        u64::from(metadata.dwVolumeSerialNumber),
        (u64::from(metadata.nFileIndexHigh) << 32) | u64::from(metadata.nFileIndexLow),
    ))
}

pub fn single_link(file: &File) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata().map_err(|error| error.to_string())?.nlink() == 1)
    }
    #[cfg(windows)]
    {
        Ok(information(file)?.nNumberOfLinks == 1)
    }
}

pub fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    write_new_with(path, |file| {
        file.write_all(data)?;
        file.flush()
    })
}

fn write_new_with(path: &Path, write: impl FnOnce(&mut File) -> std::io::Result<()>) -> Result<()> {
    write_identified(path, write, identity)
}

fn write_identified(
    path: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
    mut identify: impl FnMut(&File) -> Result<Identity>,
) -> Result<()> {
    let path = ordinary(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    let created = match identify(&file) {
        Ok(created) => created,
        Err(error) => {
            let recovered = identify(&file).ok();
            drop(file);
            remove_created(&path, recovered)?;
            return Err(error);
        }
    };
    let result = write(&mut file);
    drop(file);
    if result.is_err() {
        remove_created(&path, Some(created))?;
    }
    result.map_err(|error| error.to_string())
}

fn remove_created(path: &Path, created: Option<Identity>) -> Result<()> {
    if created.is_some() && open_regular(path).and_then(|file| identity(&file)).ok() == created {
        fs::remove_file(path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub struct Temporary(pub PathBuf);

impl Temporary {
    pub fn new(prefix: &str) -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let now = std::time::SystemTime::now();
        // A hooked clock reads one second before 1970.
        #[cfg(test)]
        let now = crate::faults::check("clock", Path::new(""))
            .map_or(std::time::UNIX_EPOCH - std::time::Duration::from_secs(1), |()| now);
        let stamp = now
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let base = ordinary(&std::env::temp_dir())?;
        Self::create_in(&base, || {
            let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
            format!("{prefix}{}-{stamp}-{sequence}", std::process::id())
        })
    }

    /// The first of up to 100 candidate names under `base` that can be created as a new
    /// private directory: Unix mode 0700, and creation fails when the name exists.
    fn create_in(base: &Path, mut name: impl FnMut() -> String) -> Result<Self> {
        for _ in 0..100 {
            let path = base.join(name());
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.to_string()),
            }
        }
        Err("Could not create a temporary review directory.".into())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_refuses_existing_and_versioned_paths() {
        let temporary = Temporary::new("pbi-files-test-").unwrap();
        let output = temporary.0.join("output");
        write_new(&output, b"first").unwrap();
        assert!(write_new(&output, b"second").is_err());
        assert_eq!(read(&output).unwrap(), b"first");
        assert_eq!(new_output(&output).unwrap_err(), "Output must be new.");
        assert_eq!(bounded_read(&output, 5).unwrap(), b"first");
        assert_eq!(
            bounded_read(&output, 4).unwrap_err(),
            "Export archive exceeds the size limit."
        );
        fs::write(temporary.0.join(".git"), b"fixture marker").unwrap();
        assert!(new_output(&temporary.0.join("missing")).is_err());
        assert!(ordinary(Path::new("Z:/private")).is_err());
        assert!(ordinary(Path::new("\\\\server\\private")).is_err());
        for path in [
            "//server/share/private",
            "\\/server/share/private",
            "/\\server/share/private",
            "//?/C:/private",
            "z:relative",
        ] {
            assert!(!local_prefix(path), "{path}");
        }
        for path in ["/tmp/local", "C:/local", "relative/local"] {
            assert!(local_prefix(path), "{path}");
        }
    }

    #[test]
    fn failed_write_removes_only_its_own_file() {
        let temporary = Temporary::new("pbi-files-test-").unwrap();
        let output = temporary.0.join("output");
        let result = write_new_with(&output, |file| {
            file.write_all(b"partial")?;
            Err(std::io::Error::other("fixture failure"))
        });
        assert!(result.is_err());
        assert!(!output.exists());
        let result = write_new_with(&output, |_| {
            fs::rename(&output, temporary.0.join("displaced"))?;
            fs::write(&output, b"replacement")?;
            Err(std::io::Error::other("fixture replacement"))
        });
        assert!(result.is_err());
        assert_eq!(read(&output).unwrap(), b"replacement");
    }

    /// A write that leaves evidence: a file holds `marked` only if this ran on it.
    fn mark(file: &mut File) -> std::io::Result<()> {
        file.write_all(b"marked")
    }

    #[test]
    fn identity_failure_cleans_only_when_the_owned_descriptor_can_still_identify_it() {
        let temporary = Temporary::new("pbi-identity-failure-").unwrap();
        let identified = temporary.0.join("identified");
        write_identified(&identified, mark, identity).unwrap();
        assert_eq!(read(&identified).unwrap(), b"marked");
        let output = temporary.0.join("output");
        let mut calls = 0;
        let result = write_identified(&output, mark, |file| {
            calls += 1;
            if calls == 1 {
                Err("fixture initial identity failure".into())
            } else {
                identity(file)
            }
        });
        assert_eq!(result.unwrap_err(), "fixture initial identity failure");
        assert!(!output.exists());
        let result = write_identified(&output, mark, |_| {
            if !temporary.0.join("displaced").exists() {
                fs::rename(&output, temporary.0.join("displaced")).unwrap();
                fs::write(&output, b"another writer").unwrap();
            }
            Err("fixture unavailable descriptor identity".into())
        });
        assert!(result.is_err());
        assert_eq!(read(&output).unwrap(), b"another writer");
        // The descriptor that failed identity was never written.
        assert_eq!(read(&temporary.0.join("displaced")).unwrap(), b"");
    }

    #[test]
    fn temporary_directories_skip_taken_names_and_report_creation_failures() {
        let temporary = Temporary::new("pbi-temporary-names-").unwrap();
        fs::create_dir(temporary.0.join("taken")).unwrap();
        let mut names = ["taken", "fresh"].into_iter();
        let created = Temporary::create_in(&temporary.0, || names.next().unwrap().into()).unwrap();
        assert_eq!(created.0, temporary.0.join("fresh"));
        assert!(created.0.is_dir());
        let exhausted = Temporary::create_in(&temporary.0, || "taken".into());
        assert_eq!(
            exhausted.err().unwrap(),
            "Could not create a temporary review directory."
        );
        // Windows reports a missing parent directory as ERROR_PATH_NOT_FOUND, Unix as ENOENT.
        let code = if cfg!(windows) { 3 } else { 2 };
        let orphan = Temporary::create_in(&temporary.0.join("missing"), || "child".into());
        assert!(orphan.err().unwrap().ends_with(&format!("(os error {code})")));
    }

    #[test]
    fn a_clock_before_1970_is_reported_when_naming_a_temporary_directory() {
        let _hook = crate::faults::install(|point, _| {
            assert_eq!(point, "clock");
            Err(std::io::Error::other("clock unavailable"))
        });
        let error = Temporary::new("pbi-clock-").err().unwrap();
        assert!(error.contains("later than"), "{error}");
    }

    /// This process's memory file is a regular file, but reading from address 0 fails.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_read_that_fails_after_opening_a_regular_file_is_reported() {
        let memory = PathBuf::from(format!("/proc/{}/mem", std::process::id()));
        let expected = "Input/output error (os error 5)";
        assert_eq!(read(&memory).unwrap_err(), expected);
        assert_eq!(bounded_read(&memory, 4).unwrap_err(), expected);
    }

    #[cfg(unix)]
    #[test]
    fn unix_lookup_failures_other_than_absence_are_reported() {
        let temporary = Temporary::new("pbi-lookup-failure-").unwrap();
        let file = temporary.0.join("file");
        fs::write(&file, b"fixture").unwrap();
        assert_eq!(
            ordinary(&file.join("child")).unwrap_err(),
            "Not a directory (os error 20)"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_device_names_and_device_handles_are_refused() {
        // GetFullPathNameW maps a bare device name into the device namespace, `\\.\NUL`.
        assert_eq!(ordinary(Path::new("NUL")).unwrap_err(), "Use a local directory.");
        // The NUL device answers GetFileInformationByHandle with ERROR_INVALID_FUNCTION.
        let device = File::open("NUL").unwrap();
        assert!(single_link(&device).unwrap_err().ends_with("(os error 1)"));
    }

    #[test]
    fn linked_ancestors_are_refused_even_after_a_missing_subtree() {
        let temporary = Temporary::new("pbi-linked-path-").unwrap();
        let target = Temporary::new("pbi-link-target-").unwrap();
        let link = temporary.0.join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target.0, &link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let output = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&link)
                .arg(&target.0)
                .creation_flags(0x0800_0000)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        }
        for path in [link.join("child"), temporary.0.join("missing/../linked/child")] {
            assert!(ordinary(&path).unwrap_err().contains("Linked paths"));
            assert!(read(&path).is_err());
        }
        assert_eq!(
            ordinary(&temporary.0.join("missing/../local-output")).unwrap(),
            temporary.0.join("local-output")
        );
    }

    #[cfg(unix)]
    #[test]
    fn fifo_inputs_are_refused_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt;
        let temporary = Temporary::new("pbi-fifo-").unwrap();
        let path = temporary.0.join("pipe");
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is terminated and remains live for this call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        assert!(read(&path).unwrap_err().contains("regular file"));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_reparse_point_that_is_not_a_link_is_refused() {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Networking::WinSock::{
            AF_UNIX, INVALID_SOCKET, SOCK_STREAM, SOCKADDR, SOCKADDR_UN, WSACleanup, WSADATA, WSAStartup, bind,
            closesocket, socket,
        };
        // Binding an AF_UNIX socket creates a file whose reparse tag is not a name
        // surrogate, so the standard library does not call it a symlink.
        let temporary = Temporary::new("pbi-socket-").unwrap();
        let path = temporary.0.join("socket");
        let mut address = SOCKADDR_UN {
            sun_family: AF_UNIX,
            sun_path: [0; 108],
        };
        let name = path.to_str().unwrap().as_bytes();
        assert!(
            name.len() < address.sun_path.len(),
            "temporary path too long for a socket"
        );
        for (slot, byte) in address.sun_path.iter_mut().zip(name) {
            *slot = byte.cast_signed();
        }
        // SAFETY: data is writable and has the size WSAStartup fills.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let started = unsafe {
            let mut data = std::mem::zeroed::<WSADATA>();
            WSAStartup(0x0202, &raw mut data)
        };
        assert_eq!(started, 0);
        // SAFETY: Winsock is started; the call takes no pointers.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let handle = unsafe { socket(AF_UNIX.into(), SOCK_STREAM, 0) };
        assert_ne!(handle, INVALID_SOCKET, "AF_UNIX sockets need Windows 10 1803 or later");
        // SAFETY: the address is initialised, live and as long as the length passed.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let bound = unsafe {
            bind(
                handle,
                (&raw const address).cast::<SOCKADDR>(),
                size_of::<SOCKADDR_UN>() as i32,
            )
        };
        // SAFETY: the socket is open and closed once; cleanup balances WSAStartup.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        unsafe {
            closesocket(handle);
            WSACleanup();
        }
        assert_eq!(bound, 0);
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.file_type().is_symlink());
        assert_ne!(metadata.file_attributes() & 0x400, 0);
        assert!(linked(&metadata));
        assert_eq!(ordinary(&path).unwrap_err(), "Linked paths are not admitted.");
        assert_eq!(read(&path.join("child")).unwrap_err(), "Linked paths are not admitted.");
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_directory_that_cannot_be_opened_is_reported_when_resolved() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FileDispositionInfo, SetFileInformationByHandle,
        };
        let temporary = Temporary::new("pbi-denied-").unwrap();
        let denied = temporary.0.join("denied");
        fs::create_dir(&denied).unwrap();
        // Marked for deletion with the classic disposition, the directory keeps its entry
        // in the parent's listing until this handle closes, so the walk's lookup still
        // succeeds, but every new open of it is refused whatever the caller's rights or
        // privileges. Unlike a deny entry, backup semantics do not bypass this.
        let pending = fs::OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&denied)
            .unwrap();
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the handle is open and the buffer is a live FILE_DISPOSITION_INFO of
        // the size passed.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let marked = unsafe {
            SetFileInformationByHandle(
                pending.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        assert_ne!(marked, 0, "{}", std::io::Error::last_os_error());
        assert!(fs::symlink_metadata(&denied).unwrap().is_dir());
        let refusal = fs::canonicalize(&denied).unwrap_err();
        assert_eq!(refusal.kind(), std::io::ErrorKind::PermissionDenied);
        for path in [denied.clone(), denied.join("new-output")] {
            assert_eq!(ordinary(&path).unwrap_err(), refusal.to_string());
        }
        // Closing the last handle deletes the directory; then the temporary root goes.
        drop(pending);
        assert_eq!(
            fs::symlink_metadata(&denied).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        let root = temporary.0.clone();
        drop(temporary);
        assert_eq!(
            fs::symlink_metadata(&root).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[cfg(windows)]
    #[test]
    fn ordinary_resolves_windows_spelling_before_appending_missing_output_names() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let temporary = Temporary::new("pbi-path-spelling-").unwrap();
        let wide: Vec<_> = temporary.0.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: the input is terminated; the first call requests the output length.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let size = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
        assert_ne!(size, 0);
        let mut short = vec![0; size as usize];
        // SAFETY: both buffers have their declared sizes and remain live.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let length = unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), size) };
        assert!(length > 0 && length < size);
        let alias = PathBuf::from(std::ffi::OsString::from_wide(&short[..length as usize]));
        assert_eq!(
            ordinary(&alias.join("new-output")).unwrap(),
            temporary.0.join("new-output")
        );
        let lower = PathBuf::from(temporary.0.to_str().unwrap().to_ascii_lowercase());
        assert_eq!(
            ordinary(&lower.join("new-output")).unwrap(),
            temporary.0.join("new-output")
        );
    }
}
