// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Line-pinned exception task ledger with principal-bound segregation of duties,
//! lockfile concurrency control and atomic CAS (`expected_version`) persistence.

use crate::{
    Result,
    pyjson::{self, Json},
};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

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
    hashes: BTreeMap<String, String>,
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl PrincipalKeyring {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| format!("cannot read keyring: {e}"))?;
        let doc = pyjson::loads(&raw).map_err(|e| format!("invalid keyring JSON: {e:?}"))?;
        let map = doc
            .get("principals")
            .and_then(Json::as_object)
            .ok_or_else(|| "keyring must contain a 'principals' object".to_string())?;
        let mut hashes = BTreeMap::new();
        for (k, v) in map {
            let id = k.to_utf8().ok_or("keyring principal ID must be UTF-8")?;
            let hash = v
                .as_pystr()
                .and_then(|s| s.to_utf8())
                .ok_or("keyring hash must be a UTF-8 string")?;
            hashes.insert(id, hash);
        }
        Ok(Self { hashes })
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

struct LedgerLock(PathBuf);

impl LedgerLock {
    fn acquire(ledger_path: &Path) -> Result<Self> {
        let lock_path = PathBuf::from(format!("{}.lock", ledger_path.display()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|e| format!("cannot acquire ledger lock (concurrent writer?): {e}"))?;
        let _ = writeln!(file, "pid={}", std::process::id());
        Ok(Self(lock_path))
    }
}

impl Drop for LedgerLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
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
            ("version", Json::int(self.version as i64)),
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
            version: req_u64(obj, "version")?,
        })
    }
}

impl ExceptionLedger {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("schema_version", Json::int(self.schema_version as i64)),
            ("ledger_version", Json::int(self.ledger_version as i64)),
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
        Ok(Self {
            schema_version: req_u64(&doc, "schema_version")?,
            ledger_version: req_u64(&doc, "ledger_version")?,
            entity_id: req_str(&doc, "entity_id")?,
            tasks,
        })
    }

    fn io_err(e: std::io::Error) -> String {
        format!("ledger I/O error: {e}")
    }

    fn save_atomic(&self, path: &Path) -> Result<()> {
        let tmp = PathBuf::from(format!("{}.tmp.{}", path.display(), std::process::id()));
        let content = format!("{}\n", pyjson::dumps(&self.to_json(), true));
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(Self::io_err)?;
        file.write_all(content.as_bytes()).map_err(Self::io_err)?;
        file.sync_all().map_err(Self::io_err)?;
        drop(file);
        fs::rename(&tmp, path).map_err(Self::io_err)
    }
}

