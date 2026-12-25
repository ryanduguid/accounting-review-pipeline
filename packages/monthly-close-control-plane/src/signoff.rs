// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Append-only local practitioner sign-off journal (`close-control signoff`).
//!
//! Binds every sign-off event to the exact SHA-256 of the referenced workpaper
//! or artifact bytes, chains events by canonical hash (`prev_hash` -> `event_hash`),
//! enforces validated state transitions and fail-closed hold checks for structured
//! JSON workpapers, and persists atomically under an OS-kernel exclusive file lock.
//!
//! Tamper-evidence & concurrency boundaries:
//! - Detects accidental edits, reordering and partial-line truncation locally.
//! - Complete-event tail rollback (removing whole trailing lines) leaves a locally
//!   valid hash chain and requires comparing `head_hash` against an external
//!   trusted checkpoint via `--expected-head-hash`.
//! - Not a third-party WORM store or cryptographic notarisation against an
//!   attacker with full local write access.
//! - Persistence creates sibling temp files and new `.lock` sidecars with `0o600`
//!   mode on Unix and explicitly sets `0o600` via `File::set_permissions`
//!   (`fchmod`) on newly created files independent of process `umask`. Existing
//!   `.lock` sidecars are never permission-mutated and must be regular,
//!   single-link files owned by the current user with `0o600` owner bits. Before
//!   atomic rename plus
//!   parent-directory `sync_all`, it verifies any existing journal is owned by
//!   the same user and already has owner read/write bits (`mode & 0o600 == 0o600`),
//!   rejecting read-only (`0o400`) or write-only (`0o200`) journals rather than
//!   widening them and never copying group/other mode bits across replacement. On
//!   Windows, file creation uses inherited directory ACLs and replacement is
//!   subject to filesystem sharing rules.
//! - Cooperative exclusive locking protects concurrent `close-control signoff`
//!   writers; external processes mutating the artifact outside this CLI remain
//!   outside local-lock control (artifact SHA-256 is re-checked before commit).
//!
//! Safety boundary: human CLI only; sign-off state mutations are never exposed
//! as an autonomous MCP or AI tool.

use crate::{
    Result, isodate,
    pyjson::{self, Json},
};
use num_traits::ToPrimitive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub const SCHEMA_VERSION: u64 = 1;
pub const GENESIS_HASH: &str = "GENESIS";
pub const TAMPER_EVIDENCE_NOTICE: &str = "This local append-only hash-linked JSONL journal detects accidental edits, reordering and partial-line truncation locally. Complete-event tail rollback requires verifying head_hash against an external trusted checkpoint (--expected-head-hash). It is not a third-party WORM store or cryptographic notarisation against an attacker with full local write access. POSIX uses atomic rename with parent-directory sync; Windows replacement is subject to filesystem sharing rules. Cooperative locking protects concurrent CLI writers, not external processes mutating the artifact.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignoffStatus {
    Draft,
    Reviewed,
    Approved,
    Rejected,
    Withdrawn,
    Superseded,
}

impl SignoffStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Reviewed => "reviewed",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
            Self::Superseded => "superseded",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "draft" => Ok(Self::Draft),
            "reviewed" => Ok(Self::Reviewed),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "withdrawn" => Ok(Self::Withdrawn),
            "superseded" => Ok(Self::Superseded),
            _ => Err(
                "signoff status must be draft, reviewed, approved, rejected, withdrawn or superseded"
                    .into(),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignoffEvent {
    pub schema_version: u64,
    pub event_id: String,
    pub seq: u64,
    pub prev_hash: String,
    pub artifact_id: String,
    pub artifact_sha256: String,
    pub status: SignoffStatus,
    pub practitioner: String,
    pub timestamp: String,
    pub note: Option<String>,
    pub supersedes_event_id: Option<String>,
    pub event_hash: String,
}

pub struct RecordRequest<'a> {
    pub journal: &'a Path,
    pub artifact: &'a Path,
    pub artifact_id: &'a str,
    pub event_id: &'a str,
    pub status: SignoffStatus,
    pub practitioner: &'a str,
    pub timestamp: &'a str,
    pub note: Option<&'a str>,
    pub supersedes_event_id: Option<&'a str>,
}

fn lock_sidecar_path(journal_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.lock", journal_path.display()))
}

fn lock_io_err(e: std::io::Error) -> String {
    format!("cannot open signoff journal lock file: {e}")
}

fn random_hex_suffix() -> std::io::Result<String> {
    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes).map_err(std::io::Error::other)?;
    Ok(rand_bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn ensure_regular_lock_file(is_file: bool) -> Result<()> {
    if !is_file {
        return Err("signoff journal lock file must be a regular file".into());
    }
    Ok(())
}

#[cfg(unix)]
fn process_uid(dir: &Path) -> std::io::Result<u32> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let probe = dir.join(format!(".signoff-uid-probe.{}", random_hex_suffix()?));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe)?;
    let _guard = TempFileGuard(Some(probe));
    Ok(file.metadata()?.uid())
}

#[cfg(unix)]
fn validate_existing_lock_unix(nlink: u64, uid: u32, mode: u32, expected_uid: u32) -> Result<()> {
    if nlink != 1 {
        return Err("refusing to use hard-linked signoff journal lock file".into());
    }
    if uid != expected_uid {
        return Err("refusing to use signoff journal lock file owned by another user".into());
    }
    if mode & 0o600 != 0o600 {
        return Err(
            "refusing to use signoff journal lock file without owner read/write permissions".into(),
        );
    }
    Ok(())
}

fn open_existing_lock(lock_path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(lock_io_err)?;
    let meta = file.metadata().map_err(lock_io_err)?;
    ensure_regular_lock_file(meta.is_file())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let parent = lock_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let expected_uid = process_uid(parent).map_err(lock_io_err)?;
        validate_existing_lock_unix(meta.nlink(), meta.uid(), meta.mode(), expected_uid)?;
    }
    Ok(file)
}

struct JournalLock(#[allow(dead_code)] File);

impl JournalLock {
    fn acquire(journal_path: &Path) -> Result<Self> {
        let lock_path = lock_sidecar_path(journal_path);
        reject_symlink(&lock_path, "signoff journal lock file")?;
        let mut create_opts = OpenOptions::new();
        create_opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            create_opts.mode(0o600);
        }
        let file = match create_opts.open(&lock_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(fs::Permissions::from_mode(0o600))
                        .map_err(lock_io_err)?;
                }
                file
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                open_existing_lock(&lock_path)?
            }
            Err(e) => return Err(lock_io_err(e)),
        };
        file.try_lock().map_err(|e| {
            format!("cannot acquire exclusive signoff journal lock (concurrent writer?): {e}")
        })?;
        Ok(Self(file))
    }
}

