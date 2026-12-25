// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Line-pinned exception task ledger with principal-bound segregation of duties,
//! HMAC-SHA256 approval MAC verification, crash-safe OS-kernel file locking and
//! atomic CAS (`expected_version`) persistence.

use crate::{
    Result, audit_log,
    pyjson::{self, Json},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub const SCHEMA_VERSION: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    ToDo,
    InProgress,
    WaitingOnClient,
    InReview,
    Done,
    Skipped,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToDo => "to_do",
            Self::InProgress => "in_progress",
            Self::WaitingOnClient => "waiting_on_client",
            Self::InReview => "in_review",
            Self::Done => "done",
            Self::Skipped => "skipped",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "to_do" => Ok(Self::ToDo),
            "in_progress" => Ok(Self::InProgress),
            "waiting_on_client" => Ok(Self::WaitingOnClient),
            "in_review" => Ok(Self::InReview),
            "done" => Ok(Self::Done),
            "skipped" => Ok(Self::Skipped),
            _ => Err(format!("invalid exception task state '{raw}'")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExceptionTask {
    pub task_id: String,
    pub opaque_ref: String,
    pub state: TaskState,
    pub preparer_principal: String,
    pub assignee_principal: String,
    pub reviewer_principal: Option<String>,
    pub source_ref: String,
    pub proposed_treatment: String,
    pub rationale: String,
    pub decision_owner: String,
    pub requires_review: bool,
    pub approved_by_principal: Option<String>,
    pub approved_at: Option<String>,
    pub approval_mac: Option<String>,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExceptionLedger {
    pub schema_version: u64,
    pub ledger_version: u64,
    pub entity_id: String,
    pub tasks: Vec<ExceptionTask>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignoffViolation {
    pub code: &'static str,
    pub task_id: String,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct PrincipalKeyring {
    hmac_key: Vec<u8>,
    hashes: BTreeMap<String, String>,
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn validate_principal_id(id: &str, field: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
    if !ok {
        return Err(format!("field '{field}' must be a lowercase principal id"));
    }
    Ok(())
}

impl PrincipalKeyring {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| format!("cannot read keyring: {e}"))?;
        let doc = pyjson::loads(&raw).map_err(|e| format!("invalid keyring JSON: {e:?}"))?;
        let hmac_key = req_str(&doc, "hmac_key")?;
        if hmac_key.len() < 16 {
            return Err("keyring 'hmac_key' must be at least 16 bytes".into());
        }
        let map = doc
            .get("principals")
            .and_then(Json::as_object)
            .ok_or("keyring must contain a 'principals' object")?;
        let mut hashes = BTreeMap::new();
        for (k, v) in map {
            let id = k.to_utf8().ok_or("keyring principal ID must be UTF-8")?;
            validate_principal_id(&id, "keyring_principal")?;
            let hash = v
                .as_pystr()
                .and_then(|s| s.to_utf8())
                .ok_or("keyring hash must be a UTF-8 string")?;
            hashes.insert(id, hash);
        }
        Ok(Self {
            hmac_key: hmac_key.into_bytes(),
            hashes,
        })
    }

    pub fn hmac_key(&self) -> &[u8] {
        &self.hmac_key
    }

    pub fn has_principal(&self, id: &str) -> bool {
        !id.is_empty() && self.hashes.contains_key(id)
    }

    pub fn authenticate(&self, token: &str) -> Result<String> {
        let (principal, secret) = token
            .split_once(':')
            .ok_or("invalid actor token format; expected '<principal_id>:<secret>'")?;
        if principal.is_empty() || secret.is_empty() {
            return Err("actor token principal and secret must be non-empty".into());
        }
        let expected = self
            .hashes
            .get(principal)
            .ok_or_else(|| format!("unknown principal '{principal}'"))?;
        let actual = crate::sha256(secret.as_bytes());
        if !ct_eq(actual.as_bytes(), expected.as_bytes()) {
            return Err(format!("authentication failed for principal '{principal}'"));
        }
        Ok(principal.to_string())
    }
}

/// Loads an actor token from an environment variable or file (never from CLI argv).
pub fn load_actor_token(env_var: Option<&str>, file_path: Option<&Path>) -> Result<String> {
    let raw = match (env_var, file_path) {
        (Some(var), None) => std::env::var(var)
            .map_err(|_| format!("actor token environment variable '{var}' is not set"))?,
        (None, Some(path)) => {
            fs::read_to_string(path).map_err(|e| format!("cannot read actor token file: {e}"))?
        }
        (Some(_), Some(_)) => {
            return Err("specify either --actor-token-env or --actor-token-file, not both".into());
        }
        (None, None) => {
            return Err(
                "missing actor credentials: pass --actor-token-env or --actor-token-file".into(),
            );
        }
    };
    let trimmed = raw.trim_end_matches(['\r', '\n']).to_string();
    if trimmed.is_empty() {
        return Err("actor token must not be empty".into());
    }
    Ok(trimmed)
}

/// Crash-safe OS-kernel exclusive advisory lock on `<ledger_path>.lock`.
struct LedgerLock(#[allow(dead_code)] File);

impl LedgerLock {
    fn acquire(ledger_path: &Path) -> Result<Self> {
        let lock_path = PathBuf::from(format!("{}.lock", ledger_path.display()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("cannot open ledger lock file: {e}"))?;
        file.try_lock().map_err(|e| {
            format!("cannot acquire exclusive ledger lock (concurrent writer?): {e}")
        })?;
        Ok(Self(file))
    }
}

fn opt_str_json(opt: Option<&str>) -> Json {
    match opt {
        Some(s) => Json::str(s),
        None => Json::Null,
    }
}

fn req_str(obj: &Json, key: &str) -> Result<String> {
    obj.get(key)
        .and_then(Json::as_pystr)
        .and_then(|s| s.to_utf8())
        .ok_or_else(|| format!("exception ledger missing string field '{key}'"))
}

fn opt_str(obj: &Json, key: &str) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s.to_utf8().ok_or("field must be UTF-8")?)),
        _ => Err(format!("field '{key}' must be string or null")),
    }
}

fn req_u64(obj: &Json, key: &str) -> Result<u64> {
    obj.get(key)
        .and_then(Json::as_plain_int)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| format!("exception ledger missing non-negative integer '{key}'"))
}

/// The MAC an approval records: it covers every field of `task` but itself.
pub fn compute_approval_mac(
    hmac_key: &[u8],
    schema_version: u64,
    entity_id: &str,
    task: &ExceptionTask,
) -> Result<String> {
    approval_macs(hmac_key, schema_version, entity_id, task).map(|[current, _]| current)
}

/// The MACs that verify an approval of `task`: the current one, then the one
/// earlier versions recorded, which omits the last 5 fields. Each payload opens
/// with its own version, so neither MAC can stand in for the other without the
/// key. The current payload is JSON because free text may hold any separator.
fn approval_macs(
    hmac_key: &[u8],
    schema_version: u64,
    entity_id: &str,
    task: &ExceptionTask,
) -> Result<[String; 2]> {
    let approved_by = task
        .approved_by_principal
        .as_deref()
        .ok_or("cannot compute approval MAC without approved_by_principal")?;
    let approved_at = task
        .approved_at
        .as_deref()
        .ok_or("cannot compute approval MAC without approved_at")?;
    let fields = Json::Array(vec![
        Json::Int(schema_version.into()),
        Json::str(entity_id),
        Json::str(&task.task_id),
        Json::str(&task.opaque_ref),
        Json::str(&task.preparer_principal),
        Json::str(&task.assignee_principal),
        opt_str_json(task.reviewer_principal.as_deref()),
        Json::str(approved_by),
        Json::str(task.state.as_str()),
        Json::Int(task.version.into()),
        Json::str(approved_at),
        Json::str(&task.source_ref),
        Json::str(&task.proposed_treatment),
        Json::str(&task.rationale),
        Json::str(&task.decision_owner),
        Json::Bool(task.requires_review),
    ]);
    let current = format!(
        "arp:exception-approval:v2\0{}",
        pyjson::dumps(&fields, false)
    );
    let reviewer = task.reviewer_principal.as_deref().unwrap_or("");
    let earlier = format!(
        "arp:exception-approval:v1\0{schema_version}\0{entity_id}\0{}\0{}\0{}\0{}\0{reviewer}\0{approved_by}\0{}\0{}\0{approved_at}",
        task.task_id,
        task.opaque_ref,
        task.preparer_principal,
        task.assignee_principal,
        task.state.as_str(),
        task.version
    );
    Ok([current, earlier].map(|payload| audit_log::hmac_sha256(hmac_key, payload.as_bytes())))
}

impl ExceptionTask {
    fn to_json(&self) -> Json {
        Json::object([
            ("task_id", Json::str(&self.task_id)),
            ("opaque_ref", Json::str(&self.opaque_ref)),
            ("state", Json::str(self.state.as_str())),
            ("preparer_principal", Json::str(&self.preparer_principal)),
            ("assignee_principal", Json::str(&self.assignee_principal)),
            (
                "reviewer_principal",
                opt_str_json(self.reviewer_principal.as_deref()),
            ),
            ("source_ref", Json::str(&self.source_ref)),
            ("proposed_treatment", Json::str(&self.proposed_treatment)),
            ("rationale", Json::str(&self.rationale)),
            ("decision_owner", Json::str(&self.decision_owner)),
            ("requires_review", Json::Bool(self.requires_review)),
            (
                "approved_by_principal",
                opt_str_json(self.approved_by_principal.as_deref()),
            ),
            ("approved_at", opt_str_json(self.approved_at.as_deref())),
            ("approval_mac", opt_str_json(self.approval_mac.as_deref())),
            ("version", Json::Int(num_bigint::BigInt::from(self.version))),
        ])
    }

    fn from_json(obj: &Json) -> Result<Self> {
        Ok(Self {
            task_id: req_str(obj, "task_id")?,
            opaque_ref: req_str(obj, "opaque_ref")?,
            state: TaskState::parse(&req_str(obj, "state")?)?,
            preparer_principal: req_str(obj, "preparer_principal")?,
            assignee_principal: req_str(obj, "assignee_principal")?,
            reviewer_principal: opt_str(obj, "reviewer_principal")?,
            source_ref: req_str(obj, "source_ref")?,
            proposed_treatment: req_str(obj, "proposed_treatment")?,
            rationale: req_str(obj, "rationale")?,
            decision_owner: req_str(obj, "decision_owner")?,
            requires_review: obj
                .get("requires_review")
                .and_then(Json::as_bool)
                .ok_or("missing boolean 'requires_review'")?,
            approved_by_principal: opt_str(obj, "approved_by_principal")?,
            approved_at: opt_str(obj, "approved_at")?,
            approval_mac: opt_str(obj, "approval_mac")?,
            version: req_u64(obj, "version")?,
        })
    }
}

fn random_hex_8() -> String {
    let mut buf = [0u8; 4];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

impl ExceptionLedger {
    pub fn to_json(&self) -> Json {
        Json::object([
            (
                "schema_version",
                Json::Int(num_bigint::BigInt::from(self.schema_version)),
            ),
            (
                "ledger_version",
                Json::Int(num_bigint::BigInt::from(self.ledger_version)),
            ),
            ("entity_id", Json::str(&self.entity_id)),
            (
                "tasks",
                Json::Array(self.tasks.iter().map(ExceptionTask::to_json).collect()),
            ),
        ])
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| format!("cannot read ledger: {e}"))?;
        let doc = pyjson::loads(&raw).map_err(|e| format!("invalid ledger JSON: {e:?}"))?;
        let tasks_json = doc
            .get("tasks")
            .and_then(Json::as_array)
            .ok_or("exception ledger missing 'tasks' array")?;
        let mut tasks = Vec::with_capacity(tasks_json.len());
        for item in tasks_json {
            tasks.push(ExceptionTask::from_json(item)?);
        }
        let entity_id = req_str(&doc, "entity_id")?;
        audit_log::validate_prefixed_opaque(&entity_id, "ent_", "entity_id")?;
        Ok(Self {
            schema_version: req_u64(&doc, "schema_version")?,
            ledger_version: req_u64(&doc, "ledger_version")?,
            entity_id,
            tasks,
        })
    }

    fn io_err(e: std::io::Error) -> String {
        format!("ledger I/O error: {e}")
    }

    fn save_atomic(&self, path: &Path) -> Result<()> {
        let tmp = PathBuf::from(format!("{}.tmp.{}", path.display(), random_hex_8()));
        let content = format!("{}\n", pyjson::dumps(&self.to_json(), true));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(Self::io_err)?;
        file.write_all(content.as_bytes()).map_err(Self::io_err)?;
        file.sync_all().map_err(Self::io_err)?;
        drop(file);
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            Self::io_err(e)
        })
    }
}

