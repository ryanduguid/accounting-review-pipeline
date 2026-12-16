// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[cfg(windows)]
use std::ffi::OsString;
use std::{env, ffi::OsStr, path::PathBuf};

pub fn which_on_path(tool: &str) -> Option<PathBuf> {
    which_on_path_in(tool, None)
}

pub fn which_on_path_in(tool: &str, path_override: Option<&OsStr>) -> Option<PathBuf> {
    let inherited;
    let path = if let Some(path) = path_override {
        path
    } else {
        inherited = env::var_os("PATH")?;
        &inherited
    };
    find_tool(env::split_paths(path), tool)
}

#[cfg(unix)]
fn find_tool(dirs: env::SplitPaths<'_>, tool: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    dirs.map(|dir| dir.join(tool)).find(|candidate| {
        candidate
            .metadata()
            .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
    })
}

#[cfg(windows)]
fn find_tool(dirs: env::SplitPaths<'_>, tool: &str) -> Option<PathBuf> {
    let pathext = env::var_os("PATHEXT").unwrap_or_else(|| OsString::from(".COM;.EXE;.BAT;.CMD"));
    let text = pathext.to_string_lossy();
    let extensions = text.split(';').filter(|ext| !ext.is_empty());
    let lower = tool.to_ascii_lowercase();
    let exact = extensions
        .clone()
        .any(|ext| lower.ends_with(&ext.to_ascii_lowercase()));
    let names: Vec<_> = exact
        .then(|| tool.to_owned())
        .into_iter()
        .chain(extensions.map(|ext| format!("{tool}{ext}")))
        .collect();
    dirs.filter(|dir| !dir.as_os_str().is_empty())
        .find_map(|dir| {
            names
                .iter()
                .map(|name| dir.join(name))
                .find(|candidate| candidate.is_file())
        })
}