struct TempFileGuard(Option<PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

fn validate_token(raw: &str, field: &str) -> Result<()> {
    let ok = !raw.is_empty()
        && raw.len() <= 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !ok {
        return Err(format!(
            "signoff field '{field}' must be 1..=64 ASCII alphanumeric/'.'/'_'/'-' characters"
        ));
    }
    Ok(())
}

fn validate_hex64(raw: &str, field: &str) -> Result<()> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "signoff field '{field}' must be a 64-character hex SHA-256"
        ));
    }
    Ok(())
}

fn validate_timestamp(raw: &str) -> Result<()> {
    let date_part = raw
        .get(..10)
        .ok_or("timestamp must be YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ")?;
    isodate::date_fromisoformat(date_part).ok_or("timestamp has invalid ISO calendar date")?;
    if raw.len() == 10 {
        return Ok(());
    }
    let valid_utc = raw.len() == 20
        && raw.as_bytes()[10] == b'T'
        && raw.as_bytes()[13] == b':'
        && raw.as_bytes()[16] == b':'
        && raw.as_bytes()[19] == b'Z'
        && raw[11..13].parse::<u8>().is_ok_and(|h| h < 24)
        && raw[14..16].parse::<u8>().is_ok_and(|m| m < 60)
        && raw[17..19].parse::<u8>().is_ok_and(|s| s < 60);
    if !valid_utc {
        return Err("timestamp must be YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ".into());
    }
    Ok(())
}

fn validate_note(note: Option<&str>) -> Result<Option<String>> {
    let Some(text) = note else {
        return Ok(None);
    };
    if text.trim().is_empty() || text.len() > 240 || text.chars().any(char::is_control) {
        return Err("signoff note must be 1..=240 printable single-line characters".into());
    }
    Ok(Some(text.to_owned()))
}

fn reject_symlink(path: &Path, label: &str) -> Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{label} must not be a symlink"));
    }
    Ok(())
}

fn path_key(path: &Path, label: &str) -> Result<(PathBuf, String)> {
    let raw = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = raw
        .file_name()
        .ok_or_else(|| format!("{label} path must name a file"))?
        .to_string_lossy()
        .to_lowercase();
    let parent = raw
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let canon_parent =
        fs::canonicalize(parent).map_err(|e| format!("cannot resolve parent of {label}: {e}"))?;
    Ok((canon_parent, name))
}

fn optional_file_id(path: &Path, label: &str) -> Result<Option<(u64, u64)>> {
    match crate::pypath::file_id(path) {
        Ok(id) => Ok(Some(id)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot inspect {label} file identity: {e}")),
    }
}

fn same_file_identity(a: &Path, a_label: &str, b: &Path, b_label: &str) -> Result<bool> {
    let a_id = optional_file_id(a, a_label)?;
    let b_id = optional_file_id(b, b_label)?;
    Ok(matches!((a_id, b_id), (Some(x), Some(y)) if x == y))
}

fn validate_paths_isolated(journal: &Path, artifact: &Path) -> Result<()> {
    if journal
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lock"))
    {
        return Err("signoff journal path must not end with '.lock'".into());
    }
    let lock = lock_sidecar_path(journal);
    reject_symlink(journal, "signoff journal")?;
    reject_symlink(&lock, "signoff journal lock file")?;
    reject_symlink(artifact, "workpaper artifact")?;
    let j_key = path_key(journal, "signoff journal")?;
    let l_key = path_key(&lock, "signoff journal lock file")?;
    let a_key = path_key(artifact, "workpaper artifact")?;
    if j_key == a_key
        || l_key == a_key
        || same_file_identity(journal, "signoff journal", artifact, "workpaper artifact")?
        || same_file_identity(
            &lock,
            "signoff journal lock file",
            artifact,
            "workpaper artifact",
        )?
        || same_file_identity(
            journal,
            "signoff journal",
            &lock,
            "signoff journal lock file",
        )?
    {
        return Err("signoff journal, lock sidecar and artifact paths must be distinct".into());
    }
    Ok(())
}

fn read_regular_bytes(path: &Path, label: &str) -> Result<Vec<u8>> {
    reject_symlink(path, label)?;
    let meta = fs::metadata(path).map_err(|e| format!("cannot stat {label}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{label} must be a regular file"));
    }
    fs::read(path).map_err(|e| format!("cannot read {label}: {e}"))
}

fn opt_str_json(opt: Option<&str>) -> Json {
    opt.map_or(Json::Null, Json::str)
}

fn event_body_json(ev: &SignoffEvent) -> Json {
    Json::object([
        ("schema_version", Json::int(ev.schema_version as i64)),
        ("event_id", Json::str(&ev.event_id)),
        ("seq", Json::int(ev.seq as i64)),
        ("prev_hash", Json::str(&ev.prev_hash)),
        ("artifact_id", Json::str(&ev.artifact_id)),
        ("artifact_sha256", Json::str(&ev.artifact_sha256)),
        ("status", Json::str(ev.status.as_str())),
        ("practitioner", Json::str(&ev.practitioner)),
        ("timestamp", Json::str(&ev.timestamp)),
        ("note", opt_str_json(ev.note.as_deref())),
        (
            "supersedes_event_id",
            opt_str_json(ev.supersedes_event_id.as_deref()),
        ),
    ])
}

fn event_to_json(ev: &SignoffEvent) -> Json {
    let mut obj = event_body_json(ev);
    obj.set("event_hash", Json::str(&ev.event_hash));
    obj
}

fn compute_event_hash(ev: &SignoffEvent) -> String {
    crate::sha256(pyjson::dumps(&event_body_json(ev), true).as_bytes())
}

fn req_str(obj: &Json, key: &str, line_no: usize) -> Result<String> {
    obj.get(key)
        .and_then(Json::as_pystr)
        .and_then(pyjson::PyStr::to_utf8)
        .ok_or_else(|| format!("journal line {line_no} missing string '{key}'"))
}

fn opt_str(obj: &Json, key: &str, line_no: usize) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => v
            .as_pystr()
            .and_then(pyjson::PyStr::to_utf8)
            .map(Some)
            .ok_or_else(|| format!("journal line {line_no} field '{key}' must be string or null")),
    }
}

fn req_u64(obj: &Json, key: &str, line_no: usize) -> Result<u64> {
    obj.get(key)
        .and_then(Json::as_plain_int)
        .and_then(ToPrimitive::to_u64)
        .ok_or_else(|| format!("journal line {line_no} missing non-negative integer '{key}'"))
}

