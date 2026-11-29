// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Reversible identifier placeholders at the agent tool seam:
//! - `post-tool` masks check-digit-valid identifiers into an owner-only session map;
//! - `pre-tool` restores placeholders in tool arguments and refuses unmapped ones.
use crate::{
    files, oserror,
    patterns::{self, Result},
    pyjson::{self, Json},
    pypath, pytext,
};
use fancy_regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::LazyLock,
};

#[cfg(test)]
mod tests;

const HOOK_KINDS: [&str; 4] = ["tfn", "abn", "acn", "medicare"];

static HOOK_PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    fancy_regex::RegexBuilder::new(
        r"(?<![A-Za-z0-9_])HOOK_[0-9A-F]{8}_(?:TFN|ABN|ACN|MEDICARE)_[0-9]{2,}(?![A-Za-z0-9_])",
    )
    .backtrack_limit(patterns::BACKTRACK_LIMIT)
    .build()
    .expect("valid hook placeholder regex")
});

/// `HOOK_` keeps these apart from `redact`'s per-document `TFN_01`, so a redacted
/// document read through the hook can never have its placeholders restored. The
/// map's generation keeps them apart from an earlier map's: after a map is lost or
/// deleted, a placeholder still in the model's context is unmapped, not restored to
/// whichever identifier the new map numbered the same.
fn placeholder_prefix(generation: &str, kind: &str) -> String {
    format!("HOOK_{generation}_{}_", kind.to_ascii_uppercase())
}

