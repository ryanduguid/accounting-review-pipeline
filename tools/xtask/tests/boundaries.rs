// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Static repository boundary checks for Accounting Review Pipeline.
//!
//! Replaces `tests/test_boundaries.py`.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use regex::Regex;

const COMPONENT_PARENTS: [&str; 3] = ["packages", "adapters", "apps"];
const ALLOWED_NETWORK: [&str; 1] = ["packages/xero-trial-balance-export"];

const NETWORK_CRATES: &[&str] = &[
    "actix-web",
    "async-net",
    "async-tls",
    "attohttpc",
    "aws-smithy-http",
    "axum",
    "boring",
    "curl",
    "curl-sys",
    "dns-lookup",
    "ftp",
    "h2",
    "h3",
    "hickory-resolver",
    "http-body",
    "http-client",
    "http-types",
    "hyper",
    "hyper-util",
    "isahc",
    "lettre",
    "minreq",
    "mio",
    "native-tls",
    "nyquest",
    "oauth2",
    "octocrab",
    "openidconnect",
    "openssl",
    "openssl-sys",
    "poem",
    "quinn",
    "reqwest",
    "rocket",
    "rquest",
    "russh",
    "rustls",
    "socket2",
    "ssh2",
    "suppaftp",
    "surf",
    "tiny_http",
    "tokio-native-tls",
    "tokio-rustls",
    "tokio-tungstenite",
    "tonic",
    "trust-dns-resolver",
    "tungstenite",
    "ureq",
    "warp",
    "wreq",
    "xero",
    "xero-rs",
];

const NETWORK_EXECUTABLES: &[&str] = &[
    "curl",
    "ftp",
    "http",
    "invoke-restmethod",
    "invoke-webrequest",
    "nc",
    "ncat",
    "netcat",
    "scp",
    "sftp",
    "ssh",
    "telnet",
    "wget",
    "xh",
];

const PYTHON_NETWORK_MODULES: &[&str] = &[
    "aiohttp",
    "http.client",
    "httpx",
    "requests",
    "socket",
    "urllib.request",
    "urllib3",
];

const SIBLING_PYTHON_PACKAGES: &[&str] = &[
    "accounting_excel_toolkit",
    "elizabeth_anne_alexander",
    "evatt",
    "grant_acquittal_workpapers",
    "monthly_close_control_plane",
    "review_ready_gate",
    "xero_trial_balance_export",
];

const SKIP_SEGMENTS: [&str; 6] = [
    "/tests/",
    "/differential/",
    "/benches/",
    "/examples/",
    "/fuzz/",
    "/tools/",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn tracked_files() -> Vec<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root())
        .arg("ls-files")
        .output()
        .expect("git ls-files");
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .expect("utf8")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn component_roots() -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    for parent in COMPONENT_PARENTS {
        let dir = root().join(parent);
        if !dir.is_dir() {
            continue;
        }
        let mut children: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("read_dir")
            .map(|e| e.expect("entry").path())
            .collect();
        children.sort();
        for child in children {
            if child.is_dir() && (child.join("Cargo.toml").is_file() || child.join("pyproject.toml").is_file()) {
                let name = child.file_name().expect("name").to_string_lossy();
                found.insert(format!("{parent}/{name}"), child);
            }
        }
    }
    found
}

fn cargo_dep_tables(table: &toml::Table) -> Vec<&toml::Table> {
    let mut tables = Vec::new();
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(sub) = table.get(section).and_then(toml::Value::as_table) {
            tables.push(sub);
        }
    }
    if let Some(targets) = table.get("target").and_then(toml::Value::as_table) {
        for cfg in targets.values().filter_map(toml::Value::as_table) {
            for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(sub) = cfg.get(section).and_then(toml::Value::as_table) {
                    tables.push(sub);
                }
            }
        }
    }
    tables
}

fn cargo_network_deps(manifest_text: &str) -> Vec<String> {
    let data: toml::Table = manifest_text.parse().expect("valid Cargo.toml");
    let mut hits = BTreeSet::new();
    for table in cargo_dep_tables(&data) {
        for (dep_key, spec) in table {
            let pkg_name = spec
                .as_table()
                .and_then(|t| t.get("package"))
                .and_then(toml::Value::as_str)
                .unwrap_or(dep_key.as_str());
            if NETWORK_CRATES.contains(&dep_key.as_str()) {
                hits.insert(dep_key.clone());
            }
            if NETWORK_CRATES.contains(&pkg_name) {
                hits.insert(pkg_name.to_owned());
            }
        }
    }
    hits.into_iter().collect()
}

