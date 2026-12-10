// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Reversible identifier placeholders at the agent tool seam:
//! - `post-tool` masks identifiers into an owner-only session map;
//! - `pre-tool` restores placeholders in tool arguments and refuses unmapped ones.
//!
//! A found span is cut only around a `HOOK_` placeholder already in the text, so
//! every other digit it covers ends inside a placeholder. `redact`'s own
//! placeholders (`TFN_01`) get no exception: their digits are read like any
//! others, and no mask that starts in them is cut (`TFN_12 345 678 2024` masks
//! from its `1`). They stay in clear when the reader
//! joins them to no other digits (the letters and `_` before them never join),
//! and a placeholder beside an unrelated number can be masked with it
//! (`TFN_01 123456782`).
use crate::{
    files, oserror,
    patterns::{self, Result},
    pyjson::{self, Json},
    pypath, pytext, redact,
};
use fancy_regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::LazyLock,
};

mod reader;
#[cfg(test)]
mod tests;

/// The largest tool result `post-tool` reads. A larger one is refused, so the host
/// sees a failure instead of waiting on it.
pub const MAX_RESULT_BYTES: usize = 4 << 20;

/// The 4 kinds the scan finds, then `number`: a number the hook masks with no check
/// to name it, beside an identifier's label or where a list marker cuts it.
const HOOK_KINDS: [&str; 5] = ["tfn", "abn", "acn", "medicare", "number"];

/// The greedy `[0-9]{2,}` already ends where the digits do, so the pattern needs
/// no lookahead. With no lookaround, fancy_regex hands it whole to the regex
/// crate, whose matching cannot fail.
static HOOK_PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    fancy_regex::RegexBuilder::new(r"HOOK_[0-9A-F]{8}_(?:TFN|ABN|ACN|MEDICARE|NUMBER)_[0-9]{2,}")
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

/// Hands out placeholders from an index of the map built once, so a call that
/// masks n numbers takes time linear in n and the map's size.
struct Assigner<'a> {
    map: &'a mut SessionMap,
    known: HashMap<(String, String), usize>,
    next: HashMap<String, usize>,
}

impl<'a> Assigner<'a> {
    fn new(map: &'a mut SessionMap) -> Self {
        let mut known = HashMap::new();
        let mut next = HashMap::new();
        for (index, entry) in map.entries.iter().enumerate() {
            known.insert((entry.kind.clone(), entry.normalised.clone()), index);
            if entry.placeholder == entry.normalised {
                continue; // reserved by `reserve_typed`; `assign` skips it
            }
            let ordinal = entry
                .placeholder
                .strip_prefix(&placeholder_prefix(&map.generation, &entry.kind))
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            let top = next.entry(entry.kind.clone()).or_insert(0);
            *top = ordinal.max(*top);
        }
        Self { map, known, next }
    }

