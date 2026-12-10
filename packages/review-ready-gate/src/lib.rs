// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Offline readiness controls and verified, transactional pack files.
#[cfg(test)]
#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;
pub mod cli;
pub mod comparison;
#[cfg(test)]
mod contract_tests;
mod decimal;
pub mod documents;
pub mod engine;
#[cfg(test)]
mod evaluation_tests;
pub mod exceptions;
#[cfg(any(test, feature = "tools"))]
#[doc(hidden)]
pub mod fuzzing;
mod isodate;
pub mod loader;
pub mod models;
#[cfg(feature = "probe")]
pub mod probe;
pub mod profiles;
pub mod publication;
mod pycsv;
mod pyjson;
mod pypath;
mod pytext;
pub mod queue;
pub mod redact;
pub mod report;
pub mod stdio;
mod tables;
#[cfg(test)]
mod test_support;
pub mod viewer;

pub type Result<T> = std::result::Result<T, String>;

pub fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    sha256_hex(&Sha256::digest(bytes))
}

fn sha256_hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
