// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Copied from packages/xero-trial-balance-export/src/faults.rs.
//! Test-only failure injection at operating-system calls no test can make
//! fail: a file's identity, spawning git, opening and reading a disclosure
//! record, and writing the hook session map. Compiled into test builds only.

use std::cell::RefCell;
use std::path::Path;

type Hook = Box<dyn FnMut(&str, &Path) -> std::io::Result<()>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Clears the hook when dropped, so a later test on the same thread runs clean.
pub struct Installed;

impl Drop for Installed {
    fn drop(&mut self) {
        HOOK.with(|hook| *hook.borrow_mut() = None);
    }
}

pub fn install(hook: impl FnMut(&str, &Path) -> std::io::Result<()> + 'static) -> Installed {
    HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    Installed
}

pub fn check(point: &str, path: &Path) -> std::io::Result<()> {
    HOOK.with(|hook| hook.borrow_mut().as_mut().map_or(Ok(()), |hook| hook(point, path)))
}

/// A hook that fails `expected` alone, with the message `injected`.
pub fn failing(expected: &'static str) -> impl FnMut(&str, &Path) -> std::io::Result<()> {
    move |point, _| {
        if point == expected {
            Err(std::io::Error::other("injected"))
        } else {
            Ok(())
        }
    }
}