fn cargo_lock_network_deps(lock_text: &str) -> Vec<String> {
    let data: toml::Table = lock_text.parse().expect("valid Cargo.lock");
    let mut hits = BTreeSet::new();
    if let Some(pkgs) = data.get("package").and_then(toml::Value::as_array) {
        for pkg in pkgs.iter().filter_map(toml::Value::as_table) {
            if let Some(name) = pkg.get("name").and_then(toml::Value::as_str)
                && NETWORK_CRATES.contains(&name)
            {
                hits.insert(name.to_owned());
            }
        }
    }
    hits.into_iter().collect()
}

fn resolve_lexically(base: &Path, rel: &str) -> PathBuf {
    let base_canon = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let joined = base_canon.join(rel);
    if let Ok(canon) = joined.canonicalize() {
        return canon;
    }
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn cargo_sibling_path_deps(
    manifest_text: &str,
    manifest_dir: &Path,
    owner: &str,
    components: &BTreeMap<String, PathBuf>,
) -> Vec<String> {
    let data: toml::Table = manifest_text.parse().expect("valid Cargo.toml");
    let resolved: Vec<(&str, PathBuf)> = components
        .iter()
        .map(|(k, p)| (k.as_str(), p.canonicalize().unwrap_or_else(|_| p.clone())))
        .collect();
    let mut violations = BTreeSet::new();
    for table in cargo_dep_tables(&data) {
        for (dep_key, spec) in table {
            let Some(rel) = spec
                .as_table()
                .and_then(|t| t.get("path"))
                .and_then(toml::Value::as_str)
            else {
                continue;
            };
            let target = resolve_lexically(manifest_dir, rel);
            for &(comp_rel, ref comp_path) in &resolved {
                if comp_rel != owner && (target == *comp_path || target.starts_with(comp_path)) {
                    violations.insert(format!("{dep_key} -> {comp_rel}"));
                }
            }
        }
    }
    violations.into_iter().collect()
}

fn normalise_executable(raw: &str) -> String {
    let base = raw.trim().replace('\\', "/");
    let last = base.rsplit('/').next().unwrap_or("").to_lowercase();
    last.strip_suffix(".exe").unwrap_or(&last).to_owned()
}

fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

fn try_rust_raw_string(src: &str, i: usize) -> Option<(usize, String)> {
    let bytes = src.as_bytes();
    let prev_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
    if prev_ident {
        return None;
    }
    let raw_start = match (bytes[i], bytes.get(i + 1).copied()) {
        (b'b' | b'c', Some(b'r')) => i + 1,
        (b'r', _) => i,
        _ => return None,
    };
    let mut j = raw_start + 1;
    while j < bytes.len() && bytes[j] == b'#' {
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    let close = format!("\"{}", "#".repeat(j - raw_start - 1));
    match src[j + 1..].find(&close) {
        Some(rel) => Some((j + 1 + rel + close.len(), src[j + 1..j + 1 + rel].to_owned())),
        None => Some((bytes.len(), src[j + 1..].to_owned())),
    }
}

fn scan_rust_normal_string(src: &str, start: usize) -> (usize, String) {
    let mut out = String::new();
    let mut chars = src[start + 1..].char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, escaped)) = chars.next() {
                out.push(escaped);
            }
        } else if ch == '"' {
            return (start + 1 + offset + 1, out);
        } else {
            out.push(ch);
        }
    }
    (src.len(), out)
}

fn skip_rust_char_literal(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes[i] != b'\'' || i + 2 >= bytes.len() {
        return None;
    }
    let nxt = bytes[i + 1];
    if nxt == b'\\' && bytes.get(i + 3) == Some(&b'\'') {
        Some(4)
    } else if nxt != b'\\' && bytes[i + 2] == b'\'' {
        Some(3)
    } else {
        None
    }
}

fn rust_normal_string_start(bytes: &[u8], i: usize) -> Option<usize> {
    let ch = bytes[i];
    let nxt = bytes.get(i + 1).copied();
    let prev_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
    if !prev_ident && matches!(ch, b'b' | b'c') && nxt == Some(b'"') {
        Some(i + 1)
    } else if ch == b'"' {
        Some(i)
    } else {
        None
    }
}