pub fn init_ledger(path: &Path, entity_id: &str) -> Result<ExceptionLedger> {
    if path.exists() {
        return Err("exception ledger already exists".into());
    }
    let _lock = LedgerLock::acquire(path)?;
    let ledger = ExceptionLedger {
        schema_version: 1,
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

pub fn create_task(
    path: &Path,
    keyring: &PrincipalKeyring,
    actor_token: &str,
    expected_version: u64,
    input: &NewTask<'_>,
) -> Result<ExceptionLedger> {
    let preparer = keyring.authenticate(actor_token)?;
    if let Some(rev) = input.reviewer_principal
        && (rev == preparer || rev == input.assignee_principal)
    {
        return Err(
            "segregation of duties violation: reviewer cannot be preparer or assignee".into(),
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
    if ledger.tasks.iter().any(|t| t.task_id == input.task_id) {
        return Err(format!("duplicate task_id '{}'", input.task_id));
    }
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
        version: 1,
    });
    ledger.ledger_version += 1;
    ledger.save_atomic(path)?;
    Ok(ledger)
}

fn transition_allowed(from: TaskState, to: TaskState) -> bool {
    matches!(
        (from, to),
        (
            TaskState::ToDo,
            TaskState::InProgress
                | TaskState::WaitingOnClient
                | TaskState::InReview
                | TaskState::Skipped
        ) | (
            TaskState::InProgress,
            TaskState::WaitingOnClient | TaskState::InReview | TaskState::Skipped
        ) | (
            TaskState::WaitingOnClient,
            TaskState::InProgress | TaskState::InReview | TaskState::Skipped
        ) | (TaskState::InReview, TaskState::InProgress)
    )
}

pub fn transition_task(
    path: &Path,
    keyring: &PrincipalKeyring,
    actor_token: &str,
    expected_version: u64,
    task_id: &str,
    next_state: TaskState,
) -> Result<ExceptionLedger> {
    let _actor = keyring.authenticate(actor_token)?;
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
    let task = ledger
        .tasks
        .iter_mut()
        .find(|t| t.task_id == task_id)
        .ok_or_else(|| format!("task '{task_id}' not found"))?;
    if !transition_allowed(task.state, next_state) {
        return Err(format!(
            "invalid state transition from '{}' to '{}'",
            task.state.as_str(),
            next_state.as_str()
        ));
    }
    task.state = next_state;
    task.version += 1;
    ledger.ledger_version += 1;
    ledger.save_atomic(path)?;
    Ok(ledger)
}

pub fn approve_task(
    path: &Path,
    keyring: &PrincipalKeyring,
    actor_token: &str,
    expected_version: u64,
    task_id: &str,
) -> Result<ExceptionLedger> {
    let reviewer = keyring.authenticate(actor_token)?;
    let _lock = LedgerLock::acquire(path)?;
    let mut ledger = ExceptionLedger::load(path)?;
    if ledger.ledger_version != expected_version {
        return Err(format!(
            "CAS version conflict: expected {}, actual {}",
            expected_version, ledger.ledger_version
        ));
    }
    let task = ledger
        .tasks
        .iter_mut()
        .find(|t| t.task_id == task_id)
        .ok_or_else(|| format!("task '{task_id}' not found"))?;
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
        && assigned_rev != &reviewer
    {
        return Err(format!(
            "authorisation error: task assigned to reviewer '{assigned_rev}', not '{reviewer}'"
        ));
    }
    task.state = TaskState::Done;
    task.approved_by_principal = Some(reviewer);
    task.version += 1;
    ledger.ledger_version += 1;
    ledger.save_atomic(path)?;
    Ok(ledger)
}

pub fn verify_signoff(ledger: &ExceptionLedger) -> Vec<SignoffViolation> {
    let mut violations = Vec::new();
    for t in &ledger.tasks {
        let gated = t.requires_review || !t.proposed_treatment.is_empty();
        if t.state == TaskState::Done && t.approved_by_principal.is_none() {
            violations.push(SignoffViolation {
                code: "APPROVAL_BYPASS_DETECTED",
                task_id: t.task_id.clone(),
                message: "Task is marked done without an authenticated reviewer approval.".into(),
            });
        } else if gated && (t.state != TaskState::Done || t.approved_by_principal.is_none()) {
            violations.push(SignoffViolation {
                code: "EXCEPTION_SIGN_OFF_MISSING",
                task_id: t.task_id.clone(),
                message: format!(
                    "Reviewer-gated exception task is '{}' and lacks independent sign-off.",
                    t.state.as_str()
                ),
            });
        }
        let sod_bad = t
            .approved_by_principal
            .as_deref()
            .is_some_and(|a| a == t.preparer_principal || a == t.assignee_principal)
            || t.reviewer_principal
                .as_deref()
                .is_some_and(|r| r == t.preparer_principal || r == t.assignee_principal);
        if sod_bad {
            violations.push(SignoffViolation {
                code: "SEGREGATION_OF_DUTIES_VIOLATION",
                task_id: t.task_id.clone(),
                message: "Preparer/assignee and reviewer principals must be distinct.".into(),
            });
        }
    }
    violations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn make_keyring(dir: &TempDir) -> (PathBuf, PrincipalKeyring) {
        let path = dir.join("keyring.json");
        let doc = Json::object([(
            "principals",
            Json::object([
                ("prep_alice", Json::str(&crate::sha256(b"secret-alice"))),
                ("rev_bob", Json::str(&crate::sha256(b"secret-bob"))),
                ("rev_carol", Json::str(&crate::sha256(b"secret-carol"))),
            ]),
        )]);
        fs::write(&path, pyjson::dumps(&doc, true)).unwrap();
        let kr = PrincipalKeyring::load(&path).unwrap();
        (path, kr)
    }

    fn sample_new_task() -> NewTask<'static> {
        NewTask {
            task_id: "EX-001",
            opaque_ref: "acc_123456789abc",
            assignee_principal: "prep_alice",
            reviewer_principal: Some("rev_bob"),
            source_ref: "tb:2026-10:400",
            proposed_treatment: "Reclassify software licence to prepayment",
            rationale: "12-month annual subscription",
            decision_owner: "rev_bob",
            requires_review: true,
        }
    }

    #[test]
    fn enforces_auth_cas_and_lockfile() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let p = dir.join("exceptions.json");
        assert_eq!(init_ledger(&p, "ent_demo01").unwrap().ledger_version, 1);
        assert!(init_ledger(&p, "ent_demo01").is_err());
        for bad in ["badformat", ":secret", "ghost:secret", "prep_alice:wrong"] {
            assert!(kr.authenticate(bad).is_err());
        }
        let t = sample_new_task();
        let bad_t = NewTask {
            reviewer_principal: Some("prep_alice"),
            ..t
        };
        assert!(create_task(&p, &kr, "prep_alice:secret-alice", 1, &bad_t).is_err());
        let l2 = create_task(&p, &kr, "prep_alice:secret-alice", 1, &t).unwrap();
        assert_eq!(verify_signoff(&l2)[0].code, "EXCEPTION_SIGN_OFF_MISSING");
        assert!(create_task(&p, &kr, "prep_alice:secret-alice", 1, &t).is_err());
        assert!(create_task(&p, &kr, "prep_alice:secret-alice", 2, &t).is_err());
        assert!(
            transition_task(
                &p,
                &kr,
                "prep_alice:secret-alice",
                2,
                "EX-001",
                TaskState::Done
            )
            .is_err()
        );
        assert!(approve_task(&p, &kr, "rev_bob:secret-bob", 2, "EX-001").is_err());
        {
            let _held = LedgerLock::acquire(&p).unwrap();
            assert!(
                transition_task(
                    &p,
                    &kr,
                    "prep_alice:secret-alice",
                    2,
                    "EX-001",
                    TaskState::InReview
                )
                .is_err()
            );
        }
    }

    #[test]
    fn enforces_sod_and_state_transitions() {
        let dir = TempDir::new();
        let (_, kr) = make_keyring(&dir);
        let p = dir.join("exceptions.json");
        init_ledger(&p, "ent_demo01").unwrap();
        create_task(&p, &kr, "prep_alice:secret-alice", 1, &sample_new_task()).unwrap();
        let tr = |v, id, st| transition_task(&p, &kr, "prep_alice:secret-alice", v, id, st);
        let ap = |tok, v, id| approve_task(&p, &kr, tok, v, id);
        let l3 = tr(2, "EX-001", TaskState::InProgress).unwrap();
        let l4 = tr(l3.ledger_version, "EX-001", TaskState::InReview).unwrap();
        assert!(ap("prep_alice:secret-alice", l4.ledger_version, "EX-001").is_err());
        assert!(ap("rev_carol:secret-carol", l4.ledger_version, "EX-001").is_err());
        let l5 = ap("rev_bob:secret-bob", l4.ledger_version, "EX-001").unwrap();
        assert_eq!(l5.tasks[0].state, TaskState::Done);
        assert!(verify_signoff(&l5).is_empty());
        assert!(tr(l5.ledger_version, "EX-001", TaskState::InProgress).is_err());
        assert!(tr(1, "EX-001", TaskState::InProgress).is_err());
        assert!(ap("rev_bob:secret-bob", 1, "EX-001").is_err());
        assert!(tr(l5.ledger_version, "MISSING", TaskState::InProgress).is_err());
        assert!(ap("rev_bob:secret-bob", l5.ledger_version, "MISSING").is_err());
    }

    #[test]
    fn verify_signoff_catches_tampered_bypass_and_sod() {
        let mk = |id: &str, rev: &str, app: Option<&str>, req: bool| ExceptionTask {
            task_id: id.into(),
            opaque_ref: "acc_1".into(),
            state: TaskState::Done,
            preparer_principal: "prep_alice".into(),
            assignee_principal: "prep_alice".into(),
            reviewer_principal: Some(rev.into()),
            source_ref: "tb:1".into(),
            proposed_treatment: "".into(),
            rationale: "Test".into(),
            decision_owner: rev.into(),
            requires_review: req,
            approved_by_principal: app.map(str::to_owned),
            version: 1,
        };
        let mut ledger = ExceptionLedger {
            schema_version: 1,
            ledger_version: 2,
            entity_id: "ent_demo01".into(),
            tasks: vec![
                mk("T1", "rev_bob", None, true),
                mk("T2", "prep_alice", Some("prep_alice"), false),
            ],
        };
        let v = verify_signoff(&ledger);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].code, "APPROVAL_BYPASS_DETECTED");
        assert_eq!(v[1].code, "SEGREGATION_OF_DUTIES_VIOLATION");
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
        ledger.tasks.clear();
        assert!(verify_signoff(&ledger).is_empty());
    }

    #[test]
    fn ledger_helpers_reject_invalid_shapes_and_io_errors() {
        assert!(!ct_eq(b"ab", b"abc"));
        let dir = TempDir::new();
        let bad_kr = dir.join("bad_kr.json");
        fs::write(&bad_kr, "{}").unwrap();
        assert!(PrincipalKeyring::load(&bad_kr).is_err());
        assert!(req_str(&Json::object([]), "k").is_err());
        assert!(opt_str(&Json::object([("k", Json::int(1))]), "k").is_err());
        assert!(req_u64(&Json::object([]), "k").is_err());
        let empty = ExceptionLedger {
            schema_version: 1,
            ledger_version: 1,
            entity_id: "ent_demo01".into(),
            tasks: Vec::new(),
        };
        assert!(
            empty
                .save_atomic(&dir.join("missing_dir/ledger.json"))
                .is_err()
        );
    }
}
