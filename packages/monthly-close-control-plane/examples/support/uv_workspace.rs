// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Minimal `pyproject.toml` uv workspace parser and pathlib-style glob matching.

use std::path::Path;

#[derive(Default)]
pub(crate) struct WorkspaceSpec {
    pub(crate) defined: bool,
    pub(crate) members: Vec<String>,
    pub(crate) exclude: Vec<String>,
}

fn consume_triple_close(chars: &[char], i: usize, q: char, out: &mut String) -> usize {
    let mut extra = 3;
    while extra < 5 && chars.get(i + extra) == Some(&q) {
        extra += 1;
    }
    out.extend(&chars[i + 1..i + extra]);
    i + extra
}

fn step_quoted_toml(
    chars: &[char],
    i: usize,
    q: char,
    triple: bool,
    out: &mut String,
) -> (usize, Option<(char, bool)>) {
    let ch = chars[i];
    out.push(ch);
    if q == '"' && ch == '\\' && i + 1 < chars.len() {
        out.push(chars[i + 1]);
        return (i + 2, Some((q, triple)));
    }
    let closes =
        ch == q && (!triple || (i + 2 < chars.len() && chars[i + 1] == q && chars[i + 2] == q));
    if !closes {
        return (i + 1, Some((q, triple)));
    }
    let next = if triple {
        consume_triple_close(chars, i, q, out)
    } else {
        i + 1
    };
    (next, None)
}

pub(crate) fn strip_toml_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut quote: Option<(char, bool)> = None;
    while i < chars.len() {
        if let Some((q, triple)) = quote {
            (i, quote) = step_quoted_toml(&chars, i, q, triple, &mut out);
            continue;
        }
        let ch = chars[i];
        if ch == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        out.push(ch);
        if ch == '"' || ch == '\'' {
            let triple = i + 2 < chars.len() && chars[i + 1] == ch && chars[i + 2] == ch;
            if triple {
                out.push(chars[i + 1]);
                out.push(chars[i + 2]);
                i += 2;
            }
            quote = Some((ch, triple));
        }
        i += 1;
    }
    out
}

fn push_toml_escape(src: &str, i: &mut usize, out: &mut String, multiline: bool) -> Option<()> {
    let esc = src[*i..].chars().next()?;
    if multiline && matches!(esc, ' ' | '\t' | '\r' | '\n') {
        let mut saw_newline = false;
        while let Some(c) = src[*i..].chars().next() {
            if c == '\n' {
                saw_newline = true;
            } else if !matches!(c, ' ' | '\t' | '\r') {
                break;
            }
            *i += c.len_utf8();
        }
        return saw_newline.then_some(());
    }
    *i += esc.len_utf8();
    out.push(match esc {
        'b' => '\u{0008}',
        'f' => '\u{000C}',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '\\' => '\\',
        '"' => '"',
        other => other,
    });
    Some(())
}

