// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Select workflow jobs or components from a Git diff without losing the source of a rename.
//!
//! With `CI_COMPONENTS` (`<component dir>: <dependent dir> ...` lines) it prints
//! `components=<JSON list>`: a path inside a component selects it and its
//! dependents, and any other path selects them all. Otherwise it prints
//! `run=true` when a changed path matches a `CI_PATHS` line (`*` and `?` match
//! any characters, `/` included). An empty or unknown `CI_BASE` selects
//! everything; a failed `git diff` is an error, never a skip.

use std::process::{Command, Stdio};

type Graph = Vec<(String, Vec<String>)>;

/// Python's `str.isspace`: Rust's White_Space plus the 4 information separators.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python's `str.splitlines`, whose line boundaries include more than `\n`.
fn lines(text: &str) -> Vec<&str> {
    let boundary = |c: char| {
        matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    };
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(end) = rest.find(boundary) {
        out.push(&rest[..end]);
        let width = if rest[end..].starts_with("\r\n") {
            2
        } else {
            rest[end..].chars().next().map_or(1, char::len_utf8)
        };
        rest = &rest[end + width..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

fn parse_components(text: &str) -> Result<Graph, String> {
    let mut graph: Graph = Vec::new();
    for line in lines(text) {
        if line.trim_matches(is_space).is_empty() {
            continue;
        }
        let (name, dependents) = line.split_once(':').unwrap_or((line, ""));
        let name = name.trim_matches(is_space).to_owned();
        let dependents = dependents
            .split(is_space)
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
            .collect();
        match graph.iter_mut().find(|(known, _)| *known == name) {
            Some(entry) => entry.1 = dependents,
            None => graph.push((name, dependents)),
        }
    }
    let mut unknown: Vec<&String> = graph
        .iter()
        .flat_map(|(_, d)| d)
        .filter(|d| !graph.iter().any(|(name, _)| name == *d))
        .collect();
    unknown.sort();
    unknown.dedup();
    if unknown.is_empty() {
        Ok(graph)
    } else {
        let names: Vec<String> = unknown.iter().map(|name| format!("'{name}'")).collect();
        Err(format!(
            "CI_COMPONENTS names unknown dependents: [{}]",
            names.join(", ")
        ))
    }
}

fn select_components<'a>(paths: &[String], graph: &'a Graph) -> Vec<&'a str> {
    let every = || graph.iter().map(|(name, _)| name.as_str()).collect();
    let mut selected: Vec<&str> = Vec::new();
    for path in paths {
        let Some((owner, dependents)) = graph.iter().find(|(name, _)| path.starts_with(&format!("{name}/"))) else {
            return every();
        };
        selected.push(owner);
        selected.extend(dependents.iter().map(String::as_str));
    }
    let chosen: Vec<&str> = graph
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| selected.contains(name))
        .collect();
    if chosen.is_empty() { every() } else { chosen }
}

/// `fnmatch.fnmatchcase` for patterns without a character class.
fn wildcard(name: &[char], pattern: &[char]) -> bool {
    let (mut n, mut p) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    p = at + 1;
                    n = from + 1;
                    star = Some((at, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

fn matches(paths: &[String], patterns: &[&str]) -> bool {
    let patterns: Vec<Vec<char>> = patterns.iter().map(|p| p.chars().collect()).collect();
    paths.iter().any(|path| {
        let path: Vec<char> = path.chars().collect();
        patterns.iter().any(|pattern| wildcard(&path, pattern))
    })
}

fn git(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("git: {error}"))
}

fn known_commit(base: &str) -> Result<bool, String> {
    Ok(!base.is_empty()
        && git(&["cat-file", "-e", &format!("{base}^{{commit}}")])?
            .status
            .success())
}

fn changed_paths(base: &str, head: &str) -> Result<Vec<String>, String> {
    let output = git(&["diff", "--name-only", "--no-renames", "-z", base, head])?;
    if !output.status.success() {
        return Err(format!(
            "git diff {base} {head} failed: {}",
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or_default()
        ));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| "git diff printed a path that is not UTF-8".to_owned())?;
    Ok(text
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Python's `json.dumps` of a list of strings (`ensure_ascii`, `", "` separator).
fn json_list(items: &[&str]) -> String {
    let quoted: Vec<String> = items
        .iter()
        .map(|item| {
            let mut out = String::from('"');
            for unit in item.encode_utf16() {
                match unit {
                    0x22 => out.push_str("\\\""),
                    0x5c => out.push_str("\\\\"),
                    0x0a => out.push_str("\\n"),
                    0x0d => out.push_str("\\r"),
                    0x09 => out.push_str("\\t"),
                    0x08 => out.push_str("\\b"),
                    0x0c => out.push_str("\\f"),
                    0x20..=0x7e => out.push(char::from(u8::try_from(unit).unwrap_or(b'?'))),
                    _ => out.push_str(&format!("\\u{unit:04x}")),
                }
            }
            out.push('"');
            out
        })
        .collect();
    format!("[{}]", quoted.join(", "))
}

/// The `$GITHUB_OUTPUT` line, read from the environment through `env`.
pub fn run(env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let base = env("CI_BASE").unwrap_or_default();
    let head = env("CI_HEAD").unwrap_or_else(|| "HEAD".to_owned());
    let components = env("CI_COMPONENTS").unwrap_or_default();
    if !components.trim_matches(is_space).is_empty() {
        let graph = parse_components(&components)?;
        let paths = if known_commit(&base)? {
            changed_paths(&base, &head)?
        } else {
            Vec::new()
        };
        return Ok(format!(
            "components={}\n",
            json_list(&select_components(&paths, &graph))
        ));
    }
    let patterns = env("CI_PATHS").ok_or("CI_PATHS is not set")?;
    let patterns = lines(&patterns);
    if patterns.iter().all(|pattern| pattern.is_empty()) {
        return Err("CI_PATHS must include at least one path pattern".to_owned());
    }
    // Fail closed: fnmatch's character classes are not reproduced here.
    if let Some(pattern) = patterns.iter().find(|pattern| pattern.contains('[')) {
        return Err(format!(
            "CI_PATHS pattern {pattern:?} uses '[', which this selector does not support"
        ));
    }
    let selected = !known_commit(&base)? || matches(&changed_paths(&base, &head)?, &patterns);
    Ok(format!("run={selected}\n"))
}

#[cfg(test)]
mod tests;