pub fn init_ledger(path: &Path, entity_id: &str) -> Result<ExceptionLedger> {
    audit_log::validate_prefixed_opaque(entity_id, "ent_", "entity_id")?;
    let _lock = LedgerLock::acquire(path)?;
    if path.exists() {
        return Err("exception ledger already exists".into());
    }
    let ledger = ExceptionLedger {
        schema_version: SCHEMA_VERSION,
        ledger_version: 1,
        entity_id: entity_id.to_string(),
        tasks: Vec::new(),
    };
    ledger.save_atomic(path)?;
    Ok(ledger)
}

pub struct NewTask<'a> {
    pub task_id: &'a str,
    pub opaque_ref: &'a str,
    pub assignee_principal: &'a str,
    pub reviewer_principal: Option<&'a str>,
    pub source_ref: &'a str,
    pub proposed_treatment: &'a str,
    pub rationale: &'a str,
    pub decision_owner: &'a str,
    pub requires_review: bool,
}

fn validate_new_task(
    preparer: &str,
    keyring: &PrincipalKeyring,
    input: &NewTask<'_>,
) -> Result<()> {
    audit_log::validate_opaque_token(input.task_id, "task_id")?;
    audit_log::validate_opaque_token(input.opaque_ref, "opaque_ref")?;
    audit_log::validate_source_ref(input.source_ref)?;
    audit_log::reject_text_pii(input.proposed_treatment, "proposed_treatment")?;
    audit_log::reject_text_pii(input.rationale, "rationale")?;
    if !keyring.has_principal(input.assignee_principal) {
        return Err(format!(
            "unregistered assignee principal '{}'",
            input.assignee_principal
        ));
    }
    if !keyring.has_principal(input.decision_owner) {
        return Err(format!(
            "unregistered decision_owner principal '{}'",
            input.decision_owner
        ));
    }
    if input.requires_review && input.decision_owner == preparer {
        return Err("segregation of duties violation: decision_owner cannot be preparer when review is required".into());
    }
    if let Some(rev) = input.reviewer_principal {
        if !keyring.has_principal(rev) {
            return Err(format!("unregistered reviewer principal '{rev}'"));
        }
        if rev == preparer || rev == input.assignee_principal {
            return Err(
                "segregation of duties violation: reviewer cannot be preparer or assignee".into(),
            );
        }
    }
    Ok(())
}