fn parse_multiline_toml_string(src: &str, start: usize, q: char) -> Option<(String, usize)> {
    let mut i = start + 3;
    if src[i..].starts_with("\r\n") {
        i += 2;
    } else if src[i..].starts_with('\n') {
        i += 1;
    }
    let mut out = String::new();
    while i < src.len() {
        let ch = src[i..].chars().next()?;
        if ch == q {
            let count = src[i..].chars().take(6).take_while(|&c| c == q).count();
            if (3..=5).contains(&count) {
                for _ in 0..(count - 3) {
                    out.push(q);
                }
                return Some((out, i + count));
            }
        }
        if q == '"' && ch == '\\' {
            i += 1;
            push_toml_escape(src, &mut i, &mut out, true)?;
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

pub(crate) fn parse_toml_string(src: &str, start: usize) -> Option<(String, usize)> {
    let rest = src.get(start..)?;
    if rest.starts_with("\"\"\"") {
        return parse_multiline_toml_string(src, start, '"');
    }
    if rest.starts_with("'''") {
        return parse_multiline_toml_string(src, start, '\'');
    }
    let q = rest.bytes().next().filter(|&b| b == b'"' || b == b'\'')?;
    let mut i = start + 1;
    let mut out = String::new();
    while i < src.len() {
        let ch = src[i..].chars().next()?;
        if ch as u32 == u32::from(q) {
            return Some((out, i + 1));
        }
        if q == b'"' && ch == '\\' {
            i += 1;
            push_toml_escape(src, &mut i, &mut out, false)?;
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

fn parse_string_array(src: &str, mut pos: usize) -> Option<(Vec<String>, usize)> {
    let bytes = src.as_bytes();
    while bytes.get(pos).is_some_and(u8::is_ascii_whitespace) {
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'[') {
        return None;
    }
    pos += 1;
    let mut items = Vec::new();
    while pos < src.len() {
        while bytes
            .get(pos)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b',')
        {
            pos += 1;
        }
        if bytes.get(pos) == Some(&b']') {
            return Some((items, pos + 1));
        }
        let (value, next) = parse_toml_string(src, pos)?;
        items.push(value);
        pos = next;
    }
    None
}

fn skip_toml_value(src: &str, mut pos: usize) -> usize {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'"' | b'\'' => {
                if let Some((_, next)) = parse_toml_string(src, pos) {
                    pos = next;
                    continue;
                }
            }
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            b'\n' if depth == 0 => return pos,
            _ => {}
        }
        pos += 1;
    }
    pos
}

pub(crate) fn parse_uv_workspace(text: &str) -> WorkspaceSpec {
    let clean = strip_toml_comments(text);
    let mut spec = WorkspaceSpec::default();
    let mut section = String::new();
    let mut i = 0;
    let bytes = clean.as_bytes();
    while i < clean.len() {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        if i >= clean.len() {
            break;
        }
        if bytes[i] == b'[' {
            let Some(end) = clean[i..].find(']') else {
                break;
            };
            let raw = clean[i + 1..i + end]
                .trim()
                .trim_matches(|c| c == '[' || c == ']');
            section = raw.split('.').map(str::trim).collect::<Vec<_>>().join(".");
            spec.defined |= section == "tool.uv.workspace";
            i += end + 1;
            continue;
        }
        let Some(eq) = clean[i..].find('=') else {
            break;
        };
        i = apply_toml_kv(&clean, &section, i, eq, &mut spec);
    }
    spec
}

fn skip_inline_value(src: &str, mut pos: usize) -> usize {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'"' | b'\'' => {
                if let Some((_, next)) = parse_toml_string(src, pos) {
                    pos = next;
                    continue;
                }
            }
            b'[' | b'{' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'}' | b',' if depth == 0 => return pos,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        pos += 1;
    }
    pos
}

fn parse_inline_entry(src: &str, pos: usize, spec: &mut WorkspaceSpec) -> Option<usize> {
    let eq_rel = src[pos..].find('=')?;
    if src[pos..pos + eq_rel].contains('}') {
        return None;
    }
    let key = src[pos..pos + eq_rel].trim();
    let val_start = pos + eq_rel + 1;
    match key {
        "members" => {
            let (vals, next) = parse_string_array(src, val_start)?;
            spec.members = vals;
            Some(next)
        }
        "exclude" => {
            let (vals, next) = parse_string_array(src, val_start)?;
            spec.exclude = vals;
            Some(next)
        }
        _ => Some(skip_inline_value(src, val_start)),
    }
}

fn parse_inline_workspace(src: &str, mut pos: usize, spec: &mut WorkspaceSpec) -> Option<usize> {
    let bytes = src.as_bytes();
    while bytes.get(pos).is_some_and(u8::is_ascii_whitespace) {
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'{') {
        return None;
    }
    spec.defined = true;
    pos += 1;
    while pos < src.len() {
        while bytes
            .get(pos)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b',')
        {
            pos += 1;
        }
        if bytes.get(pos) == Some(&b'}') {
            return Some(pos + 1);
        }
        pos = parse_inline_entry(src, pos, spec)?;
    }
    None
}

fn apply_toml_kv(
    clean: &str,
    section: &str,
    start: usize,
    eq: usize,
    spec: &mut WorkspaceSpec,
) -> usize {
    let key = clean[start..start + eq]
        .trim()
        .split('.')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(".");
    let full = if section.is_empty() {
        key
    } else {
        format!("{section}.{key}")
    };
    let val_start = start + eq + 1;
    if full == "tool.uv.workspace"
        && let Some(next) = parse_inline_workspace(clean, val_start, spec)
    {
        return next;
    }
    if full == "tool.uv.workspace.members" {
        spec.defined = true;
        if let Some((vals, next)) = parse_string_array(clean, val_start) {
            spec.members = vals;
            return next;
        }
    } else if full == "tool.uv.workspace.exclude" {
        spec.defined = true;
        if let Some((vals, next)) = parse_string_array(clean, val_start) {
            spec.exclude = vals;
            return next;
        }
    }
    skip_toml_value(clean, val_start)
}

fn fold_eq(a: char, b: char, ci: bool) -> bool {
    a == b || (ci && a.to_lowercase().eq(b.to_lowercase()))
}

fn fold_char(c: char, ci: bool) -> char {
    if ci {
        c.to_lowercase().next().unwrap_or(c)
    } else {
        c
    }
}

fn match_char_class(pat: &[char], start: usize, ch: char, ci: bool) -> Option<(bool, usize)> {
    let neg = pat.get(start) == Some(&'!');
    let mut i = start + usize::from(neg);
    let mut first = true;
    let mut matched = false;
    let cf = fold_char(ch, ci);
    while i < pat.len() && (first || pat[i] != ']') {
        first = false;
        if i + 2 < pat.len() && pat[i + 1] == '-' && pat[i + 2] != ']' {
            let (lo, hi) = (fold_char(pat[i], ci), fold_char(pat[i + 2], ci));
            matched |= (lo..=hi).contains(&cf);
            i += 3;
        } else {
            matched |= fold_eq(pat[i], ch, ci);
            i += 1;
        }
    }
    (i < pat.len() && pat[i] == ']').then_some((matched ^ neg, i + 1))
}

fn step_glob_token(p: &[char], ch: char, ci: bool) -> Option<usize> {
    match *p.first()? {
        '?' => Some(1),
        '[' => match match_char_class(p, 1, ch, ci) {
            Some((ok, next)) => ok.then_some(next),
            None => (ch == '[').then_some(1),
        },
        pc if fold_eq(pc, ch, ci) => Some(1),
        _ => None,
    }
}

fn glob_match_ci(pattern: &str, text: &str, ci: bool) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut match_ti) = (0usize, 0usize, None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(step) = step_glob_token(&p[pi..], t[ti], ci) {
            pi += step;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub(crate) fn py_path_match_ci(member: &str, pattern: &str, ci: bool) -> bool {
    fn split(s: &str) -> Vec<&str> {
        s.split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect()
    }
    if pattern.is_empty() {
        return false;
    }
    let m_norm = if ci {
        member.replace('\\', "/")
    } else {
        member.to_owned()
    };
    let p_norm = if ci {
        pattern.replace('\\', "/")
    } else {
        pattern.to_owned()
    };
    let (m_anch, p_anch) = (m_norm.starts_with('/'), p_norm.starts_with('/'));
    let (m_parts, p_parts) = (split(&m_norm), split(&p_norm));
    if p_anch {
        return m_anch
            && m_parts.len() == p_parts.len()
            && m_parts
                .iter()
                .zip(p_parts.iter())
                .all(|(m, p)| glob_match_ci(p, m, ci));
    }
    if p_parts.is_empty() || m_parts.len() < p_parts.len() {
        return false;
    }
    let tail = &m_parts[m_parts.len() - p_parts.len()..];
    tail.iter()
        .zip(p_parts.iter())
        .all(|(m, p)| glob_match_ci(p, m, ci))
}

pub(crate) fn py_path_match(member: &str, pattern: &str) -> bool {
    py_path_match_ci(member, pattern, cfg!(windows))
}

pub(crate) fn posix_rel(rel: &Path) -> String {
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}
