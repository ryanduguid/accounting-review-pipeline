// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[cfg(test)]
use std::path::PathBuf;

#[path = "../tests/support/temp.rs"]
mod temp;
pub use temp::TempDir;
#[cfg(test)]
pub fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")
}

#[cfg(test)]
pub enum Step {
    Interrupt,
    Bytes(&'static [u8]),
    OtherErr,
}

#[cfg(test)]
pub struct FaultReader(pub std::collections::VecDeque<Step>);

#[cfg(test)]
impl std::io::Read for FaultReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.pop_front() {
            Some(Step::Interrupt) => Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "interrupted",
            )),
            Some(Step::Bytes(bytes)) => {
                let n = buf.len().min(bytes.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                if n < bytes.len() {
                    self.0.push_front(Step::Bytes(&bytes[n..]));
                }
                Ok(n)
            }
            Some(Step::OtherErr) => Err(std::io::Error::other("read failed")),
            None => Ok(0),
        }
    }
}