pub fn create_task(
    path: &Path,
    keyring: &PrincipalKeyring,
    actor_token: &str,
    expected_version: u64,
    input: &NewTask<'_>,
) -> Result<ExceptionLedger> {
    let preparer = keyring.authenticate(actor_token)?;
    validate_new_task(&preparer, keyring, input)?;
    let _lock = LedgerLock::acquire(path)?;
    let mut ledger = ExceptionLedger::load(path)?;
    if ledger.ledger_version != expected_version {
        return Err(format!(
            "CAS version conflict: expected {}, actual {}",
            expected_version, ledger.ledger_version
        ));
    }
    if ledger.tasks.iter().any(|t| t.task_id == input.task_id) {
        return Err(format!("duplicate task_id '{}'", input.task_id));
    }
    let next_ver = ledger
        .ledger_version
        .checked_add(1)
        .ok_or("ledger version overflow")?;
    ledger.tasks.push(ExceptionTask {
        task_id: input.task_id.to_string(),
        opaque_ref: input.opaque_ref.to_string(),
        state: TaskState::ToDo,
        preparer_principal: preparer,
        assignee_principal: input.assignee_principal.to_string(),
        reviewer_principal: input.reviewer_principal.map(str::to_owned),
        source_ref: input.source_ref.to_string(),
        proposed_treatment: input.proposed_treatment.to_string(),
        rationale: input.rationale.to_string(),
        decision_owner: input.decision_owner.to_string(),
        requires_review: input.requires_review,
        approved_by_principal: None,
        approved_at: None,
        approval_mac: None,
        version: 1,
    });
    ledger.ledger_version = next_ver;
    ledger.save_atomic(path)?;
    Ok(ledger)
}