fn scan_rust_source(src: &str) -> (String, Vec<String>) {
    let bytes = src.as_bytes();
    let mut code = String::with_capacity(src.len());
    let mut literals = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let (ch, nxt) = (bytes[i], bytes.get(i + 1).copied());
        if ch == b'/' && nxt == Some(b'/') {
            i = src[i + 2..].find('\n').map_or(bytes.len(), |p| i + 2 + p + 1);
            code.push('\n');
        } else if ch == b'/' && nxt == Some(b'*') {
            i = skip_block_comment(bytes, i + 2);
            code.push(' ');
        } else if let Some(step) = skip_rust_char_literal(bytes, i) {
            code.push_str("''");
            i += step;
        } else if let Some((end, lit)) = try_rust_raw_string(src, i) {
            literals.push(lit);
            code.push_str(&format!("\"__LIT_{}__\"", literals.len() - 1));
            i = end;
        } else if let Some(start) = rust_normal_string_start(bytes, i) {
            let (end, lit) = scan_rust_normal_string(src, start);
            literals.push(lit);
            code.push_str(&format!("\"__LIT_{}__\"", literals.len() - 1));
            i = end;
        } else {
            let c = src[i..].chars().next().expect("char");
            code.push(c);
            i += c.len_utf8();
        }
    }
    (code, literals)
}

fn rust_network_violations(src: &str) -> Vec<String> {
    let (code, literals) = scan_rust_source(src);
    let mut hits = BTreeSet::new();
    let net_re = Regex::new(r"\b(?:(?:std|core)\s*::\s*net|TcpStream|TcpListener|UdpSocket)\b").expect("re");
    let nested_re = Regex::new(r"(?s)\buse\s+(?:std|core)\s*::\s*\{[^}]*\bnet\b").expect("re");
    let alias_re = Regex::new(
        r"(?s)\buse\s+std\s*::\s*process\s*::\s*(?:Command|\{[^}]*\bCommand)\s+as\s+([A-Za-z_][A-Za-z0-9_]*)\b",
    )
    .expect("re");
    for m in net_re.find_iter(&code) {
        hits.insert(m.as_str().split_whitespace().collect::<String>());
    }
    if nested_re.is_match(&code) {
        hits.insert("std::net".to_owned());
    }
    let mut cmd_names = BTreeSet::from(["Command".to_owned()]);
    for cap in alias_re.captures_iter(&code) {
        cmd_names.insert(cap[1].to_owned());
    }
    let pat = cmd_names.into_iter().collect::<Vec<_>>().join("|");
    let cmd_re = Regex::new(&format!(r#"\b(?:{pat})\s*::\s*new\s*\(\s*"__LIT_(\d+)__"\s*\)"#)).expect("re");
    for cap in cmd_re.captures_iter(&code) {
        let idx: usize = cap[1].parse().expect("idx");
        let exe = normalise_executable(&literals[idx]);
        if NETWORK_EXECUTABLES.contains(&exe.as_str()) {
            hits.insert(format!("exec:{exe}"));
        }
    }
    hits.into_iter().collect()
}

const SUBPROCESS_CALLS: &[&str] = &["run", "Popen", "call", "check_call", "check_output"];

fn consume_py_string(src: &str, start: usize, quote: char, triple: bool) -> (usize, String) {
    let delim = if triple { 3 } else { 1 };
    let mut chars = src[start + delim..].char_indices().peekable();
    let mut buf = String::new();
    while let Some((off, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, esc)) = chars.next() {
                buf.push(esc);
            }
        } else if triple && ch == quote {
            let tail = &src[start + delim + off..];
            if tail.starts_with(&quote.to_string().repeat(3)) {
                return (start + delim + off + 3, buf);
            }
            buf.push(ch);
        } else if !triple && ch == quote {
            return (start + delim + off + 1, buf);
        } else {
            buf.push(ch);
        }
    }
    (src.len(), buf)
}

fn scan_python_strings(src: &str) -> (String, Vec<String>) {
    let bytes = src.as_bytes();
    let mut code = String::with_capacity(src.len());
    let mut lits = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            i = src[i..].find('\n').map_or(bytes.len(), |p| i + p);
            continue;
        }
        if matches!(bytes[i], b'\'' | b'"') {
            let q = bytes[i] as char;
            let triple = i + 2 < bytes.len() && bytes[i + 1] == bytes[i] && bytes[i + 2] == bytes[i];
            let (end, buf) = consume_py_string(src, i, q, triple);
            lits.push(buf);
            code.push_str(&format!("\"__PY_{}__\"", lits.len() - 1));
            i = end;
            continue;
        }
        let c = src[i..].chars().next().expect("valid utf-8 char");
        code.push(c);
        i += c.len_utf8();
    }
    (code, lits)
}

