// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use accounting_excel_toolkit::{default_vba_dir, run};
use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

#[cfg(test)]
#[path = "faults.rs"]
mod faults;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    check(
        &arguments,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    )
}

fn check(arguments: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> ExitCode {
    // The executable directory locates the bundled VBA folder. It grants no privilege.
    // nosemgrep: rust.lang.security.current-exe.current-exe
    let executable = std::env::current_exe();
    #[cfg(test)]
    let executable = faults::check("current_exe", std::path::Path::new("")).and(executable);
    let result = executable
        .map_err(|e| e.to_string())
        .and_then(|executable| run(arguments, &default_vba_dir(&executable), out, err));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = write!(
                err,
                "error: {message}{}",
                if cfg!(windows) { "\r\n" } else { "\n" }
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_executable_path_fails_with_the_error() {
        let _hook = faults::install(|point, _| {
            assert_eq!(point, "current_exe");
            Err(io::Error::other("executable path unavailable"))
        });
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let code = check(&[], &mut out, &mut err);

        assert_eq!(code, ExitCode::FAILURE);
        assert!(out.is_empty());
        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("error: executable path unavailable{newline}")
        );
    }
}