/// The named task, if its IDs are ones an audit line can hold.
fn task_to_change<'a>(
    ledger: &'a mut ExceptionLedger,
    task_id: &str,
) -> Result<&'a mut ExceptionTask> {
    let task = ledger
        .tasks
        .iter_mut()
        .find(|t| t.task_id == task_id)
        .ok_or_else(|| format!("task '{task_id}' not found"))?;
    audit_log::validate_opaque_token(&task.task_id, "task_id")?;
    audit_log::validate_opaque_token(&task.opaque_ref, "opaque_ref")?;
    Ok(task)
}

fn transition_allowed(actor: &str, task: &ExceptionTask, to: TaskState) -> Result<()> {
    let ok = match (task.state, to) {
        (
            TaskState::ToDo,
            TaskState::InProgress
            | TaskState::WaitingOnClient
            | TaskState::InReview
            | TaskState::Skipped,
        )
        | (
            TaskState::InProgress,
            TaskState::WaitingOnClient | TaskState::InReview | TaskState::Skipped,
        )
        | (
            TaskState::WaitingOnClient,
            TaskState::InProgress | TaskState::InReview | TaskState::Skipped,
        ) => actor == task.preparer_principal || actor == task.assignee_principal,
        (TaskState::InReview, TaskState::InProgress) => {
            actor == task.preparer_principal || task.reviewer_principal.as_deref() == Some(actor)
        }
        _ => {
            return Err(format!(
                "invalid state transition from '{}' to '{}'",
                task.state.as_str(),
                to.as_str()
            ));
        }
    };
    if !ok {
        return Err(format!(
            "authorisation error: principal '{actor}' cannot perform this transition"
        ));
    }
    Ok(())
}

pub fn transition_task(
    path: &Path,
    keyring: &PrincipalKeyring,
    actor_token: &str,
    expected_version: u64,
    task_id: &str,
    next_state: TaskState,
) -> Result<ExceptionLedger> {
    let actor = keyring.authenticate(actor_token)?;
    if next_state == TaskState::Done {
        return Err(
            "direct mutation to 'done' is refused; submit to 'in_review' and use approve".into(),
        );
    }
    let _lock = LedgerLock::acquire(path)?;
    let mut ledger = ExceptionLedger::load(path)?;
    if ledger.ledger_version != expected_version {
        return Err(format!(
            "CAS version conflict: expected {}, actual {}",
            expected_version, ledger.ledger_version
        ));
    }
    let task = task_to_change(&mut ledger, task_id)?;
    transition_allowed(&actor, task, next_state)?;
    task.version = task.version.checked_add(1).ok_or("task version overflow")?;
    task.state = next_state;
    ledger.ledger_version = ledger
        .ledger_version
        .checked_add(1)
        .ok_or("ledger version overflow")?;
    ledger.save_atomic(path)?;
    Ok(ledger)
}

fn verify_approver(task: &ExceptionTask, reviewer: &str) -> Result<()> {
    if task.state != TaskState::InReview {
        return Err(format!(
            "cannot approve task in state '{}'; task must be in 'in_review'",
            task.state.as_str()
        ));
    }
    if reviewer == task.preparer_principal || reviewer == task.assignee_principal {
        return Err(
            "segregation of duties violation: self-review by preparer or assignee is refused"
                .into(),
        );
    }
    if let Some(assigned_rev) = &task.reviewer_principal
        && assigned_rev != reviewer
    {
        return Err(format!(
            "authorisation error: task assigned to reviewer '{assigned_rev}', not '{reviewer}'"
        ));
    }
    Ok(())
}

pub fn approve_task(
    path: &Path,
    keyring: &PrincipalKeyring,
    actor_token: &str,
    expected_version: u64,
    task_id: &str,
    approved_at: &str,
) -> Result<ExceptionLedger> {
    audit_log::validate_timestamp(approved_at)?;
    let reviewer = keyring.authenticate(actor_token)?;
    let _lock = LedgerLock::acquire(path)?;
    let mut ledger = ExceptionLedger::load(path)?;
    if ledger.ledger_version != expected_version {
        return Err(format!(
            "CAS version conflict: expected {expected_version}, actual {}",
            ledger.ledger_version
        ));
    }
    let (schema_ver, entity_id) = (ledger.schema_version, ledger.entity_id.clone());
    let task = task_to_change(&mut ledger, task_id)?;
    verify_approver(task, &reviewer)?;
    task.state = TaskState::Done;
    task.approved_by_principal = Some(reviewer);
    task.approved_at = Some(approved_at.to_string());
    task.version = task.version.checked_add(1).ok_or("task version overflow")?;
    task.approval_mac = Some(compute_approval_mac(
        keyring.hmac_key(),
        schema_ver,
        &entity_id,
        task,
    )?);
    ledger.ledger_version = ledger
        .ledger_version
        .checked_add(1)
        .ok_or("ledger version overflow")?;
    ledger.save_atomic(path)?;
    Ok(ledger)
}

