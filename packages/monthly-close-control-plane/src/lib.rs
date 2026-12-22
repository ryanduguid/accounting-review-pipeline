// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Offline monthly close controls. An acknowledgement never changes a status.

pub mod audit_log;
pub mod bas;
pub mod beneath;
pub mod calculation_evidence;
pub mod classification;
pub mod clearing_tieout;
pub mod cli;
pub mod close_schedules;
pub mod coding;
pub mod comparison;
pub mod decimal;
pub mod drivers;
pub mod duplicates;
pub mod engine;
pub mod entity_register;
pub mod equity;
pub mod exceptions;
#[cfg(test)]
mod faults;
pub mod fixed_assets;
#[cfg(feature = "tools")]
#[doc(hidden)]
pub mod fuzzing;
pub mod health_check;
pub mod inter_entity_tieout;
pub mod isodate;
pub mod journal_entries;
pub mod loader;
pub mod mcp;
mod mcp_extra;
pub mod models;
pub mod overdue;
pub mod payment_check;
pub mod payroll;
pub mod prepayments;
pub mod prepost;
#[cfg(feature = "probe")]
pub mod probe;
pub mod publication;
pub mod pycsv;
pub mod pyjson;
pub mod pypath;
pub mod pytext;
pub mod queries;
pub mod query_digest;
pub mod queue;
pub mod reconciliation;
pub mod reconciliation_report;
pub mod redact;
pub mod render;
pub mod report;
pub mod rollforward;
pub mod rules;
pub mod sampling;
pub mod schedules;
pub mod scorecard;
pub mod signoff;
pub mod statement;
#[allow(unused_macros)]
pub mod stdio;
mod tables;
pub mod viewer;

pub type Result<T> = std::result::Result<T, String>;

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(bytes))
}

pub(crate) struct HashingReader<R> {
    reader: R,
    hasher: sha2::Sha256,
}

impl<R: std::io::Read> HashingReader<R> {
    pub fn new(reader: R) -> Self {
        use sha2::Digest;
        Self {
            reader,
            hasher: sha2::Sha256::new(),
        }
    }

    pub fn finish(self) -> String {
        use sha2::Digest;
        hex(&self.hasher.finalize())
    }
}

impl<R: std::io::Read> std::io::Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        if n > 0 {
            use sha2::Digest;
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

#[cfg(any(test, feature = "probe"))]
mod test_support;