    fn assign(&mut self, kind: &str, normalised: String, raw_value: &str) -> String {
        let key = (kind.to_owned(), normalised);
        if let Some(&index) = self.known.get(&key) {
            return self.map.entries[index].placeholder.clone();
        }
        let prefix = placeholder_prefix(&self.map.generation, kind);
        let ordinal = self.next.entry(kind.to_owned()).or_insert(0);
        let placeholder = loop {
            *ordinal += 1;
            let placeholder = format!("{prefix}{ordinal:02}");
            if !self.known.contains_key(&(kind.to_owned(), placeholder.clone())) {
                break placeholder;
            }
        };
        self.known.insert(key.clone(), self.map.entries.len());
        self.map.entries.push(SessionEntry {
            kind: key.0,
            normalised: key.1,
            placeholder: placeholder.clone(),
            value: raw_value.to_owned(),
        });
        placeholder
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
        || (patterns::digits(&value) != normalised && value != normalised)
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
/// A map not yet made reads as empty when `create` is false, with no file to lock.
pub fn open_session_map(path: &Path, create: bool) -> Result<(Option<fs::File>, SessionMap)> {
    let exists = fs::symlink_metadata(path).is_ok();
    // git is asked before the folder is made, so a refused path leaves nothing.
    files::ignored(path, "the hook session map")?;
    if !exists && !create {
        return Ok((None, SessionMap::default()));
    }
    if !exists {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        files::mkdir(parent.unwrap_or(Path::new(".")))?;
    }
    let io = |e: std::io::Error| oserror::file_error(&e, &files::text(path));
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
        return Ok((Some(file), SessionMap::default()));
    }
    Ok((Some(file), parse_session_map(&text)?))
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
    let start = file.seek(SeekFrom::Start(0));
    #[cfg(test)]
    let start = crate::faults::check("write_session_map", path).and(start);
    start
        .and_then(|_| file.write_all(encoded.as_bytes()))
        .and_then(|()| file.set_len(encoded.len() as u64))
        .and_then(|()| file.sync_all())
        .map_err(|e| oserror::file_error(&e, &files::text(path)))
}

/// Masks, in one pass: every labelled match the scan finds, checked or not (an
/// 8-digit TFN has no published check); every identifier wrapped where a list
/// marker makes its end unclear; and whatever `reader::identifiers` reads.
/// Overlapping spans merge into one placeholder. A `HOOK_` placeholder already in
/// the text is left whole: a span crossing one keeps its digits outside it, and
/// one of this map's generation that it has not issued is reserved. A span
/// in an identifier's printed form (digits, spaces and hyphens) is keyed on its
/// digits, so its spellings share a placeholder; any other on its exact text.
pub fn mask_tool_result(text: &str, map: &mut SessionMap) -> Result<String> {
    crate::credentials::begin();
    mask_identifiers(&crate::credentials::credentials(text), map)
}

fn mask_identifiers(text: &str, map: &mut SessionMap) -> Result<String> {
    let held: Vec<_> = HOOK_PLACEHOLDER
        .find_iter(text)
        .map(|m| {
            m.map(|m| (m.start(), m.end()))
                .expect("a hook placeholder match cannot fail")
        })
        .collect();
    let (spans, ambiguous) = patterns::labelled_and_ambiguous_of(text, &HOOK_KINDS[..4])?;
    let mut found: Vec<(usize, usize, &str)> = spans.iter().map(|s| (s.start, s.end, s.kind.as_str())).collect();
    for a in &ambiguous {
        let kind = redact::checked_kind(&patterns::digits(&a.value))?.unwrap_or("number");
        found.push((a.digit_start, a.end, kind));
    }
    let mut found = outside(text, found, &held);
    found.extend(reader::identifiers(text, &held)?);
    found.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
    let mut merged: Vec<(usize, usize, &str)> = Vec::new();
    for span in found {
        match merged.last_mut() {
            Some(last) if span.0 < last.1 => {
                if span.1 > last.1 {
                    *last = (last.0, span.1, "");
                }
            }
            _ => merged.push(span),
        }
    }
    reserve_typed(text, &held, map);
    let mut assigner = Assigner::new(map);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, kind) in merged {
        let value = &text[start..end];
        let digits = patterns::digits(value);
        let kind = match kind {
            "" => redact::checked_kind(&digits)?.unwrap_or("number"),
            kind => kind,
        };
        let printed = value
            .chars()
            .all(|c| pytext::is_digit(c as u32) || c == ' ' || c == '-');
        let key = if printed { digits } else { value.to_owned() };
        out.push_str(&text[cursor..start]);
        out.push_str(&assigner.assign(kind, key, value));
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    Ok(out)
}

/// A `held` placeholder of this map's generation that the map has not issued was
/// typed, not minted. It is recorded as itself, so `pre-tool` gives it back as typed
/// and `Assigner::assign` skips it: no identifier is ever issued it, in this call or
/// a later one.
fn reserve_typed(text: &str, held: &[(usize, usize)], map: &mut SessionMap) {
    let prefix = format!("HOOK_{}_", map.generation);
    let mut issued: Option<HashSet<String>> = None;
    for &(start, end) in held {
        let token = &text[start..end];
        let Some((kind, _)) = token.strip_prefix(&prefix).and_then(|rest| rest.rsplit_once('_')) else {
            continue;
        };
        let issued = issued.get_or_insert_with(|| map.entries.iter().map(|e| e.placeholder.clone()).collect());
        if issued.insert(token.to_owned()) {
            map.entries.push(SessionEntry {
                kind: kind.to_ascii_lowercase(),
                normalised: token.to_owned(),
                placeholder: token.to_owned(),
                value: token.to_owned(),
            });
        }
    }
}

/// `spans` with each `held` placeholder taken out: the parts left either side,
/// each trimmed to its first and last digit.
fn outside<'k>(
    text: &str,
    spans: Vec<(usize, usize, &'k str)>,
    held: &[(usize, usize)],
) -> Vec<(usize, usize, &'k str)> {
    let mut kept = Vec::new();
    for (start, end, kind) in spans {
        // `held` is sorted and never overlaps, so its ends are sorted too: a binary
        // search finds the first placeholder the span meets, keeping a call linear.
        let mut from = start;
        let first = held.partition_point(|&(_, e)| e <= start);
        let mut pieces: Vec<(usize, usize)> = held[first..]
            .iter()
            .take_while(|&&(s, _)| s < end)
            .map(|&(s, e)| {
                let piece = (from, s);
                from = from.max(e);
                piece
            })
            .collect();
        pieces.push((from, end));
        for (a, b) in pieces.into_iter().filter(|(a, b)| a < b) {
            let digit = |(_, c): &(usize, char)| pytext::is_digit(*c as u32);
            let piece = &text[a..b];
            if let (Some((first, _)), Some((last, c))) =
                (piece.char_indices().find(digit), piece.char_indices().rfind(digit))
            {
                kept.push((a + first, a + last + c.len_utf8(), kind));
            }
        }
    }
    kept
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
        let matched = item.expect("a hook placeholder match cannot fail");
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
            Ok((text, "\n"))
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
            if input.len() > MAX_RESULT_BYTES {
                return Err(format!(
                    "tool result is {} bytes; post-tool reads at most {MAX_RESULT_BYTES}: withhold it",
                    input.len()
                ));
            }
            let (mut file, mut map) = open_session_map(session_path, true)?;
            let known = map.entries.len();
            let masked = mask_tool_result(&input, &mut map)?;
            #[cfg(test)]
            if let Some(hook) = tests::BEFORE_SAVE.take() {
                hook(session_path);
            }
            if let Some(file) = file.as_mut().filter(|_| map.entries.len() > known) {
                write_session_map(file, &map, session_path)?;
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
            let message = crate::credentials::diagnostic(&message);
            let _ = writeln!(stderr, "error: {message}");
            1
        }
    }
}