fn check_done_or_pending(
    ledger: &ExceptionLedger,
    t: &ExceptionTask,
    keyring: &PrincipalKeyring,
    violations: &mut Vec<SignoffViolation>,
) {
    if t.state == TaskState::Done {
        let mac_ok = t.approval_mac.as_deref().is_some_and(|mac| {
            approval_macs(
                keyring.hmac_key(),
                ledger.schema_version,
                &ledger.entity_id,
                t,
            )
            .is_ok_and(|macs| macs.iter().any(|exp| ct_eq(mac.as_bytes(), exp.as_bytes())))
        });
        if !mac_ok {
            violations.push(SignoffViolation {
                code: "INVALID_APPROVAL_MAC",
                task_id: t.task_id.clone(),
                message: "Done task has missing or invalid HMAC-SHA256 approval MAC.".into(),
            });
        }
        if let (Some(rev), Some(app)) = (&t.reviewer_principal, &t.approved_by_principal)
            && rev != app
        {
            violations.push(SignoffViolation {
                code: "REVIEWER_MISMATCH",
                task_id: t.task_id.clone(),
                message: "Approving principal does not match assigned reviewer.".into(),
            });
        }
    } else if t.state != TaskState::Skipped || t.requires_review || !t.proposed_treatment.is_empty()
    {
        violations.push(SignoffViolation {
            code: "EXCEPTION_SIGN_OFF_MISSING",
            task_id: t.task_id.clone(),
            message: format!(
                "Exception task is '{}' and lacks independent sign-off.",
                t.state.as_str()
            ),
        });
    }
    // Only an approval sets these fields, and it makes the task done, so a task
    // in another state that holds one was edited.
    if t.state != TaskState::Done
        && (t.approved_by_principal.is_some()
            || t.approved_at.is_some()
            || t.approval_mac.is_some())
    {
        violations.push(SignoffViolation {
            code: "INVALID_APPROVAL_MAC",
            task_id: t.task_id.clone(),
            message: "Task holds approval fields but is not done.".into(),
        });
    }
}

fn check_task_signoff(
    ledger: &ExceptionLedger,
    t: &ExceptionTask,
    keyring: &PrincipalKeyring,
    violations: &mut Vec<SignoffViolation>,
) {
    if t.version == 0 || t.version > ledger.ledger_version {
        violations.push(SignoffViolation {
            code: "LEDGER_VERSION_INCONSISTENT",
            task_id: t.task_id.clone(),
            message: "Task version is out of range for ledger_version.".into(),
        });
    }
    if !keyring.has_principal(&t.preparer_principal)
        || !keyring.has_principal(&t.assignee_principal)
        || !keyring.has_principal(&t.decision_owner)
        || t.reviewer_principal
            .as_deref()
            .is_some_and(|r| !keyring.has_principal(r))
        || t.approved_by_principal
            .as_deref()
            .is_some_and(|a| !keyring.has_principal(a))
    {
        violations.push(SignoffViolation {
            code: "UNREGISTERED_PRINCIPAL",
            task_id: t.task_id.clone(),
            message: "Task references an empty or unregistered principal.".into(),
        });
    }
    check_done_or_pending(ledger, t, keyring, violations);
    let sod_bad = t
        .approved_by_principal
        .as_deref()
        .is_some_and(|a| a == t.preparer_principal || a == t.assignee_principal)
        || t.reviewer_principal
            .as_deref()
            .is_some_and(|r| r == t.preparer_principal || r == t.assignee_principal)
        || (t.requires_review && t.decision_owner == t.preparer_principal);
    if sod_bad {
        violations.push(SignoffViolation {
            code: "SEGREGATION_OF_DUTIES_VIOLATION",
            task_id: t.task_id.clone(),
            message: "Preparer/assignee and reviewer/owner principals must be distinct.".into(),
        });
    }
}

