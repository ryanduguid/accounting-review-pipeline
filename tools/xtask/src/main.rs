// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! CI helpers run by this repository's workflows from the repository root.
//!
//! - `xtask select-paths`: print `run=` or `components=` for `$GITHUB_OUTPUT`
//!   from `CI_BASE`, `CI_HEAD` and `CI_PATHS` or `CI_COMPONENTS`.
//! - `xtask check-ca-bundle [PACKAGE_DIR]` (feature `ca-bundle`): compare the
//!   Xero exporter's embedded CA bundle with the current certifi release.
//!
//! Each prints its result on stdout and exits 0, or prints one line on stderr
//! and exits 1.

#[cfg(feature = "ca-bundle")]
mod ca_bundle;
mod select_paths;

use std::process::ExitCode;

const USAGE: &str = "usage: xtask select-paths | xtask check-ca-bundle [PACKAGE_DIR]";

fn main() -> ExitCode {
    // The first argument only names the CI helper to run.
    // nosemgrep: rust.lang.security.args.args
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("select-paths") if args.len() == 1 => select_paths::run(&|name| std::env::var(name).ok()),
        #[cfg(feature = "ca-bundle")]
        Some("check-ca-bundle") => ca_bundle::run(&args[1..]),
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}
