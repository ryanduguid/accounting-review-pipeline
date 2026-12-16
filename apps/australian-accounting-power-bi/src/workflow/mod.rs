// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Pinned, offline fabricated review workflow and portable evidence.

mod archive;
mod cli;
mod export;
mod files;
mod html;
mod json;
mod ledger;
mod prepare;
#[cfg(feature = "probe")]
#[doc(hidden)]
pub mod probe;
mod producer;
mod projection;
mod pycsv;
mod run;

pub use cli::entry as command_line;
pub use export::{export, verify as verify_export};
pub use html::render as render_html;
pub use prepare::prepare_files;
pub use projection::projection;
pub use run::{Verified, build, verify};
mod schema;

type Result<T> = std::result::Result<T, String>;

/// Refuse with `message` unless `holds`.
fn ensure(holds: bool, message: &str) -> Result<()> {
    if holds { Ok(()) } else { Err(message.into()) }
}

const MAX_EXPORT_BYTES: usize = 2 * 1024 * 1024;
const MAX_EXPORT_MEMBER: usize = 512 * 1024;
const MAX_EXPORT_FILES: usize = 64;
const BOUNDARY: &str =
    "Fabricated demonstration. Verification and acknowledgement do not approve accounting or close a period.";
const CLOSE_FILES: [&str; 4] = [
    "close-review-pack.json",
    "close-summary.md",
    "exceptions.csv",
    "client-queries.csv",
];
const READY_FILES: [&str; 3] = ["readiness-pack.json", "readiness-summary.md", "findings.csv"];
const PRODUCERS: [(&str, &str, &str, &str); 2] = [
    (
        "close-control",
        "monthly-close-control-plane",
        "closecontrol",
        "closecontrol.cli:main",
    ),
    (
        "review-ready",
        "review-ready-gate",
        "reviewready",
        "reviewready.cli:main",
    ),
];

fn digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex_digest(&Sha256::digest(data))
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex
}