pub fn verify_signoff(
    ledger: &ExceptionLedger,
    keyring: &PrincipalKeyring,
) -> Vec<SignoffViolation> {
    let mut violations = Vec::new();
    if ledger.schema_version != SCHEMA_VERSION {
        violations.push(SignoffViolation {
            code: "UNSUPPORTED_SCHEMA_VERSION",
            task_id: String::new(),
            message: format!(
                "Unsupported exception ledger schema_version {}.",
                ledger.schema_version
            ),
        });
    }
    if ledger.ledger_version == 0 {
        violations.push(SignoffViolation {
            code: "LEDGER_VERSION_INCONSISTENT",
            task_id: String::new(),
            message: "Ledger version must be >= 1.".into(),
        });
    }
    let mut seen = BTreeSet::new();
    for t in &ledger.tasks {
        if !seen.insert(t.task_id.as_str()) {
            violations.push(SignoffViolation {
                code: "DUPLICATE_TASK_ID",
                task_id: t.task_id.clone(),
                message: "Duplicate task_id in exception ledger.".into(),
            });
        }
        check_task_signoff(ledger, t, keyring, &mut violations);
    }
    violations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn make_keyring(dir: &TempDir) -> (PathBuf, PrincipalKeyring) {
        let path = dir.join("keyring.json");
        let doc = Json::object([
            ("hmac_key", Json::str("test-hmac-key-material-32-bytes!")),
            (
                "principals",
                Json::object([
                    ("prep_a1", Json::str(&crate::sha256(b"secret-a1"))),
                    ("rev_b1", Json::str(&crate::sha256(b"secret-b1"))),
                    ("rev_c1", Json::str(&crate::sha256(b"secret-c1"))),
                ]),
            ),
        ]);
        fs::write(&path, pyjson::dumps(&doc, true)).unwrap();
        let kr = PrincipalKeyring::load(&path).unwrap();
        (path, kr)
    }

    fn sample_new_task() -> NewTask<'static> {
        NewTask {
            task_id: "ex_000000000000000a",
            opaque_ref: "acc_000000000000000a",
            assignee_principal: "prep_a1",
            reviewer_principal: Some("rev_b1"),
            source_ref: "tb:2026-10:400",
            proposed_treatment: "reclassify software licence to prepayment",
            rationale: "12-month annual subscription",
            decision_owner: "rev_b1",
            requires_review: true,
        }
    }

    #[test]
    fn enforces_token_loading_and_auth() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let tok_file = dir.join("tok.txt");
        fs::write(&tok_file, "prep_a1:secret-a1\n").unwrap();
        assert_eq!(
            load_actor_token(None, Some(&tok_file)).unwrap(),
            "prep_a1:secret-a1"
        );
        assert!(load_actor_token(Some("ARP_TEST_MISSING_ENV_XYZ"), None).is_err());
        assert!(load_actor_token(Some("X"), Some(&tok_file)).is_err());
        assert!(load_actor_token(None, None).is_err());
        let empty_tok = dir.join("empty.txt");
        fs::write(&empty_tok, "\n").unwrap();
        assert!(load_actor_token(None, Some(&empty_tok)).is_err());
        for bad in ["badformat", ":secret", "ghost:secret", "prep_a1:wrong"] {
            assert!(kr.authenticate(bad).is_err());
        }
    }

    #[test]
    fn enforces_create_validation() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let p = dir.join("exceptions.json");
        assert_eq!(
            init_ledger(&p, "ent_000000000000000a")
                .unwrap()
                .ledger_version,
            1
        );
        assert!(init_ledger(&p, "ent_000000000000000a").is_err());
        let t = sample_new_task();
        let bads = [
            NewTask {
                reviewer_principal: Some("prep_a1"),
                ..t
            },
            NewTask {
                decision_owner: "prep_a1",
                ..t
            },
            NewTask {
                assignee_principal: "ghost",
                ..t
            },
            NewTask {
                decision_owner: "ghost",
                ..t
            },
            NewTask {
                reviewer_principal: Some("ghost"),
                ..t
            },
            NewTask {
                source_ref: "Alice Smith",
                ..t
            },
            NewTask {
                rationale: "Invoice for Alice Smith",
                ..t
            },
        ];
        for b in &bads {
            assert!(create_task(&p, &kr, "prep_a1:secret-a1", 1, b).is_err());
        }
    }

    #[test]
    fn enforces_cas_and_lock() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let p = dir.join("exceptions.json");
        init_ledger(&p, "ent_000000000000000a").unwrap();
        let t = sample_new_task();
        let l2 = create_task(&p, &kr, "prep_a1:secret-a1", 1, &t).unwrap();
        assert_eq!(
            verify_signoff(&l2, &kr)[0].code,
            "EXCEPTION_SIGN_OFF_MISSING"
        );
        assert!(create_task(&p, &kr, "prep_a1:secret-a1", 1, &t).is_err());
        assert!(create_task(&p, &kr, "prep_a1:secret-a1", 2, &t).is_err());
        let _held = LedgerLock::acquire(&p).unwrap();
        assert!(
            transition_task(
                &p,
                &kr,
                "prep_a1:secret-a1",
                2,
                "ex_000000000000000a",
                TaskState::InReview
            )
            .is_err()
        );
    }

    #[test]
    fn enforces_roles_and_sod() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let p = dir.join("exceptions.json");
        init_ledger(&p, "ent_000000000000000a").unwrap();
        create_task(&p, &kr, "prep_a1:secret-a1", 1, &sample_new_task()).unwrap();
        let tr = |tok, v, st| transition_task(&p, &kr, tok, v, "ex_000000000000000a", st);
        let ap = |tok, v| {
            approve_task(
                &p,
                &kr,
                tok,
                v,
                "ex_000000000000000a",
                "2026-12-07T02:00:00Z",
            )
        };
        assert!(tr("rev_c1:secret-c1", 2, TaskState::InProgress).is_err());
        assert!(tr("prep_a1:secret-a1", 2, TaskState::Done).is_err());
        assert!(ap("rev_b1:secret-b1", 2).is_err());
        let l3 = tr("prep_a1:secret-a1", 2, TaskState::InProgress).unwrap();
        let l4 = tr("prep_a1:secret-a1", l3.ledger_version, TaskState::InReview).unwrap();
        let l4b = tr("rev_b1:secret-b1", l4.ledger_version, TaskState::InProgress).unwrap();
        let l4c = tr("prep_a1:secret-a1", l4b.ledger_version, TaskState::InReview).unwrap();
        assert!(ap("prep_a1:secret-a1", l4c.ledger_version).is_err());
        assert!(ap("rev_c1:secret-c1", l4c.ledger_version).is_err());
    }

    #[test]
    fn enforces_hmac_tamper_and_terminal_errors() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let p = dir.join("exceptions.json");
        init_ledger(&p, "ent_000000000000000a").unwrap();
        create_task(&p, &kr, "prep_a1:secret-a1", 1, &sample_new_task()).unwrap();
        let l3 = transition_task(
            &p,
            &kr,
            "prep_a1:secret-a1",
            2,
            "ex_000000000000000a",
            TaskState::InReview,
        )
        .unwrap();
        let l4 = approve_task(
            &p,
            &kr,
            "rev_b1:secret-b1",
            l3.ledger_version,
            "ex_000000000000000a",
            "2026-12-07T02:00:00Z",
        )
        .unwrap();
        assert!(verify_signoff(&l4, &kr).is_empty());
        let edits: [fn(&mut ExceptionTask); 6] = [
            |t| t.opaque_ref = "acc_000000000000000b".into(),
            |t| t.source_ref = "tb:2026-10:401".into(),
            |t| t.proposed_treatment = "expense".into(),
            |t| t.rationale = "immaterial".into(),
            |t| t.decision_owner = "rev_c1".into(),
            |t| t.requires_review = false,
        ];
        for edit in edits {
            let mut tampered = l4.clone();
            edit(&mut tampered.tasks[0]);
            let found = verify_signoff(&tampered, &kr);
            assert_eq!((found.len(), found[0].code), (1, "INVALID_APPROVAL_MAC"));
        }
        let tr =
            |v, id| transition_task(&p, &kr, "prep_a1:secret-a1", v, id, TaskState::InProgress);
        let ap = |v, id| approve_task(&p, &kr, "rev_b1:secret-b1", v, id, "2026-12-07T02:00:00Z");
        assert!(
            tr(l4.ledger_version, "ex_000000000000000a").is_err()
                && tr(1, "ex_000000000000000a").is_err()
        );
        assert!(
            ap(1, "ex_000000000000000a").is_err()
                && tr(l4.ledger_version, "ex_00000000000000ff").is_err()
        );
        assert!(ap(l4.ledger_version, "ex_00000000000000ff").is_err());
    }

    /// The task `review-ready` tests with the same MACs.
    fn approved_task() -> ExceptionTask {
        ExceptionTask {
            preparer_principal: "prep_a".into(),
            assignee_principal: "prep_a".into(),
            reviewer_principal: Some("rev_b".into()),
            source_ref: "tb:1".into(),
            proposed_treatment: "Accrue \"caf\u{e9}\" costs".into(),
            rationale: "Cut-off".into(),
            decision_owner: "rev_b".into(),
            requires_review: true,
            approved_by_principal: Some("rev_b".into()),
            approved_at: Some("2026-12-07T01:02:03Z".into()),
            version: 2,
            ..sample_done_task()
        }
    }

    #[test]
    fn an_approval_keeps_its_mac_and_an_earlier_one_keeps_its_cover() {
        const CURRENT: &str = "cc5b3298b6322ef7a946c86649a0a1a9dffa84b4bdcbb357e3402d5da3d918b2";
        const EARLIER: &str = "746badad0bb137109431c2f655822d69724e27746932d7ad95822753008e0614";
        let keyring = PrincipalKeyring {
            hmac_key: b"test-hmac-key-material-32-bytes!".to_vec(),
            hashes: ["prep_a", "rev_b"]
                .map(|id| (id.to_owned(), String::new()))
                .into(),
        };
        let task = approved_task();
        assert_eq!(
            compute_approval_mac(keyring.hmac_key(), 1, "ent_000000000000000a", &task).unwrap(),
            CURRENT
        );
        let accepted = |mac: &str, edit: fn(&mut ExceptionTask)| {
            let mut task = ExceptionTask {
                approval_mac: Some(mac.into()),
                ..task.clone()
            };
            edit(&mut task);
            let ledger = ExceptionLedger {
                schema_version: 1,
                ledger_version: 3,
                entity_id: "ent_000000000000000a".into(),
                tasks: vec![task],
            };
            verify_signoff(&ledger, &keyring).is_empty()
        };
        assert!(accepted(CURRENT, |_| ()) && accepted(EARLIER, |_| ()));
        // An earlier approval never covered the treatment; a current one cannot
        // be passed off as an earlier one to shed that cover.
        assert!(accepted(EARLIER, |t| t.proposed_treatment = "Expense".into()));
        assert!(!accepted(CURRENT, |t| t.proposed_treatment = "Expense".into()));
        assert!(!accepted(EARLIER, |t| t.opaque_ref = "acc_000000000000000b".into()));
    }

    #[test]
    fn a_task_that_is_not_done_may_not_hold_an_approval() {
        let keyring = PrincipalKeyring {
            hmac_key: b"test-hmac-key-material-32-bytes!".to_vec(),
            hashes: ["prep_a", "rev_b"]
                .map(|id| (id.to_owned(), String::new()))
                .into(),
        };
        let skipped = ExceptionTask {
            state: TaskState::Skipped,
            requires_review: false,
            proposed_treatment: String::new(),
            approved_by_principal: None,
            approved_at: None,
            approval_mac: None,
            ..approved_task()
        };
        let codes = |task: ExceptionTask| -> Vec<&str> {
            let ledger = ExceptionLedger {
                schema_version: 1,
                ledger_version: 3,
                entity_id: "ent_000000000000000a".into(),
                tasks: vec![task],
            };
            let found = verify_signoff(&ledger, &keyring);
            found.into_iter().map(|violation| violation.code).collect()
        };
        assert!(codes(skipped.clone()).is_empty());
        let approval: [fn(&mut ExceptionTask); 3] = [
            |t| t.approved_by_principal = Some("rev_b".into()),
            |t| t.approved_at = Some("2026-12-07T01:02:03Z".into()),
            |t| t.approval_mac = Some("bad".into()),
        ];
        for set in approval {
            let mut task = skipped.clone();
            set(&mut task);
            assert_eq!(codes(task), ["INVALID_APPROVAL_MAC"]);
        }
        let mut to_do = skipped;
        to_do.state = TaskState::ToDo;
        to_do.approved_by_principal = Some("rev_b".into());
        assert_eq!(
            codes(to_do),
            ["EXCEPTION_SIGN_OFF_MISSING", "INVALID_APPROVAL_MAC"]
        );
    }

    fn sample_done_task() -> ExceptionTask {
        ExceptionTask {
            task_id: "ex_000000000000000a".into(),
            opaque_ref: "acc_000000000000000a".into(),
            state: TaskState::Done,
            preparer_principal: "prep_a1".into(),
            assignee_principal: "prep_a1".into(),
            reviewer_principal: Some("rev_b1".into()),
            source_ref: "tb:1".into(),
            proposed_treatment: String::new(),
            rationale: "ok".into(),
            decision_owner: "rev_b1".into(),
            requires_review: false,
            approved_by_principal: Some("rev_c1".into()),
            approved_at: Some("2026-12-07T02:00:00Z".into()),
            approval_mac: Some("bad".into()),
            version: 0,
        }
    }

    #[test]
    fn verify_signoff_catches_schema_and_mismatch() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let t = sample_done_task();
        let t2 = ExceptionTask {
            preparer_principal: "ghost".into(),
            decision_owner: "ghost".into(),
            requires_review: true,
            ..t.clone()
        };
        let t3 = ExceptionTask {
            task_id: "ex_000000000000000b".into(),
            state: TaskState::Skipped,
            reviewer_principal: None,
            approved_by_principal: None,
            approved_at: None,
            approval_mac: None,
            version: 1,
            ..t.clone()
        };
        let ledger = ExceptionLedger {
            schema_version: 99,
            ledger_version: 0,
            entity_id: "ent_000000000000000a".into(),
            tasks: vec![t, t2, t3],
        };
        let codes: Vec<&str> = verify_signoff(&ledger, &kr)
            .into_iter()
            .map(|v| v.code)
            .collect();
        for exp in [
            "UNSUPPORTED_SCHEMA_VERSION",
            "LEDGER_VERSION_INCONSISTENT",
            "DUPLICATE_TASK_ID",
            "INVALID_APPROVAL_MAC",
            "REVIEWER_MISMATCH",
            "UNREGISTERED_PRINCIPAL",
            "SEGREGATION_OF_DUTIES_VIOLATION",
        ] {
            assert!(codes.contains(&exp), "missing {exp}");
        }
    }

    #[test]
    fn task_state_round_trips() {
        assert!(TaskState::parse("invalid").is_err());
        for s in [
            "to_do",
            "in_progress",
            "waiting_on_client",
            "in_review",
            "done",
            "skipped",
        ] {
            assert_eq!(TaskState::parse(s).unwrap().as_str(), s);
        }
    }

    #[test]
    fn helpers_reject_bad_keyring_and_shapes() {
        assert!(!ct_eq(b"ab", b"abc"));
        let dir = TempDir::new();
        let short_kr = dir.join("short.json");
        fs::write(&short_kr, r#"{"hmac_key":"short","principals":{}}"#).unwrap();
        assert!(PrincipalKeyring::load(&short_kr).is_err());
        let no_p = dir.join("nop.json");
        fs::write(&no_p, r#"{"hmac_key":"long-enough-secret-key"}"#).unwrap();
        assert!(PrincipalKeyring::load(&no_p).is_err());
        assert!(req_str(&Json::object([]), "k").is_err());
        assert!(opt_str(&Json::object([("k", Json::int(1))]), "k").is_err());
        assert!(req_u64(&Json::object([]), "k").is_err());
        assert!(validate_principal_id("Bad!", "p").is_err());
        let empty = ExceptionLedger {
            schema_version: 1,
            ledger_version: 1,
            entity_id: "ent_000000000000000a".into(),
            tasks: Vec::new(),
        };
        assert!(empty.save_atomic(&dir.join("missing/ledger.json")).is_err());
        assert!(empty.save_atomic(&dir.0).is_err());
        assert!(LedgerLock::acquire(&dir.join("missing/ledger.json")).is_err());
        let (_, kr) = make_keyring(&dir);
        let lp = dir.join("no_rev.json");
        init_ledger(&lp, "ent_000000000000000a").unwrap();
        let nt = NewTask {
            reviewer_principal: None,
            ..sample_new_task()
        };
        assert!(create_task(&lp, &kr, "prep_a1:secret-a1", 1, &nt).is_ok());
    }
}