fn parse_event_line(raw: &str, line_no: usize) -> Result<SignoffEvent> {
    let doc = pyjson::loads(raw)
        .map_err(|_| format!("journal line {line_no} is corrupted or truncated JSON"))?;
    let schema_version = req_u64(&doc, "schema_version", line_no)?;
    if schema_version != SCHEMA_VERSION {
        return Err(format!(
            "journal line {line_no} has unsupported schema_version {schema_version}"
        ));
    }
    let ev = SignoffEvent {
        schema_version,
        event_id: req_str(&doc, "event_id", line_no)?,
        seq: req_u64(&doc, "seq", line_no)?,
        prev_hash: req_str(&doc, "prev_hash", line_no)?,
        artifact_id: req_str(&doc, "artifact_id", line_no)?,
        artifact_sha256: req_str(&doc, "artifact_sha256", line_no)?,
        status: SignoffStatus::parse(&req_str(&doc, "status", line_no)?)?,
        practitioner: req_str(&doc, "practitioner", line_no)?,
        timestamp: req_str(&doc, "timestamp", line_no)?,
        note: opt_str(&doc, "note", line_no)?,
        supersedes_event_id: opt_str(&doc, "supersedes_event_id", line_no)?,
        event_hash: req_str(&doc, "event_hash", line_no)?,
    };
    validate_token(&ev.event_id, "event_id")?;
    validate_token(&ev.artifact_id, "artifact_id")?;
    validate_token(&ev.practitioner, "practitioner")?;
    validate_timestamp(&ev.timestamp)?;
    validate_hex64(&ev.artifact_sha256, "artifact_sha256")?;
    let expected_hash = compute_event_hash(&ev);
    if ev.event_hash != expected_hash {
        return Err(format!(
            "journal line {line_no} event_hash mismatch (possible tampering)"
        ));
    }
    Ok(ev)
}

fn validate_transition(
    prior: Option<&SignoffEvent>,
    next: SignoffStatus,
    next_sha: &str,
    supersedes: Option<&str>,
) -> Result<()> {
    if next != SignoffStatus::Superseded && supersedes.is_some() {
        return Err("supersedes_event_id is only permitted when status is 'superseded'".into());
    }
    let Some(p) = prior else {
        if next == SignoffStatus::Draft {
            return Ok(());
        }
        return Err("first event for an artifact_id must have status 'draft'".into());
    };
    use SignoffStatus as S;
    match (p.status, next) {
        (S::Draft, S::Reviewed) if p.artifact_sha256 != next_sha => {
            Err("cannot mark 'reviewed': artifact SHA-256 changed since 'draft'".into())
        }
        (S::Superseded, S::Reviewed) if p.artifact_sha256 != next_sha => Err(
            "cannot mark 'reviewed': artifact SHA-256 changed since 'superseded'; record a new 'draft' first"
                .into(),
        ),
        (S::Reviewed, S::Approved) if p.artifact_sha256 != next_sha => {
            Err("cannot mark 'approved': artifact SHA-256 changed since 'reviewed'".into())
        }
        (S::Approved, S::Superseded) if supersedes != Some(p.event_id.as_str()) => Err(
            "status 'superseded' requires supersedes_event_id matching the prior approved event"
                .into(),
        ),
        (S::Draft, S::Reviewed | S::Withdrawn)
        | (S::Reviewed, S::Approved | S::Rejected | S::Withdrawn | S::Draft)
        | (S::Approved, S::Superseded | S::Withdrawn)
        | (S::Rejected, S::Draft | S::Withdrawn)
        | (S::Withdrawn, S::Draft)
        | (S::Superseded, S::Draft | S::Reviewed) => Ok(()),
        _ => Err(format!(
            "invalid signoff transition from '{}' to '{}'",
            p.status.as_str(),
            next.as_str()
        )),
    }
}

struct LoadedJournal {
    bytes: Vec<u8>,
    events: Vec<SignoffEvent>,
    latest: BTreeMap<String, SignoffEvent>,
}

fn verify_journal_lines(text: &str) -> Result<(Vec<SignoffEvent>, BTreeMap<String, SignoffEvent>)> {
    let mut events = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut latest: BTreeMap<String, SignoffEvent> = BTreeMap::new();
    let mut expected_prev = GENESIS_HASH.to_owned();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if line.trim().is_empty() {
            return Err(format!("journal line {line_no} is blank (corrupted JSONL)"));
        }
        let ev = parse_event_line(line, line_no)?;
        if ev.seq != line_no as u64 {
            return Err(format!(
                "journal line {line_no} has out-of-order seq {}",
                ev.seq
            ));
        }
        if ev.prev_hash != expected_prev {
            return Err(format!(
                "journal line {line_no} prev_hash does not match prior event_hash (broken chain)"
            ));
        }
        if !seen_ids.insert(ev.event_id.clone()) {
            return Err(format!(
                "journal line {line_no} repeats event_id '{}'",
                ev.event_id
            ));
        }
        validate_transition(
            latest.get(&ev.artifact_id),
            ev.status,
            &ev.artifact_sha256,
            ev.supersedes_event_id.as_deref(),
        )?;
        expected_prev = ev.event_hash.clone();
        latest.insert(ev.artifact_id.clone(), ev.clone());
        events.push(ev);
    }
    Ok((events, latest))
}

fn load_and_verify_journal(path: &Path) -> Result<LoadedJournal> {
    if !path.exists() {
        return Ok(LoadedJournal {
            bytes: Vec::new(),
            events: Vec::new(),
            latest: BTreeMap::new(),
        });
    }
    let bytes = read_regular_bytes(path, "signoff journal")?;
    if bytes.is_empty() {
        return Ok(LoadedJournal {
            bytes,
            events: Vec::new(),
            latest: BTreeMap::new(),
        });
    }
    if !bytes.ends_with(b"\n") {
        return Err(
            "signoff journal has partial trailing line without newline (possible truncation)"
                .into(),
        );
    }
    let text =
        std::str::from_utf8(&bytes).map_err(|_| "signoff journal must be valid UTF-8 JSONL")?;
    let (events, latest) = verify_journal_lines(text)?;
    Ok(LoadedJournal {
        bytes,
        events,
        latest,
    })
}

fn is_structured_json_artifact(path: &Path, bytes: &[u8]) -> bool {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        return true;
    }
    // A byte-order mark, or the zero byte of a UTF-16 character, must not hide the bracket.
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace() && !matches!(b, 0 | 0xef | 0xbb | 0xbf | 0xfe | 0xff))
        .is_some_and(|&b| matches!(b, b'{' | b'['))
}

