// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Select workflow jobs or components from a Git diff without losing the source of a rename.
//!
//! With `CI_COMPONENTS` (`<component dir>: <dependent dir> ...` lines) it prints
//! `components=<JSON list>`: a path inside a component selects it and its
//! dependents, a path matching a `CI_INERT_PATHS` line (`<pattern>: <component
//! dir> ...`) selects only the components named there, and any other path
//! selects them all. When `CI_COVERAGE_FLOORS`
//! (`<component dir>: <0..=100>` lines) and `CI_MATRIX_OS` are also set, it
//! prints `rust_matrix=<JSON list>` for the selected components and runners.
//! Otherwise it prints `run=true` when a changed path matches a `CI_PATHS` line
//! (`*` and `?` match any characters, `/` included). An empty or unknown
//! `CI_BASE` selects everything; a failed `git diff` is an error, never a skip.

use std::process::{Command, Stdio};

type Graph = Vec<(String, Vec<String>)>;

fn parse_components(text: &str) -> Result<Graph, String> {
    let mut graph: Graph = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (name, dependents) = line.split_once(':').unwrap_or((line, ""));
        let name = name.trim().to_owned();
        let dependents = dependents.split_whitespace().map(str::to_owned).collect();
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

fn parse_inert(text: &str, graph: &Graph) -> Result<Graph, String> {
    let mut inert: Graph = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (pattern, readers) = line.split_once(':').unwrap_or((line, ""));
        let readers: Vec<String> = readers.split_whitespace().map(str::to_owned).collect();
        if pattern.contains('[')
            || readers.is_empty()
            || readers.iter().any(|r| !graph.iter().any(|(name, _)| name == r))
        {
            return Err(format!(
                "CI_INERT_PATHS line needs a pattern without '[' and known components: {line:?}"
            ));
        }
        inert.push((pattern.trim().to_owned(), readers));
    }
    Ok(inert)
}

fn select_components<'a>(paths: &[String], graph: &'a Graph, inert: &Graph) -> Vec<&'a str> {
    let every = || graph.iter().map(|(name, _)| name.as_str()).collect();
    let mut selected: Vec<&str> = Vec::new();
    for path in paths {
        if let Some((owner, dependents)) = graph.iter().find(|(name, _)| path.starts_with(&format!("{name}/"))) {
            selected.push(owner);
            selected.extend(dependents.iter().map(String::as_str));
        } else if let Some((_, readers)) = inert
            .iter()
            .find(|(pattern, _)| matches(std::slice::from_ref(path), &[pattern.as_str()]))
        {
            selected.extend(readers.iter().map(String::as_str));
        } else {
            return every();
        }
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

fn parse_floors(text: &str, graph: &Graph) -> Result<Vec<(String, u8)>, String> {
    let mut floors: Vec<(String, u8)> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (name, raw) = line
            .split_once(':')
            .ok_or_else(|| format!("CI_COVERAGE_FLOORS line missing ':': {line:?}"))?;
        let name = name.trim().to_owned();
        let floor: u8 = raw
            .trim()
            .parse()
            .ok()
            .filter(|&value| value <= 100)
            .ok_or_else(|| format!("CI_COVERAGE_FLOORS invalid floor for '{name}': {:?}", raw.trim()))?;
        if floors.iter().any(|(known, _)| *known == name) {
            return Err(format!("CI_COVERAGE_FLOORS names '{name}' more than once"));
        }
        if !graph.iter().any(|(known, _)| *known == name) {
            return Err(format!("CI_COVERAGE_FLOORS names unknown component '{name}'"));
        }
        floors.push((name, floor));
    }
    let missing: Vec<String> = graph
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !floors.iter().any(|(known, _)| known == name))
        .map(|name| format!("'{name}'"))
        .collect();
    if missing.is_empty() {
        Ok(floors)
    } else {
        Err(format!("CI_COVERAGE_FLOORS omits components: [{}]", missing.join(", ")))
    }
}

fn parse_oses(text: &str) -> Result<Vec<&str>, String> {
    let mut oses = Vec::new();
    for os in text.split_whitespace() {
        if oses.contains(&os) {
            return Err(format!("CI_MATRIX_OS names '{os}' more than once"));
        }
        oses.push(os);
    }
    if oses.is_empty() {
        return Err("CI_MATRIX_OS must include at least one runner".to_owned());
    }
    Ok(oses)
}

fn json_string(item: &str) -> String {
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
}

/// Python's `json.dumps` of a list of strings (`ensure_ascii`, `", "` separator).
fn json_list(items: &[&str]) -> String {
    let quoted: Vec<String> = items.iter().map(|item| json_string(item)).collect();
    format!("[{}]", quoted.join(", "))
}

fn rust_matrix_json(selected: &[&str], floors: &[(String, u8)], oses: &[&str]) -> String {
    let mut entries = Vec::new();
    for &os in oses {
        for &package_dir in selected {
            let (_, floor) = floors
                .iter()
                .find(|(name, _)| name == package_dir)
                .expect("validated floor");
            entries.push(format!(
                "{{\"os\": {}, \"package_dir\": {}, \"coverage_floor\": {floor}}}",
                json_string(os),
                json_string(package_dir),
            ));
        }
    }
    format!("[{}]", entries.join(", "))
}

fn run_components(
    components: &str,
    base: &str,
    head: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let graph = parse_components(components)?;
    let inert = parse_inert(&env("CI_INERT_PATHS").unwrap_or_default(), &graph)?;
    let paths = if known_commit(base)? {
        changed_paths(base, head)?
    } else {
        Vec::new()
    };
    let selected = select_components(&paths, &graph, &inert);
    let mut out = format!("components={}\n", json_list(&selected));
    if let Some(floors_text) = env("CI_COVERAGE_FLOORS") {
        let floors = parse_floors(&floors_text, &graph)?;
        let os_text = env("CI_MATRIX_OS").unwrap_or_default();
        let oses = parse_oses(&os_text)?;
        out.push_str(&format!(
            "rust_matrix={}\n",
            rust_matrix_json(&selected, &floors, &oses)
        ));
    }
    Ok(out)
}

/// The `$GITHUB_OUTPUT` line(s), read from the environment through `env`.
pub fn run(env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let base = env("CI_BASE").unwrap_or_default();
    let head = env("CI_HEAD").unwrap_or_else(|| "HEAD".to_owned());
    let components = env("CI_COMPONENTS").unwrap_or_default();
    if !components.trim().is_empty() {
        return run_components(&components, &base, &head, env);
    }
    let patterns = env("CI_PATHS").ok_or("CI_PATHS is not set")?;
    let patterns: Vec<&str> = patterns.lines().collect();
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