fn fresh_generation() -> String {
    use std::hash::{BuildHasher, RandomState};
    format!(
        "{:08X}",
        RandomState::new().hash_one(std::time::SystemTime::now()) & 0xFFFF_FFFF
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntry {
    pub kind: String,
    pub normalised: String,
    pub placeholder: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMap {
    pub generation: String,
    pub entries: Vec<SessionEntry>,
}

impl Default for SessionMap {
    fn default() -> Self {
        Self {
            generation: fresh_generation(),
            entries: Vec::new(),
        }
    }
}

impl SessionMap {
    fn find_by_key(&self, kind: &str, normalised: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.kind == kind && e.normalised == normalised)
            .map(|e| e.placeholder.as_str())
    }

    fn assign(&mut self, kind: &str, normalised: String, raw_value: &str) -> String {
        if let Some(existing) = self.find_by_key(kind, &normalised) {
            return existing.to_owned();
        }
        let prefix = placeholder_prefix(&self.generation, kind);
        let next = self
            .entries
            .iter()
            .filter(|e| e.kind == kind)
            .filter_map(|e| e.placeholder.strip_prefix(&prefix))
            .filter_map(|n| n.parse::<usize>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let placeholder = format!("{prefix}{next:02}");
        self.entries.push(SessionEntry {
            kind: kind.to_owned(),
            normalised,
            placeholder: placeholder.clone(),
            value: raw_value.to_owned(),
        });
        placeholder
    }

    fn by_placeholder(&self) -> BTreeMap<&str, &str> {
        self.entries
            .iter()
            .map(|e| (e.placeholder.as_str(), e.value.as_str()))
            .collect()
    }

    fn to_json(&self) -> Json {
        let entries = self
            .entries
            .iter()
            .map(|e| {
                Json::object([
                    ("kind", Json::str(&e.kind)),
                    ("normalised", Json::str(&e.normalised)),
                    ("placeholder", Json::str(&e.placeholder)),
                    ("value", Json::str(&e.value)),
                ])
            })
            .collect();
        Json::object([
            ("schema_version", Json::int(1)),
            ("generation", Json::str(&self.generation)),
            ("entries", Json::Array(entries)),
        ])
    }
}

/// Checks the opened handle, not the path, so a swap between check and open is caught.
/// One link means no hard-linked alias, such as an `--out` path, can truncate the map.
fn check_owner_only(file: &fs::File) -> Result<()> {
    if !files::one_link_open(file)? {
        return Err("session map must be a regular file with one link, not a symlink, hard link or directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata().map_err(|e| e.to_string())?.permissions().mode() & 0o077 != 0 {
            return Err("session map permissions must be owner-only (0600)".into());
        }
    }
    Ok(())
}

fn parse_entry(entry: &Json, generation: &str) -> Result<SessionEntry> {
    let field = |key: &str| {
        entry
            .get(key)
            .and_then(Json::as_pystr)
            .and_then(|s| s.to_utf8())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("session map entry missing valid {key}"))
    };
    let kind = field("kind")?;
    let normalised = field("normalised")?;
    let placeholder = field("placeholder")?;
    let value = field("value")?;
    if !HOOK_KINDS.contains(&kind.as_str())
        || !placeholder.starts_with(&placeholder_prefix(generation, &kind))
        || normalise_identifier(&kind, &value) != normalised
    {
        return Err("session map entry has unsupported kind, placeholder or key".into());
    }
    Ok(SessionEntry {
        kind,
        normalised,
        placeholder,
        value,
    })
}

/// Opens the session map and locks it until the file is dropped: exclusively to
/// assign placeholders, shared to read them. Parallel tool calls therefore never
/// hand one placeholder to 2 identifiers or lose an entry between load and save.
pub fn open_session_map(path: &Path, create: bool) -> Result<(fs::File, SessionMap)> {
    files::ignored(path, "the hook session map")?;
    let io = |e: std::io::Error| oserror::file_error(&e, &files::text(path));
    if fs::symlink_metadata(path).is_err() {
        if !create {
            return Err(format!("session map does not exist: {}", files::text(path)));
        }
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        files::mkdir(parent.unwrap_or(Path::new(".")))?;
    }
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = options.open(path).map_err(io)?;
    check_owner_only(&file)?;
    let locked = if create { file.lock() } else { file.lock_shared() };
    locked.map_err(io)?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(io)?;
    if text.is_empty() {
        return Ok((file, SessionMap::default()));
    }
    Ok((file, parse_session_map(&text)?))
}

/// Accepts only the hook's own encoding of a map with no repeated placeholder or
/// identifier, so a rewrite cut short cannot load as a different map.
fn parse_session_map(text: &str) -> Result<SessionMap> {
    let doc = pyjson::loads_plain(text).map_err(|_| "session map is not valid JSON".to_owned())?;
    if !matches!(doc.get("schema_version"), Some(Json::Int(n)) if n == &num_bigint::BigInt::from(1)) {
        return Err("session map schema_version must be 1".into());
    }
    let Some(Json::Array(items)) = doc.get("entries") else {
        return Err("session map entries must be a list".into());
    };
    let generation = doc
        .get("generation")
        .and_then(Json::as_pystr)
        .and_then(|s| s.to_utf8())
        .filter(|g| g.len() == 8 && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')))
        .ok_or("session map generation must be 8 uppercase hex digits")?;
    let entries = items
        .iter()
        .map(|item| parse_entry(item, &generation))
        .collect::<Result<Vec<_>>>()?;
    let (mut placeholders, mut keys) = (BTreeSet::new(), BTreeSet::new());
    if !entries
        .iter()
        .all(|e| placeholders.insert(&e.placeholder) && keys.insert((&e.kind, &e.normalised)))
    {
        return Err("session map repeats a placeholder or an identifier".into());
    }
    let map = SessionMap { generation, entries };
    if encode(&map) != text {
        return Err("session map is not in the form the hook writes; delete it and re-read the sources".into());
    }
    Ok(map)
}

fn encode(map: &SessionMap) -> String {
    pyjson::pretty_ordered(&map.to_json()) + "\n"
}

/// Rewrites the map in place under the caller's lock. Entries are only ever added
/// and only the hook's own encoding loads, so a write cut short leaves the old map,
/// before the masked output exists, or text both modes refuse; never a map that
/// reissues a placeholder or restores the wrong value.
fn write_session_map(file: &mut fs::File, map: &SessionMap, path: &Path) -> Result<()> {
    let encoded = encode(map);
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(encoded.as_bytes()))
        .and_then(|()| file.set_len(encoded.len() as u64))
        .and_then(|()| file.sync_all())
        .map_err(|e| oserror::file_error(&e, &files::text(path)))
}

fn token_delimiter(ch: char) -> bool {
    pytext::is_space(ch as u32)
        || matches!(
            ch,
            '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '`' | '|' | '='
        )
}

fn has_file_extension(token: &str) -> bool {
    let trimmed = token.trim_end_matches(['.', ':', '!', '?']);
    let Some((stem, ext)) = trimmed.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && (1..=6).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        && ext.bytes().any(|b| b.is_ascii_alphabetic())
}

fn is_path_or_filename_exempt(text: &str, start: usize, end: usize) -> bool {
    let left = text[..start]
        .char_indices()
        .rev()
        .find(|&(_, ch)| token_delimiter(ch))
        .map_or(0, |(idx, ch)| idx + ch.len_utf8());
    let right = text[end..]
        .char_indices()
        .find(|&(_, ch)| token_delimiter(ch))
        .map_or(text.len(), |(idx, _)| end + idx);
    let prefix = &text[left..start];
    let suffix = &text[end..right];
    let token = &text[left..right];
    // An email address's domain is not a file extension.
    prefix.contains(['/', '\\']) || suffix.contains(['/', '\\']) || (!token.contains('@') && has_file_extension(token))
}

fn normalise_identifier(kind: &str, value: &str) -> String {
    let digits = patterns::digits(value);
    if kind == "medicare" {
        digits.chars().take(10).collect()
    } else {
        digits
    }
}

pub fn mask_tool_result(text: &str, map: &mut SessionMap) -> Result<String> {
    let text = pytext::nfc(text);
    let spans = patterns::structured_spans_of(&text, &HOOK_KINDS)?;
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in spans {
        let normalised = normalise_identifier(&span.kind, &span.value);
        if !patterns::valid(&span.kind, &normalised)? {
            continue;
        }
        if is_path_or_filename_exempt(&text, span.start, span.end) {
            continue;
        }
        let placeholder = map.assign(&span.kind, normalised, &span.value);
        out.push_str(&text[cursor..span.start]);
        out.push_str(&placeholder);
        cursor = span.end;
    }
    out.push_str(&text[cursor..]);
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored(String),
    Unmapped(Vec<String>),
}

pub fn restore_tool_arguments(text: &str, map: &SessionMap) -> Result<RestoreOutcome> {
    let lookup = map.by_placeholder();
    let mut missing = BTreeSet::new();
    let mut matches_found = Vec::new();
    for item in HOOK_PLACEHOLDER.find_iter(text) {
        let matched = item.map_err(patterns::runtime)?;
        let token = matched.as_str();
        if !lookup.contains_key(token) {
            missing.insert(token.to_owned());
        }
        matches_found.push((matched.start(), matched.end(), token));
    }
    if !missing.is_empty() {
        return Ok(RestoreOutcome::Unmapped(missing.into_iter().collect()));
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, token) in matches_found {
        out.push_str(&text[cursor..start]);
        out.push_str(lookup[token]);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    Ok(RestoreOutcome::Restored(out))
}

fn read_input(path: Option<&Path>, mut reader: impl std::io::Read) -> Result<(String, &'static str)> {
    match path {
        Some(path) => files::read(path),
        None => {
            let mut text = String::new();
            reader
                .read_to_string(&mut text)
                .map_err(|e| format!("cannot read hook input: {e}"))?;
            Ok((text.replace("\r\n", "\n"), "\n"))
        }
    }
}

fn write_output(path: Option<&Path>, text: &str, ending: &str, stdout: &mut dyn Write) -> Result<()> {
    match path {
        Some(path) => files::write(path, text, ending),
        None => write!(stdout, "{text}").map_err(|e| format!("cannot write hook output: {e}")),
    }
}

fn dispatch_hook(
    action: &str,
    session_path: &Path,
    input_path: Option<&Path>,
    output_path: Option<&Path>,
    reader: impl std::io::Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<i32> {
    let (input, ending) = read_input(input_path, reader)?;
    if let Some(out) = output_path
        && pypath::same_path(&files::resolve(out)?, &files::resolve(session_path)?)
    {
        return Err("refusing to overwrite the hook session map with --out".into());
    }
    match action {
        "post-tool" => {
            let (mut file, mut map) = open_session_map(session_path, true)?;
            let known = map.entries.len();
            let masked = mask_tool_result(&input, &mut map)?;
            #[cfg(test)]
            if let Some(hook) = tests::BEFORE_SAVE.take() {
                hook(session_path);
            }
            if map.entries.len() > known {
                write_session_map(&mut file, &map, session_path)?;
            }
            write_output(output_path, &masked, ending, stdout)?;
            Ok(0)
        }
        "pre-tool" => {
            let (_lock, map) = open_session_map(session_path, false)?;
            match restore_tool_arguments(&input, &map)? {
                RestoreOutcome::Restored(restored) => {
                    write_output(output_path, &restored, ending, stdout)?;
                    Ok(0)
                }
                RestoreOutcome::Unmapped(missing) => {
                    let _ = writeln!(
                        stderr,
                        "refused: unmapped placeholder(s) {}; re-read the source before calling this tool",
                        missing.join(", ")
                    );
                    Ok(2)
                }
            }
        }
        _ => Err(format!("unknown hook mode: {action}")),
    }
}

pub fn run_hook_io(
    action: &str,
    session_path: &Path,
    input_path: Option<&Path>,
    output_path: Option<&Path>,
    reader: impl std::io::Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    match dispatch_hook(action, session_path, input_path, output_path, reader, stdout, stderr) {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln!(stderr, "error: {message}");
            1
        }
    }
}