fn collect_finding_holds(doc: &Json, holds: &mut BTreeSet<String>) -> Result<()> {
    // The status an artefact states does not clear a row that is still blocked.
    for field in ["exceptions", "findings"] {
        let rows = doc.get(field).and_then(Json::as_array).unwrap_or_default();
        if rows
            .iter()
            .any(|row| row.get("status").is_some_and(|s| s.is_str("BLOCKED")))
        {
            holds.insert("STATUS_BLOCKED".to_owned());
        }
    }
    let Some(val) = doc.get("findings") else {
        return Ok(());
    };
    let findings = val
        .as_array()
        .ok_or("artifact field 'findings' must be a JSON array")?;
    for f in findings {
        if f.as_object().is_none() {
            return Err("artifact 'findings' entries must be JSON objects".into());
        }
        if let Some(code_val) = f.get("code") {
            let code = code_val
                .as_pystr()
                .and_then(pyjson::PyStr::to_utf8)
                .ok_or("artifact finding 'code' must be a UTF-8 string")?;
            if code.starts_with("HOLD_") {
                holds.insert(code);
            }
        }
    }
    Ok(())
}

fn inspect_artifact_holds(path: &Path, bytes: &[u8]) -> Result<(Vec<String>, &'static str)> {
    if !is_structured_json_artifact(path, bytes) {
        return Ok((Vec::new(), "not_structured_json"));
    }
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| "structured JSON artifact must be valid UTF-8; refusing to fail open")?;
    let doc = pyjson::loads(raw)
        .map_err(|_| "structured JSON artifact is malformed; refusing to fail open")?;
    if doc.as_object().is_none() {
        return Err("structured JSON artifact root must be a JSON object".into());
    }
    let mut holds = BTreeSet::new();
    collect_finding_holds(&doc, &mut holds)?;
    if let Some(bank) = doc.get("bank_reconciliation") {
        if bank.as_object().is_none() {
            return Err("artifact field 'bank_reconciliation' must be a JSON object".into());
        }
        if let Some(ha) = bank.get("hold_active") {
            let active = ha
                .as_bool()
                .ok_or("artifact field 'bank_reconciliation.hold_active' must be a boolean")?;
            if active {
                holds.insert("HOLD_UNRECONCILED_BANK".to_owned());
            }
        }
    }
    if let Some(rfl) = doc.get("ready_for_lodgment") {
        let ready = rfl
            .as_bool()
            .ok_or("artifact field 'ready_for_lodgment' must be a boolean")?;
        if !ready {
            holds.insert("NOT_READY_FOR_LODGMENT".to_owned());
        }
    }
    // Workpapers state `status`; close and readiness packs state `overall_status`.
    for field in ["status", "overall_status"] {
        if let Some(st) = doc.get(field) {
            let status = st
                .as_pystr()
                .and_then(pyjson::PyStr::to_utf8)
                .ok_or_else(|| format!("artifact field '{field}' must be a UTF-8 string"))?;
            if status == "BLOCKED" {
                holds.insert("STATUS_BLOCKED".to_owned());
            }
        }
    }
    Ok((holds.into_iter().collect(), "structured_json_verified"))
}