fn logical_python_statements(code: &str) -> Vec<String> {
    let mut stmts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for raw_line in code.lines() {
        let trimmed = raw_line.trim_end();
        let line_cont = trimmed.ends_with('\\');
        let piece = if line_cont {
            &trimmed[..trimmed.len() - 1]
        } else {
            trimmed
        };
        if !current.is_empty() {
            current.push(' ');
        }
        for ch in piece.chars() {
            match ch {
                '(' | '[' | '{' => {
                    depth += 1;
                    current.push(ch);
                }
                ')' | ']' | '}' => {
                    depth = depth.saturating_sub(1);
                    current.push(ch);
                }
                ';' if depth == 0 => {
                    let s = current.trim();
                    if !s.is_empty() {
                        stmts.push(s.to_owned());
                    }
                    current.clear();
                }
                _ => current.push(ch),
            }
        }
        if depth == 0 && !line_cont {
            let s = current.trim();
            if !s.is_empty() {
                stmts.push(s.to_owned());
            }
            current.clear();
        }
    }
    let tail = current.trim();
    if !tail.is_empty() {
        stmts.push(tail.to_owned());
    }
    stmts
}

fn split_from_import(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("from ")?;
    rest.split_once(" import ").or_else(|| rest.split_once(" import("))
}

fn parse_py_import_line(
    line: &str,
    imported: &mut BTreeSet<String>,
    importlib_aliases: &mut BTreeSet<String>,
    import_mod_aliases: &mut BTreeSet<String>,
) {
    if let Some(rest) = line.strip_prefix("import ") {
        for part in rest.split(',') {
            let mut tokens = part.split_whitespace();
            let Some(name) = tokens.next() else { continue };
            imported.insert(name.to_owned());
            imported.insert(name.split('.').next().unwrap_or(name).to_owned());
            if name == "importlib"
                && tokens.next() == Some("as")
                && let Some(alias) = tokens.next()
            {
                importlib_aliases.insert(alias.to_owned());
            }
        }
    } else if let Some((module, names)) = split_from_import(line) {
        let module = module.trim();
        if module.starts_with('.') || module.is_empty() {
            return;
        }
        imported.insert(module.to_owned());
        imported.insert(module.split('.').next().unwrap_or(module).to_owned());
        for part in names.trim().trim_matches(|c| c == '(' || c == ')').split(',') {
            let mut tokens = part.split_whitespace();
            let Some(name) = tokens.next() else { continue };
            imported.insert(format!("{module}.{name}"));
            if module == "importlib" && name == "import_module" {
                let alias = if tokens.next() == Some("as") {
                    tokens.next().unwrap_or(name)
                } else {
                    name
                };
                import_mod_aliases.insert(alias.to_owned());
            }
        }
    }
}

