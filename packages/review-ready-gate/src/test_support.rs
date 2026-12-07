// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[path = "../tests/support/temp.rs"]
mod temp;
pub use temp::TempDir;
pub fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")
}
pub fn copy_example(name: &str, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(examples().join(name)).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), destination.join(entry.file_name())).unwrap();
    }
}
pub fn review(profile: &str, dir: &Path) -> crate::Result<crate::models::ReadinessPack> {
    crate::engine::review_pack(
        profile,
        dir,
        None,
        crate::decimal::Decimal::parse("0.01").unwrap(),
        &[],
    )
}
pub fn ready_pack() -> crate::models::ReadinessPack {
    review("bas", &examples().join("bas-ready")).unwrap()
}
