// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Australian Accounting Power BI reference application tooling: the fixture
//! generator and the decimal and calendar rules behind it.

pub mod calendar;
pub mod date;
pub mod decimal;
#[cfg(test)]
mod faults;
pub mod fixtures;
pub mod payday;
pub mod workflow;