#[cfg(unix)]
fn existing_journal_access(path: &Path) -> Result<Option<(u32, u32)>> {
    use std::os::unix::fs::MetadataExt;
    match fs::metadata(path) {
        Ok(meta) => Ok(Some((meta.uid(), meta.mode()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot inspect signoff journal metadata: {e}")),
    }
}

#[cfg(unix)]
fn ensure_replaceable_journal(existing_uid: u32, existing_mode: u32, temp_uid: u32) -> Result<()> {
    if existing_uid != temp_uid {
        return Err("refusing to replace signoff journal owned by another user".into());
    }
    if existing_mode & 0o600 != 0o600 {
        return Err(
            "refusing to overwrite or widen signoff journal without owner read/write permissions"
                .into(),
        );
    }
    Ok(())
}

fn write_journal_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    reject_symlink(path, "signoff journal")?;
    let io_err = |e: std::io::Error| format!("cannot write signoff journal: {e}");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file_name = path
        .file_name()
        .ok_or("signoff journal path must name a file")?
        .to_string_lossy();
    let suffix = random_hex_suffix().map_err(io_err)?;
    let tmp = parent.join(format!("{file_name}.tmp.{suffix}"));
    let mut open_opts = OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let mut file = open_opts.open(&tmp).map_err(io_err)?;
    let mut guard = TempFileGuard(Some(tmp.clone()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(io_err)?;
        if let Some((existing_uid, existing_mode)) = existing_journal_access(path)? {
            let temp_uid = file.metadata().map_err(io_err)?.uid();
            ensure_replaceable_journal(existing_uid, existing_mode, temp_uid)?;
        }
    }
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    drop(file);
    fs::rename(&tmp, path).map_err(io_err)?;
    guard.0 = None;
    #[cfg(unix)]
    File::open(parent)
        .map_err(io_err)?
        .sync_all()
        .map_err(io_err)?;
    Ok(())
}

fn validate_record_request(req: &RecordRequest<'_>) -> Result<Option<String>> {
    validate_token(req.artifact_id, "artifact_id")?;
    validate_token(req.event_id, "event_id")?;
    validate_token(req.practitioner, "practitioner")?;
    validate_timestamp(req.timestamp)?;
    if let Some(sup) = req.supersedes_event_id {
        validate_token(sup, "supersedes_event_id")?;
    }
    validate_paths_isolated(req.journal, req.artifact)?;
    validate_note(req.note)
}

fn build_new_event(
    req: &RecordRequest<'_>,
    seq: u64,
    prev_hash: String,
    artifact_sha256: String,
    note: Option<String>,
) -> SignoffEvent {
    let mut ev = SignoffEvent {
        schema_version: SCHEMA_VERSION,
        event_id: req.event_id.to_owned(),
        seq,
        prev_hash,
        artifact_id: req.artifact_id.to_owned(),
        artifact_sha256,
        status: req.status,
        practitioner: req.practitioner.to_owned(),
        timestamp: req.timestamp.to_owned(),
        note,
        supersedes_event_id: req.supersedes_event_id.map(str::to_owned),
        event_hash: String::new(),
    };
    ev.event_hash = compute_event_hash(&ev);
    ev
}

fn ensure_artifact_unchanged(expected_sha: &str, actual_sha: &str) -> Result<()> {
    if expected_sha != actual_sha {
        return Err(
            "artifact bytes changed during sign-off validation; retry after workpaper stabilises"
                .into(),
        );
    }
    Ok(())
}

fn check_approval_holds(req: &RecordRequest<'_>, artifact_bytes: &[u8]) -> Result<()> {
    if req.status != SignoffStatus::Approved {
        return Ok(());
    }
    let (holds, _) = inspect_artifact_holds(req.artifact, artifact_bytes)?;
    if !holds.is_empty() {
        return Err(format!(
            "cannot record 'approved': artifact has unresolved blocking hold(s): {}",
            holds.join(", ")
        ));
    }
    Ok(())
}

pub fn record_event(req: &RecordRequest<'_>) -> Result<Json> {
    record_event_with_hook(req, || {})
}

fn record_event_with_hook(req: &RecordRequest<'_>, before_recheck: impl FnOnce()) -> Result<Json> {
    let note = validate_record_request(req)?;
    let _lock = JournalLock::acquire(req.journal)?;
    let artifact_bytes = read_regular_bytes(req.artifact, "workpaper artifact")?;
    let artifact_sha256 = crate::sha256(&artifact_bytes);
    check_approval_holds(req, &artifact_bytes)?;
    let mut loaded = load_and_verify_journal(req.journal)?;
    if loaded.events.iter().any(|e| e.event_id == req.event_id) {
        return Err(format!(
            "duplicate event_id '{}' already exists in journal",
            req.event_id
        ));
    }
    validate_transition(
        loaded.latest.get(req.artifact_id),
        req.status,
        &artifact_sha256,
        req.supersedes_event_id,
    )?;
    before_recheck();
    let recheck = read_regular_bytes(req.artifact, "workpaper artifact")?;
    ensure_artifact_unchanged(&artifact_sha256, &crate::sha256(&recheck))?;
    let prev_hash = loaded
        .events
        .last()
        .map_or_else(|| GENESIS_HASH.to_owned(), |e| e.event_hash.clone());
    let ev = build_new_event(
        req,
        (loaded.events.len() as u64) + 1,
        prev_hash,
        artifact_sha256,
        note,
    );
    let line = pyjson::dumps(&event_to_json(&ev), true);
    loaded.bytes.extend_from_slice(line.as_bytes());
    loaded.bytes.push(b'\n');
    write_journal_atomic(req.journal, &loaded.bytes)?;
    Ok(Json::object([
        ("schema_version", Json::int(SCHEMA_VERSION as i64)),
        ("action", Json::str("record")),
        ("recorded", event_to_json(&ev)),
        ("head_hash", Json::str(&ev.event_hash)),
        ("event_count", Json::int(ev.seq as i64)),
        ("tamper_evidence_notice", Json::str(TAMPER_EVIDENCE_NOTICE)),
    ]))
}

fn verify_reason(status: SignoffStatus, stale: bool, holds: &[String]) -> String {
    if status != SignoffStatus::Approved {
        format!("latest status is '{}', not 'approved'", status.as_str())
    } else if stale {
        "artifact SHA-256 changed since approval; approval is invalidated and must be superseded"
            .into()
    } else if !holds.is_empty() {
        format!(
            "artifact has unresolved blocking hold(s): {}",
            holds.join(", ")
        )
    } else {
        "approval matches current artifact bytes with intact hash chain".into()
    }
}

fn check_expected_head(head_hash: &str, expected: Option<&str>) -> Result<()> {
    if let Some(exp) = expected {
        validate_hex64(exp, "expected_head_hash")?;
        if !head_hash.eq_ignore_ascii_case(exp) {
            return Err(
                "journal head_hash does not match --expected-head-hash (possible complete-event tail rollback)"
                    .into(),
            );
        }
    }
    Ok(())
}

pub fn verify_journal(
    journal: &Path,
    artifact: &Path,
    artifact_id: &str,
    expected_head_hash: Option<&str>,
) -> Result<(Json, bool)> {
    validate_token(artifact_id, "artifact_id")?;
    validate_paths_isolated(journal, artifact)?;
    let artifact_bytes = read_regular_bytes(artifact, "workpaper artifact")?;
    let live_sha = crate::sha256(&artifact_bytes);
    let (holds, hold_check) = inspect_artifact_holds(artifact, &artifact_bytes)?;
    let loaded = load_and_verify_journal(journal)?;
    let head_hash = loaded
        .events
        .last()
        .map_or(GENESIS_HASH, |e| e.event_hash.as_str());
    check_expected_head(head_hash, expected_head_hash)?;
    let Some(current) = loaded.latest.get(artifact_id) else {
        return Err(format!(
            "no signoff events recorded for artifact_id '{artifact_id}'"
        ));
    };
    let sha_matches = current.artifact_sha256 == live_sha;
    let approval_valid =
        current.status == SignoffStatus::Approved && sha_matches && holds.is_empty();
    let reason = verify_reason(current.status, !sha_matches, &holds);
    let out = Json::object([
        ("schema_version", Json::int(SCHEMA_VERSION as i64)),
        ("action", Json::str("verify")),
        ("chain_valid", Json::Bool(true)),
        ("head_hash", Json::str(head_hash)),
        ("event_count", Json::int(loaded.events.len() as i64)),
        ("artifact_id", Json::str(artifact_id)),
        ("live_artifact_sha256", Json::str(&live_sha)),
        ("latest_status", Json::str(current.status.as_str())),
        ("latest_event_id", Json::str(&current.event_id)),
        ("artifact_sha_matches", Json::Bool(sha_matches)),
        ("stale", Json::Bool(!sha_matches)),
        ("hold_check", Json::str(hold_check)),
        (
            "unresolved_holds",
            Json::Array(holds.iter().map(|h| Json::str(h)).collect()),
        ),
        ("approval_valid", Json::Bool(approval_valid)),
        ("reason", Json::str(&reason)),
        ("tamper_evidence_notice", Json::str(TAMPER_EVIDENCE_NOTICE)),
    ]);
    Ok((out, approval_valid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn req<'a>(
        journal: &'a Path,
        artifact: &'a Path,
        event_id: &'a str,
        status: SignoffStatus,
        supersedes: Option<&'a str>,
    ) -> RecordRequest<'a> {
        RecordRequest {
            journal,
            artifact,
            artifact_id: "bas-2026-q3",
            event_id,
            status,
            practitioner: "prac_01",
            timestamp: "2026-10-15T09:00:00Z",
            note: Some("reviewed"),
            supersedes_event_id: supersedes,
        }
    }

    #[test]
    fn lifecycle_superseded_sha_guard_and_rollback_checkpoint() {
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let art = dir.join("bas.json");
        fs::write(
            &art,
            r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
        )
        .unwrap();

        record_event(&req(&j, &art, "ev-1", SignoffStatus::Draft, None)).unwrap();
        assert!(!verify_journal(&j, &art, "bas-2026-q3", None).unwrap().1);
        record_event(&req(&j, &art, "ev-2", SignoffStatus::Reviewed, None)).unwrap();
        record_event(&req(&j, &art, "ev-3", SignoffStatus::Approved, None)).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).unwrap().1);
        let approved_journal = fs::read_to_string(&j).unwrap();

        fs::write(
            &art,
            r#"{"status":"PASS","ready_for_lodgment":true,"findings":[],"rev":2}"#,
        )
        .unwrap();
        let (v2, ok2) = verify_journal(&j, &art, "bas-2026-q3", None).unwrap();
        assert!(!ok2);
        assert_eq!(v2.at("stale").as_bool(), Some(true));

        let sup = record_event(&req(
            &j,
            &art,
            "ev-4",
            SignoffStatus::Superseded,
            Some("ev-3"),
        ))
        .unwrap();
        let checkpoint = sup.at("head_hash").as_pystr().unwrap().to_utf8().unwrap();
        fs::write(
            &art,
            r#"{"status":"PASS","ready_for_lodgment":true,"findings":[],"rev":3}"#,
        )
        .unwrap();
        assert!(record_event(&req(&j, &art, "ev-5", SignoffStatus::Reviewed, None)).is_err());
        record_event(&req(&j, &art, "ev-5", SignoffStatus::Draft, None)).unwrap();
        record_event(&req(&j, &art, "ev-6", SignoffStatus::Reviewed, None)).unwrap();
        let app2 = record_event(&req(&j, &art, "ev-7", SignoffStatus::Approved, None)).unwrap();
        let head2 = app2.at("head_hash").as_pystr().unwrap().to_utf8().unwrap();
        assert!(
            verify_journal(&j, &art, "bas-2026-q3", Some(&head2))
                .unwrap()
                .1
        );

        fs::write(&j, &approved_journal).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", Some(&checkpoint)).is_err());
    }

    #[test]
    fn enforces_state_transitions_duplicates_and_holds() {
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let art = dir.join("bas.json");
        fs::write(&art, r#"{"status":"REVIEW","ready_for_lodgment":false,"bank_reconciliation":{"hold_active":true},"findings":[{"code":"HOLD_UNRECONCILED_BANK"}]}"#).unwrap();

        assert!(record_event(&req(&j, &art, "e0", SignoffStatus::Reviewed, None)).is_err());
        record_event(&req(&j, &art, "e1", SignoffStatus::Draft, None)).unwrap();
        assert!(record_event(&req(&j, &art, "e1", SignoffStatus::Reviewed, None)).is_err());
        assert!(record_event(&req(&j, &art, "e2", SignoffStatus::Rejected, None)).is_err());
        assert!(record_event(&req(&j, &art, "e2", SignoffStatus::Reviewed, Some("e1"))).is_err());
        record_event(&req(&j, &art, "e2", SignoffStatus::Reviewed, None)).unwrap();
        let hold_err =
            record_event(&req(&j, &art, "e3", SignoffStatus::Approved, None)).unwrap_err();
        assert!(hold_err.contains("HOLD_UNRECONCILED_BANK"), "{hold_err}");
        record_event(&req(&j, &art, "e3", SignoffStatus::Rejected, None)).unwrap();
        assert!(record_event(&req(&j, &art, "e4", SignoffStatus::Approved, None)).is_err());
        record_event(&req(&j, &art, "e4", SignoffStatus::Draft, None)).unwrap();
        record_event(&req(&j, &art, "e5", SignoffStatus::Withdrawn, None)).unwrap();
        record_event(&req(&j, &art, "e6", SignoffStatus::Draft, None)).unwrap();
        fs::write(&art, r#"{"status":"BLOCKED","findings":[]}"#).unwrap();
        assert!(record_event(&req(&j, &art, "e7", SignoffStatus::Reviewed, None)).is_err());
        record_event(&req(&j, &art, "e7", SignoffStatus::Withdrawn, None)).unwrap();
        record_event(&req(&j, &art, "e8", SignoffStatus::Draft, None)).unwrap();
        record_event(&req(&j, &art, "e9", SignoffStatus::Reviewed, None)).unwrap();
        assert!(record_event(&req(&j, &art, "e10", SignoffStatus::Approved, None)).is_err());
        record_event(&req(&j, &art, "e10", SignoffStatus::Withdrawn, None)).unwrap();
        fs::write(&art, r#"{"overall_status":"BLOCKED"}"#).unwrap();
        record_event(&req(&j, &art, "e11", SignoffStatus::Draft, None)).unwrap();
        record_event(&req(&j, &art, "e12", SignoffStatus::Reviewed, None)).unwrap();
        let pack_err =
            record_event(&req(&j, &art, "e13", SignoffStatus::Approved, None)).unwrap_err();
        assert!(pack_err.contains("STATUS_BLOCKED"), "{pack_err}");
        fs::write(
            &art,
            r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
        )
        .unwrap();
        assert!(record_event(&req(&j, &art, "e13", SignoffStatus::Approved, None)).is_err());
    }

    #[test]
    fn fails_closed_on_malformed_structured_json_holds() {
        let dir = TempDir::new();
        let json_path = dir.join("workpaper.json");
        let bin_path = dir.join("scan.pdf");
        assert_eq!(
            inspect_artifact_holds(&bin_path, &[0xff, 0x00]).unwrap().1,
            "not_structured_json"
        );
        assert!(inspect_artifact_holds(&json_path, &[0xff, 0xfe]).is_err());
        for bad in [
            "{not json",
            "[]",
            r#"{"findings":"not_array"}"#,
            r#"{"findings":null}"#,
            r#"{"findings":[123]}"#,
            r#"{"findings":[{"code":123}]}"#,
            r#"{"findings":[{"code":null}]}"#,
            r#"{"bank_reconciliation":"bad"}"#,
            r#"{"bank_reconciliation":null}"#,
            r#"{"bank_reconciliation":{"hold_active":"yes"}}"#,
            r#"{"bank_reconciliation":{"hold_active":null}}"#,
            r#"{"ready_for_lodgment":"true"}"#,
            r#"{"ready_for_lodgment":null}"#,
            r#"{"status":200}"#,
            r#"{"status":null}"#,
            r#"{"overall_status":null}"#,
        ] {
            assert!(
                inspect_artifact_holds(&json_path, bad.as_bytes()).is_err(),
                "must reject: {bad}"
            );
        }
        assert!(inspect_artifact_holds(&bin_path, b"{not json").is_err());
        assert_eq!(
            inspect_artifact_holds(
                &json_path,
                br#"{"findings":[{"code":"INFO"},{}],"bank_reconciliation":{"hold_active":false}}"#
            )
            .unwrap(),
            (Vec::new(), "structured_json_verified")
        );
        assert!(
            inspect_artifact_holds(&json_path, br#"{"bank_reconciliation":{}}"#)
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_a_structured_artifact() {
        let dir = TempDir::new();
        let path = dir.join("pack.txt");
        let text = r#"{"overall_status":"BLOCKED"}"#;
        assert_eq!(
            inspect_artifact_holds(&path, text.as_bytes()).unwrap().0,
            ["STATUS_BLOCKED"]
        );
        let utf16 = |encode: fn(u16) -> [u8; 2]| {
            let units = std::iter::once(0xfeff).chain(text.encode_utf16());
            units.flat_map(encode).collect::<Vec<u8>>()
        };
        for bytes in [
            format!("\u{feff}{text}").into_bytes(),
            utf16(u16::to_le_bytes),
            utf16(u16::to_be_bytes),
        ] {
            assert!(
                inspect_artifact_holds(&path, &bytes)
                    .unwrap_err()
                    .contains("refusing to fail open")
            );
        }
    }

    #[test]
    fn a_blocked_row_holds_approval_whatever_status_is_stated() {
        let dir = TempDir::new();
        let path = dir.join("pack.json");
        let holds = |text: &str| inspect_artifact_holds(&path, text.as_bytes()).unwrap().0;
        for text in [
            r#"{"overall_status":"PASS","exceptions":[{"status":"REVIEW"},{"status":"BLOCKED"}]}"#,
            r#"{"overall_status":"READY","findings":[{"status":"BLOCKED"}]}"#,
        ] {
            assert_eq!(holds(text), ["STATUS_BLOCKED"], "{text}");
        }
        for text in [
            r#"{"overall_status":"REVIEW","exceptions":[{"status":"REVIEW"},{},1],"findings":[]}"#,
            r#"{"status":"PASS","exceptions":{"status":"BLOCKED"}}"#,
        ] {
            assert!(holds(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn detects_truncation_reordering_tampering_and_corruption() {
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let art = dir.join("plain.bin");
        fs::write(&art, [0xffu8, 0x00, 0x01]).unwrap();
        record_event(&req(&j, &art, "ev-1", SignoffStatus::Draft, None)).unwrap();
        record_event(&req(&j, &art, "ev-2", SignoffStatus::Reviewed, None)).unwrap();
        record_event(&req(&j, &art, "ev-3", SignoffStatus::Approved, None)).unwrap();
        let orig = fs::read_to_string(&j).unwrap();
        let lines: Vec<&str> = orig.lines().collect();

        fs::write(&j, &orig[..orig.len() - 5]).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        fs::write(&j, format!("{}\n\n{}\n", lines[0], lines[1])).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        fs::write(&j, "{not json\n").unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        fs::write(&j, [0xffu8, b'\n']).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        fs::write(&j, format!("{}\n{}\n", lines[1], lines[0])).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        fs::write(&j, orig.replace("\"reviewed\"", "\"tampered\"")).unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        let mut ev2 = parse_event_line(lines[1], 2).unwrap();
        ev2.prev_hash = "0".repeat(64);
        ev2.event_hash = compute_event_hash(&ev2);
        fs::write(
            &j,
            format!(
                "{}\n{}\n",
                lines[0],
                pyjson::dumps(&event_to_json(&ev2), true)
            ),
        )
        .unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        let mut dup = parse_event_line(lines[1], 2).unwrap();
        dup.event_id = "ev-1".into();
        dup.event_hash = compute_event_hash(&dup);
        fs::write(
            &j,
            format!(
                "{}\n{}\n",
                lines[0],
                pyjson::dumps(&event_to_json(&dup), true)
            ),
        )
        .unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
    }

    #[test]
    fn validates_fields_paths_isolation_and_schema() {
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let art = dir.join("art.json");
        fs::write(
            &art,
            r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
        )
        .unwrap();

        assert!(SignoffStatus::parse("invalid").is_err());
        assert!(validate_token("bad id!", "event_id").is_err());
        assert!(validate_hex64("short", "expected_head_hash").is_err());
        assert!(validate_timestamp("2026-10-15").is_ok());
        assert!(validate_timestamp("2026-10-15T99:00:00Z").is_err());
        assert!(validate_timestamp("short").is_err());
        assert!(validate_note(None).unwrap().is_none());
        assert!(validate_note(Some("   ")).is_err());
        assert!(validate_note(Some("a\nb")).is_err());
        assert!(parse_event_line(r#"{}"#, 1).is_err());
        assert!(parse_event_line(r#"{"schema_version":1}"#, 1).is_err());
        assert!(parse_event_line(r#"{"schema_version":99}"#, 1).is_err());
        assert!(parse_event_line(r#"{"schema_version":1,"event_id":"e","seq":1,"prev_hash":"GENESIS","artifact_id":"a","artifact_sha256":"short","status":"draft","practitioner":"p","timestamp":"2026-10-15","note":123,"supersedes_event_id":null,"event_hash":"h"}"#, 1).is_err());
        assert!(parse_event_line(r#"{"schema_version":1,"event_id":"e","seq":1,"prev_hash":"GENESIS","artifact_id":"a","artifact_sha256":"short","status":"draft","practitioner":"p","timestamp":"2026-10-15","note":null,"supersedes_event_id":null,"event_hash":"h"}"#, 1).is_err());
        fs::write(&j, "").unwrap();
        assert!(verify_journal(&j, &art, "bas-2026-q3", None).is_err());
        assert!(read_regular_bytes(&dir.0, "artifact").is_err());
        assert!(read_regular_bytes(&dir.join("missing"), "artifact").is_err());
        // Path isolation: journal == artifact, artifact == lock, journal ends with .lock
        assert!(validate_paths_isolated(&art, &art).is_err());
        assert!(validate_paths_isolated(&j, &lock_sidecar_path(&j)).is_err());
        assert!(validate_paths_isolated(&dir.join("bad.lock"), &art).is_err());
        let alias = dir.join("art-hardlink.jsonl");
        fs::hard_link(&art, &alias).unwrap();
        assert!(validate_paths_isolated(&alias, &art).is_err());
        assert!(path_key(Path::new(""), "journal").is_err());
        assert!(JournalLock::acquire(&dir.join("missing/j.jsonl")).is_err());
        assert!(write_journal_atomic(&dir.join("missing/j.jsonl"), b"x").is_err());
        assert!(write_journal_atomic(&dir.0, b"x").is_err());
        #[cfg(unix)]
        {
            let link = dir.join("sym.json");
            std::os::unix::fs::symlink(&art, &link).unwrap();
            assert!(reject_symlink(&link, "artifact").is_err());
        }
    }

    #[test]
    fn enforces_locks_permissions_and_toctou_recheck() {
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let art = dir.join("art.json");
        let ok_json = r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#;
        fs::write(&art, ok_json).unwrap();
        record_event(&req(&j, &art, "e1", SignoffStatus::Draft, None)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&j).unwrap().permissions().mode() & 0o777,
                0o600
            );
            fs::set_permissions(&j, fs::Permissions::from_mode(0o640)).unwrap();
        }
        record_event(&req(&j, &art, "e2", SignoffStatus::Reviewed, None)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&j).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let journal_before = fs::read_to_string(&j).unwrap();
        let toctou =
            record_event_with_hook(&req(&j, &art, "e3", SignoffStatus::Approved, None), || {
                fs::write(
                    &art,
                    r#"{"status":"PASS","ready_for_lodgment":true,"findings":[],"mut":1}"#,
                )
                .unwrap();
            });
        assert!(toctou.is_err());
        assert_eq!(fs::read_to_string(&j).unwrap(), journal_before);
        fs::write(&art, ok_json).unwrap();
        record_event(&req(&j, &art, "e3", SignoffStatus::Approved, None)).unwrap();
        assert!(
            record_event(&req(
                &j,
                &art,
                "e4",
                SignoffStatus::Superseded,
                Some("wrong")
            ))
            .is_err()
        );
        let _lock = JournalLock::acquire(&j).unwrap();
        assert!(record_event(&req(&j, &art, "e4", SignoffStatus::Withdrawn, None)).is_err());
    }

    #[test]
    fn rejects_hard_link_pairings_and_identity_errors() {
        let dir = TempDir::new();
        let art = dir.join("art.json");
        fs::write(&art, "{}").unwrap();
        let j_art = dir.join("j-art.jsonl");
        fs::hard_link(&art, &j_art).unwrap();
        assert!(validate_paths_isolated(&j_art, &art).is_err());
        let j_lock = dir.join("j-lock.jsonl");
        fs::write(&j_lock, "").unwrap();
        fs::hard_link(&j_lock, lock_sidecar_path(&j_lock)).unwrap();
        assert!(validate_paths_isolated(&j_lock, &art).is_err());
        let j_with_art_lock = dir.join("j-art-lock.jsonl");
        fs::hard_link(&art, lock_sidecar_path(&j_with_art_lock)).unwrap();
        assert!(validate_paths_isolated(&j_with_art_lock, &art).is_err());
        let bad = Path::new("bad\0path");
        assert!(same_file_identity(bad, "journal", &art, "artifact").is_err());
        assert!(same_file_identity(&art, "journal", bad, "artifact").is_err());
        assert!(ensure_regular_lock_file(true).is_ok());
        assert!(ensure_regular_lock_file(false).is_err());
        assert!(JournalLock::acquire(bad).is_err());
        #[cfg(unix)]
        {
            assert!(existing_journal_access(bad).is_err());
            assert!(ensure_replaceable_journal(1000, 0o600, 1000).is_ok());
            assert!(ensure_replaceable_journal(1000, 0o600, 1001).is_err());
            assert!(ensure_replaceable_journal(1000, 0o400, 1000).is_err());
            assert!(ensure_replaceable_journal(1000, 0o200, 1000).is_err());
            assert!(validate_existing_lock_unix(1, 1000, 0o600, 1000).is_ok());
            assert!(validate_existing_lock_unix(1, 1000, 0o640, 1000).is_ok());
            assert!(validate_existing_lock_unix(2, 1000, 0o600, 1000).is_err());
            assert!(validate_existing_lock_unix(1, 1000, 0o600, 1001).is_err());
            assert!(validate_existing_lock_unix(1, 1000, 0o400, 1000).is_err());
            assert!(validate_existing_lock_unix(1, 1000, 0o200, 1000).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn existing_lock_sidecar_preserves_permissions_and_rejects_hard_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let lock = lock_sidecar_path(&j);
        fs::write(&lock, "").unwrap();
        fs::set_permissions(&lock, fs::Permissions::from_mode(0o640)).unwrap();
        let guard = JournalLock::acquire(&j).unwrap();
        drop(guard);
        assert_eq!(
            fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
            0o640
        );

        let other = dir.join("other.txt");
        fs::write(&other, "keep").unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o644)).unwrap();
        let j2 = dir.join("signoff2.jsonl");
        let lock2 = lock_sidecar_path(&j2);
        fs::hard_link(&other, &lock2).unwrap();
        let err = JournalLock::acquire(&j2).err().unwrap();
        assert!(err.contains("hard-linked"), "{err}");
        assert_eq!(
            fs::metadata(&other).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(
            fs::metadata(&lock2).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_read_only_and_write_only_existing_journals_without_widening() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let j = dir.join("signoff.jsonl");
        let art = dir.join("art.json");
        fs::write(
            &art,
            r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
        )
        .unwrap();
        record_event(&req(&j, &art, "e1", SignoffStatus::Draft, None)).unwrap();
        let journal_before = fs::read_to_string(&j).unwrap();
        fs::set_permissions(&j, fs::Permissions::from_mode(0o400)).unwrap();
        let err = record_event(&req(&j, &art, "e2", SignoffStatus::Reviewed, None)).unwrap_err();
        assert!(err.contains("owner read/write"), "{err}");
        assert_eq!(
            fs::metadata(&j).unwrap().permissions().mode() & 0o777,
            0o400
        );
        assert_eq!(fs::read_to_string(&j).unwrap(), journal_before);
        fs::set_permissions(&j, fs::Permissions::from_mode(0o200)).unwrap();
        let err_wo = write_journal_atomic(&j, b"should-not-replace\n").unwrap_err();
        assert!(err_wo.contains("owner read/write"), "{err_wo}");
        assert_eq!(
            fs::metadata(&j).unwrap().permissions().mode() & 0o777,
            0o200
        );
        fs::set_permissions(&j, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read_to_string(&j).unwrap(), journal_before);
    }

    #[test]
    fn verify_flags_unresolved_hold_on_approved_artifact() {
        let dir = TempDir::new();
        let hold_art = dir.join("hold.json");
        fs::write(
            &hold_art,
            r#"{"status":"REVIEW","findings":[{"code":"HOLD_UNRECONCILED_BANK"}]}"#,
        )
        .unwrap();
        let j2 = dir.join("j2.jsonl");
        let sha = crate::sha256(&fs::read(&hold_art).unwrap());
        let make = |seq, id: &str, prev: &str, status| {
            let mut ev = SignoffEvent {
                schema_version: 1,
                event_id: id.into(),
                seq,
                prev_hash: prev.into(),
                artifact_id: "h1".into(),
                artifact_sha256: sha.clone(),
                status,
                practitioner: "p1".into(),
                timestamp: "2026-10-15".into(),
                note: None,
                supersedes_event_id: None,
                event_hash: String::new(),
            };
            ev.event_hash = compute_event_hash(&ev);
            ev
        };
        let e1 = make(1, "d1", GENESIS_HASH, SignoffStatus::Draft);
        let e2 = make(2, "d2", &e1.event_hash, SignoffStatus::Reviewed);
        let e3 = make(3, "d3", &e2.event_hash, SignoffStatus::Approved);
        fs::write(
            &j2,
            [e1, e2, e3]
                .iter()
                .map(|e| pyjson::dumps(&event_to_json(e), true))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();
        let (vh, okh) = verify_journal(&j2, &hold_art, "h1", None).unwrap();
        assert!(!okh);
        assert!(
            vh.at("reason")
                .as_pystr()
                .unwrap()
                .to_utf8()
                .unwrap()
                .contains("HOLD_UNRECONCILED_BANK")
        );
    }
}