fn python_forbidden_imports(src: &str, forbidden: &[&str]) -> Vec<String> {
    let (code, lits) = scan_python_strings(src);
    let mut imported = BTreeSet::new();
    let mut importlib_aliases = BTreeSet::from(["importlib".to_owned()]);
    let mut import_mod_aliases = BTreeSet::new();
    for stmt in logical_python_statements(&code) {
        parse_py_import_line(&stmt, &mut imported, &mut importlib_aliases, &mut import_mod_aliases);
    }
    let dyn_re =
        Regex::new(r#"\b([A-Za-z_][A-Za-z0-9_.]*)\s*\(\s*"__PY_(\d+)__""#).expect("valid dynamic import regex");
    for cap in dyn_re.captures_iter(&code) {
        let callee = &cap[1];
        let is_dyn = callee == "__import__"
            || import_mod_aliases.contains(callee)
            || callee
                .strip_suffix(".import_module")
                .is_some_and(|prefix| importlib_aliases.contains(prefix));
        if is_dyn {
            let target = &lits[cap[2].parse::<usize>().expect("literal index")];
            imported.insert(target.clone());
            imported.insert(target.split('.').next().unwrap_or(target).to_owned());
        }
    }
    let mut hits = BTreeSet::new();
    for m in &imported {
        for &bad in forbidden {
            if m == bad || m.starts_with(&format!("{bad}.")) {
                hits.insert(bad.to_owned());
            }
        }
    }
    hits.into_iter().collect()
}

fn collect_exec_aliases(code: &str) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut sp = BTreeSet::from(["subprocess".to_owned()]);
    let mut os_mod = BTreeSet::from(["os".to_owned()]);
    let mut direct = BTreeSet::new();
    for stmt in logical_python_statements(code) {
        if let Some(rest) = stmt.strip_prefix("import ") {
            for part in rest.split(',') {
                let mut t = part.split_whitespace();
                match (t.next(), t.next(), t.next()) {
                    (Some("subprocess"), Some("as"), Some(a)) => {
                        sp.insert(a.to_owned());
                    }
                    (Some("os"), Some("as"), Some(a)) => {
                        os_mod.insert(a.to_owned());
                    }
                    _ => {}
                }
            }
        } else if let Some((module, names)) = split_from_import(&stmt) {
            for part in names.trim().trim_matches(|c| c == '(' || c == ')').split(',') {
                let mut t = part.split_whitespace();
                let Some(name) = t.next() else { continue };
                let alias = if t.next() == Some("as") {
                    t.next().unwrap_or(name)
                } else {
                    name
                };
                if (module.trim() == "subprocess" && SUBPROCESS_CALLS.contains(&name))
                    || (module.trim() == "os" && matches!(name, "system" | "popen"))
                {
                    direct.insert(alias.to_owned());
                }
            }
        }
    }
    (sp, os_mod, direct)
}

fn extract_call_args(code: &str, open_paren: usize) -> Option<&str> {
    let mut depth = 0usize;
    for (off, ch) in code[open_paren..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&code[open_paren + 1..open_paren + off]);
                }
            }
            _ => {}
        }
    }
    None
}

fn check_py_exec_arg(raw: &str, hits: &mut BTreeSet<String>) {
    if let Some(first) = raw.split_whitespace().next() {
        let exe = normalise_executable(first.trim_matches(|c| c == '"' || c == '\''));
        if NETWORK_EXECUTABLES.contains(&exe.as_str()) {
            hits.insert(format!("exec:{exe}"));
        }
    }
}

