// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::{io, path::Path, process::ExitCode};

fn main() -> ExitCode {
    // The two paths identify the explicit source and disposable copy.
    // nosemgrep: rust.lang.security.args-os.args-os
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [source, project] = args.as_slice() else {
        eprintln!("usage: power-bi-prepare SOURCE DISPOSABLE_PROJECT (ordered JSON paths on stdin)");
        return ExitCode::from(2);
    };
    match australian_accounting_power_bi::workflow::prepare_files(
        Path::new(source),
        Path::new(project),
        io::stdin().lock(),
        io::stdout().lock(),
    ) {
        Ok(true) => ExitCode::SUCCESS,
        // The PowerShell caller can still perform the original operation. No file was written.
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
