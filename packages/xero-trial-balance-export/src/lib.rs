// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

pub mod amount;
pub mod auth;
pub mod cache_json;
pub mod cli;
pub mod config;
pub mod dpapi;
pub mod export;
#[cfg(test)]
mod faults;
#[cfg(any(test, feature = "tools"))]
#[doc(hidden)]
pub mod fuzzing;
pub mod http;
mod http_date;
#[cfg(any(test, feature = "tools"))]
pub mod offline;
pub mod paths;
pub mod publication;
#[cfg(any(test, feature = "tools"))]
pub mod pycsv;
pub mod pyjson;
pub mod pypath;
pub mod pytext;
pub mod report;
pub mod stdio;
pub mod tables;
pub mod termsize;
pub mod textwrap;
pub mod tokens;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Failure {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            stdout: String::new(),
            stderr: format!("{}\n", message.into()),
        }
    }
}

pub type Result<T> = std::result::Result<T, Failure>;

#[cfg(any(test, feature = "probe"))]
pub mod compat_probe;

#[cfg(test)]
mod testing {
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    pub struct Scratch(pub PathBuf);
    impl Scratch {
        pub fn new() -> Self {
            // Skip names an earlier process left behind; any other failure stops.
            let mut created = Ok(());
            let path = std::iter::repeat_with(|| {
                // nosemgrep: rust.lang.security.temp-dir.temp-dir
                std::env::temp_dir().join(format!(
                    "xero-rust-test-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ))
            })
            .find(|path| {
                created = fs::create_dir(path);
                !created
                    .as_ref()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
            })
            .expect("names never run out");
            created.expect("scratch directory");
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).expect("remove owned test directory");
        }
    }

    #[test]
    fn scratch_skips_names_an_earlier_process_left_behind() {
        let next = NEXT.load(Ordering::Relaxed);
        // Occupy the next names; another test may take some first, so remove only ours.
        let left: Vec<PathBuf> = (next..next + 64)
            .map(|n| {
                // nosemgrep: rust.lang.security.temp-dir.temp-dir
                std::env::temp_dir().join(format!("xero-rust-test-{}-{n}", std::process::id()))
            })
            .filter(|path| fs::create_dir(path).is_ok())
            .collect();
        let scratch = Scratch::new();
        assert!(scratch.0.is_dir());
        assert!(!left.contains(&scratch.0));
        for path in left {
            fs::remove_dir(path).unwrap();
        }
    }
}