fn python_network_exec_violations(src: &str) -> Vec<String> {
    let (code, lits) = scan_python_strings(src);
    let (sp, os_mod, direct) = collect_exec_aliases(&code);
    let call_re = Regex::new(r"\b([A-Za-z_][A-Za-z0-9_.]*)\s*\(").expect("valid call regex");
    let first_lit_re = Regex::new(r#"^\s*[\[\(]?\s*"__PY_(\d+)__""#).expect("valid pos arg regex");
    let kw_lit_re = Regex::new(r#"\b(?:args|command|cmd)\s*=\s*[\[\(]?\s*"__PY_(\d+)__""#).expect("valid kw arg regex");
    let mut hits = BTreeSet::new();
    for cap in call_re.captures_iter(&code) {
        let callee = &cap[1];
        let is_exec = direct.contains(callee)
            || callee.split_once('.').is_some_and(|(base, attr)| {
                (sp.contains(base) && SUBPROCESS_CALLS.contains(&attr))
                    || (os_mod.contains(base) && matches!(attr, "system" | "popen"))
            });
        let Some(m) = cap.get(0) else { continue };
        if is_exec && let Some(args) = extract_call_args(&code, m.end() - 1) {
            if let Some(pos) = first_lit_re.captures(args) {
                let idx = pos[1].parse::<usize>().expect("literal index");
                check_py_exec_arg(&lits[idx], &mut hits);
            }
            for kw in kw_lit_re.captures_iter(args) {
                let idx = kw[1].parse::<usize>().expect("literal index");
                check_py_exec_arg(&lits[idx], &mut hits);
            }
        }
    }
    hits.into_iter().collect()
}

fn validate_root_virtual_workspace(pyproject_text: &str) -> Vec<String> {
    let data: toml::Table = pyproject_text.parse().expect("valid pyproject.toml");
    let mut errors = Vec::new();
    if data.contains_key("project") {
        errors.push("root pyproject.toml must not declare [project]".to_owned());
    }
    if data.contains_key("build-system") {
        errors.push("root pyproject.toml must not declare [build-system]".to_owned());
    }
    let has_ws = data
        .get("tool")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("uv"))
        .and_then(toml::Value::as_table)
        .and_then(|u| u.get("workspace"))
        .and_then(toml::Value::as_table)
        .is_some();
    if !has_ws {
        errors.push("root pyproject.toml must declare [tool.uv.workspace]".to_owned());
    }
    errors
}

fn nested_workflow_violations(paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for rel in paths {
        if !COMPONENT_PARENTS.iter().any(|p| rel.starts_with(&format!("{p}/"))) {
            continue;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        if parts[1..].contains(&".github") || parts.last() == Some(&"release.yml") {
            out.push(rel.clone());
        }
    }
    out.sort();
    out
}

#[test]
fn offline_components_have_no_network_dependencies_or_imports() {
    let components = component_roots();
    assert!(components.len() >= 8);
    let exporter = read(&components["packages/xero-trial-balance-export"].join("Cargo.toml"));
    assert!(!cargo_network_deps(&exporter).is_empty());
    for (comp_rel, comp_dir) in &components {
        if ALLOWED_NETWORK.contains(&comp_rel.as_str()) {
            continue;
        }
        if comp_dir.join("Cargo.toml").is_file() {
            assert_eq!(
                cargo_network_deps(&read(&comp_dir.join("Cargo.toml"))),
                Vec::<String>::new(),
                "{comp_rel}"
            );
        }
        if comp_dir.join("Cargo.lock").is_file() {
            assert_eq!(
                cargo_lock_network_deps(&read(&comp_dir.join("Cargo.lock"))),
                Vec::<String>::new(),
                "{comp_rel}"
            );
        }
    }
    for rel in tracked_files() {
        if !COMPONENT_PARENTS.iter().any(|p| rel.starts_with(&format!("{p}/")))
            || SKIP_SEGMENTS.iter().any(|s| rel.contains(s))
        {
            continue;
        }
        let comp_rel: String = rel.split('/').take(2).collect::<Vec<_>>().join("/");
        if ALLOWED_NETWORK.contains(&comp_rel.as_str()) {
            continue;
        }
        if rel.ends_with(".py") {
            let src = read(&root().join(&rel));
            assert_eq!(
                python_forbidden_imports(&src, PYTHON_NETWORK_MODULES),
                Vec::<String>::new(),
                "{rel}"
            );
            assert_eq!(python_network_exec_violations(&src), Vec::<String>::new(), "{rel}");
        } else if rel.ends_with(".rs") {
            assert_eq!(
                rust_network_violations(&read(&root().join(&rel))),
                Vec::<String>::new(),
                "{rel}"
            );
        }
    }
}

#[test]
fn components_do_not_depend_on_siblings() {
    let components = component_roots();
    for (comp_rel, comp_dir) in &components {
        let manifest = comp_dir.join("Cargo.toml");
        if manifest.is_file() {
            assert_eq!(
                cargo_sibling_path_deps(&read(&manifest), comp_dir, comp_rel, &components),
                Vec::<String>::new(),
                "{comp_rel}"
            );
        }
    }
    for rel in tracked_files() {
        if !rel.ends_with(".py")
            || !COMPONENT_PARENTS.iter().any(|p| rel.starts_with(&format!("{p}/")))
            || rel.contains("/tests/")
            || rel.contains("/differential/")
        {
            continue;
        }
        let own = rel.split('/').nth(1).unwrap_or("").replace('-', "_");
        let forbidden: Vec<&str> = SIBLING_PYTHON_PACKAGES.iter().copied().filter(|&p| p != own).collect();
        assert_eq!(
            python_forbidden_imports(&read(&root().join(&rel)), &forbidden),
            Vec::<String>::new(),
            "{rel}"
        );
    }
}

#[test]
fn root_pyproject_and_nested_workflows() {
    assert_eq!(
        validate_root_virtual_workspace(&read(&root().join("pyproject.toml"))),
        Vec::<String>::new()
    );
    assert_eq!(nested_workflow_violations(&tracked_files()), Vec::<String>::new());
}

#[test]
fn controls_cargo_and_rust_network_checks() {
    assert_eq!(
        cargo_network_deps("[dependencies]\nclient = { package = \"reqwest\", version = \"0.12\" }\n"),
        vec!["reqwest"]
    );
    assert_eq!(
        cargo_network_deps("[target.\"cfg(windows)\".dependencies]\nureq = \"3\"\n"),
        vec!["ureq"]
    );
    assert_eq!(
        cargo_network_deps("[dependencies]\nnyquest = \"0.4\"\n"),
        vec!["nyquest"]
    );
    assert!(cargo_network_deps("[dependencies]\nserde = \"1\"\n").is_empty());
    let bad_rust = "use std::{fs, net::TcpStream};\nuse core::net::SocketAddr;\nuse std::process::Command as Cmd;\nfn f() { let _ = std::process::Command::new(\"curl.exe\"); let _ = Cmd::new(r#\"wget\"#); }\n";
    let good_rust = "// std::net\n/* outer /* nested */ core::net */\nlet q = '\"';\nlet s = \"std::net::TcpStream Command::new(\\\"curl\\\")\";\nlet r = r#\"core::net::UdpSocket Command::new(\"wget\")\"#;\nlet _ = std::process::Command::new(\"git\");\n";
    assert_eq!(
        rust_network_violations(bad_rust),
        vec!["TcpStream", "core::net", "exec:curl", "exec:wget", "std::net"]
    );
    assert!(rust_network_violations(good_rust).is_empty());
    assert_eq!(
        cargo_lock_network_deps("[[package]]\nname = \"hyper\"\nversion = \"1.0.0\"\n"),
        vec!["hyper"]
    );
    assert!(cargo_lock_network_deps("[[package]]\nname = \"serde\"\nversion = \"1.0.0\"\n").is_empty());
    let components = component_roots();
    let owner = "packages/review-ready-gate";
    assert_eq!(
        cargo_sibling_path_deps(
            "[dependencies]\nexp = { path = \"../xero-trial-balance-export\" }\n",
            &components[owner],
            owner,
            &components
        ),
        vec!["exp -> packages/xero-trial-balance-export"]
    );
    assert!(
        cargo_sibling_path_deps(
            "[dependencies]\nhelper = { path = \"subcrate\" }\n",
            &components[owner],
            owner,
            &components
        )
        .is_empty()
    );
}

#[test]
fn controls_python_workspace_and_nested_workflows() {
    let bad_py = concat!(
        "import importlib\n",
        "import os as o\n",
        "import subprocess as sp\n",
        "from subprocess import (\n    run as sp_run,\n)\n",
        "from os import popen\n",
        "from urllib import (\n    request,\n)\n",
        "x = '\\é'; import http.client\n",
        "m1 = __import__('httpx')\n",
        "m2 = importlib.import_module('socket')\n",
        "sp.run(['curl', 'https://example.invalid'])\n",
        "sp_run(shell=True, args=['/usr/bin/wget', 'https://example.invalid'])\n",
        "sp.Popen(args='ftp example.invalid')\n",
        "o.system(command='nc example.invalid 80')\n",
        "popen('ssh host')\n",
    );
    let good_py = concat!(
        "import subprocess\n",
        "from urllib.parse import urlsplit\n",
        "import decimal\n",
        "subprocess.run(['git', 'status'])\n",
        "subprocess.run(args=['git', 'diff'])\n",
    );
    assert_eq!(
        python_forbidden_imports(bad_py, PYTHON_NETWORK_MODULES),
        vec!["http.client", "httpx", "socket", "urllib.request"]
    );
    assert!(python_forbidden_imports(good_py, PYTHON_NETWORK_MODULES).is_empty());
    assert_eq!(
        python_network_exec_violations(bad_py),
        vec!["exec:curl", "exec:ftp", "exec:nc", "exec:ssh", "exec:wget"]
    );
    assert!(python_network_exec_violations(good_py).is_empty());
}

#[test]
fn controls_workspace_and_nested_workflows() {
    assert_eq!(
        validate_root_virtual_workspace("[project]\nname = \"root\"\n[build-system]\nrequires = []\n").len(),
        3
    );
    assert_eq!(
        validate_root_virtual_workspace("[tool.uv]\nworkspace = \"invalid\"\n").len(),
        1
    );
    assert!(validate_root_virtual_workspace("[tool.uv.workspace]\nmembers = []\n").is_empty());
    let sample: Vec<String> = [
        ".github/workflows/ci.yml",
        "packages/evatt/.github/workflows/ci.yml",
        "packages/evatt/release.yml",
        "packages/evatt/src/main.rs",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(
        nested_workflow_violations(&sample),
        vec!["packages/evatt/.github/workflows/ci.yml", "packages/evatt/release.yml"]
    );
}
