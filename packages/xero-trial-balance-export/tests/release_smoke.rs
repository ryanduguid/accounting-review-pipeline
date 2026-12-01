// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Release-binary smoke. CI runs it with `cargo test --release --test
//! release_smoke` on the default features, from an empty directory: both
//! installed commands must exit before reading credentials or starting OAuth.

use std::process::Command;

#[test]
fn installed_commands_answer_help_from_an_empty_directory() {
    let dir = std::env::temp_dir().join(format!("xtb-release-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for binary in [
        env!("CARGO_BIN_EXE_export-tb"),
        env!("CARGO_BIN_EXE_xero-tb-auth"),
    ] {
        let help = Command::new(binary)
            .arg("--help")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(help.status.success(), "{binary}: {help:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
