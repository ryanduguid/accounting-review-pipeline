// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Subprocess capture and Git/lockfile source provenance for `utility_workflows`.

use super::{
    pyprocess::{path_override, resolve_program, run_tree, which_on_path},
    uv_workspace::{parse_uv_workspace, posix_rel, py_path_match},
};
use monthly_close_control_plane::{
    pyjson::{Json, PyStr},
    pypath, sha256,
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const SOURCE_EXTENSIONS: &[&str] = &[
    ".py", ".rs", ".toml", ".lock", ".json", ".csv", ".yaml", ".yml", ".md", ".in", ".txt",
];

#[derive(Clone, Debug)]
pub(crate) struct Captured {
    pub(crate) exit_code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

#[derive(Debug)]
pub(crate) enum CaptureError {
    Timeout { stdout: String, stderr: String },
    Launch(String),
}

pub(crate) trait Ops {
    fn which(&self, tool: &str) -> bool;
    fn run(
        &self,
        command: &[String],
        cwd: &Path,
        env_vars: &[(String, String)],
        timeout_secs: f64,
    ) -> Result<Captured, CaptureError>;
}

pub(crate) struct SystemOps;

impl Ops for SystemOps {
    fn which(&self, tool: &str) -> bool {
        which_on_path(tool).is_some()
    }

    fn run(
        &self,
        command: &[String],
        cwd: &Path,
        env_vars: &[(String, String)],
        timeout_secs: f64,
    ) -> Result<Captured, CaptureError> {
        captured(command, cwd, env_vars, timeout_secs)
    }
}

fn decode_stream(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// Stop the whole command tree on timeout or interruption.
pub(crate) fn captured(
    command: &[String],
    cwd: &Path,
    env_vars: &[(String, String)],
    timeout_secs: f64,
) -> Result<Captured, CaptureError> {
    let Some((program, args)) = command.split_first() else {
        return Err(CaptureError::Launch("empty command".to_owned()));
    };
    let resolved = resolve_program(program, path_override(env_vars));
    let mut cmd = Command::new(&resolved);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env_vars {
        cmd.env(key, value);
    }
    let done = run_tree(&mut cmd, timeout_secs).map_err(|e| CaptureError::Launch(e.to_string()))?;
    let (stdout, stderr) = (decode_stream(&done.stdout), decode_stream(&done.stderr));
    if done.timed_out {
        return Err(CaptureError::Timeout { stdout, stderr });
    }
    Ok(Captured {
        exit_code: done.code,
        stdout,
        stderr,
    })
}

pub(crate) fn git_output(ops: &dyn Ops, root: &Path, arguments: &[&str]) -> Result<String, String> {
    let mut command = Vec::with_capacity(arguments.len() + 1);
    command.push("git".to_owned());
    command.extend(arguments.iter().map(|s| (*s).to_owned()));
    let result = ops
        .run(&command, root, &[], 30.0)
        .map_err(|e| format!("Git evidence failed: {e:?}"))?;
    if result.exit_code != Some(0) {
        return Err(format!("Git evidence failed: {}", result.stderr));
    }
    Ok(result.stdout)
}

fn find_lock_owner(project: &Path, root: &Path, native: bool) -> Result<PathBuf, String> {
    if native {
        return Ok(project.to_path_buf());
    }
    for parent in project.ancestors() {
        let manifest = parent.join("pyproject.toml");
        if manifest.is_file() {
            let text = fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
            let spec = parse_uv_workspace(&text);
            if spec.defined {
                let rel = parent_rel(project, parent)?;
                let matched = rel == "."
                    || (spec.members.iter().any(|p| py_path_match(&rel, p))
                        && !spec.exclude.iter().any(|p| py_path_match(&rel, p)));
                if matched {
                    return Ok(parent.to_path_buf());
                }
            }
        }
        if pypath::same_path(parent, root) {
            break;
        }
    }
    Ok(project.to_path_buf())
}

fn parent_rel(child: &Path, parent: &Path) -> Result<String, String> {
    child.strip_prefix(parent).map(posix_rel).map_err(|_| {
        format!(
            "{} is outside {}",
            pypath::text(child),
            pypath::text(parent)
        )
    })
}

fn should_hash_source(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let path = Path::new(name);
    let ext_ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        SOURCE_EXTENSIONS.contains(&format!(".{}", e.to_ascii_lowercase()).as_str())
    });
    if !ext_ok {
        return false;
    }
    !path.components().any(|comp| {
        let s = comp.as_os_str().to_string_lossy();
        let lower = s.to_ascii_lowercase();
        s.starts_with(".env")
            || matches!(lower.as_str(), "credentials" | "secrets" | "node_modules")
    })
}

fn collect_source_hashes(ops: &dyn Ops, root: &Path) -> Result<Vec<(PyStr, Json)>, String> {
    let raw = git_output(
        ops,
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let unique: BTreeSet<&str> = raw.split('\0').collect();
    let mut pairs = Vec::new();
    for name in unique {
        if !should_hash_source(name) {
            continue;
        }
        let full = root.join(name);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let bytes = fs::read(&full).map_err(|e| e.to_string())?;
        pairs.push((PyStr::from(name), Json::str(&sha256(&bytes))));
    }
    Ok(pairs)
}

fn repo_head_and_status(ops: &dyn Ops, root: &Path) -> Result<(String, Json, Vec<Json>), String> {
    let count = git_output(ops, root, &["rev-list", "--all", "--count"])?;
    let head = if count.trim() != "0" {
        Json::str(git_output(ops, root, &["rev-parse", "--verify", "--quiet", "HEAD"])?.trim())
    } else {
        Json::Null
    };
    let status_raw = git_output(
        ops,
        root,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    )?;
    let status_items = status_raw.lines().map(Json::str).collect();
    let repo_name = root
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    Ok((repo_name, head, status_items))
}

pub(crate) fn project_evidence(ops: &dyn Ops, project: &Path) -> Result<Json, String> {
    let project =
        pypath::resolve(project, false).map_err(|_| "Cannot resolve project".to_owned())?;
    let top = git_output(ops, &project, &["rev-parse", "--show-toplevel"])?;
    let root = pypath::resolve(Path::new(top.trim()), false)
        .map_err(|_| "Cannot resolve root".to_owned())?;
    let relative = parent_rel(&project, &root)?;
    let native = project.join("Cargo.toml").is_file();
    let lock_owner = find_lock_owner(&project, &root, native)?;
    let lock = lock_owner.join(if native { "Cargo.lock" } else { "uv.lock" });
    if !lock.is_file() {
        return Err(format!(
            "Missing authoritative lockfile: {}",
            pypath::text(&lock)
        ));
    }
    let hashes = collect_source_hashes(ops, &root)?;
    let (repo_name, head, status_items) = repo_head_and_status(ops, &root)?;
    let lock_rel = parent_rel(&lock, &root)?;
    let lock_bytes = fs::read(&lock).map_err(|e| e.to_string())?;
    let scope = if pypath::same_path(&lock_owner, &project) {
        "project"
    } else {
        "workspace"
    };
    Ok(Json::object([
        ("repository", Json::str(&repo_name)),
        ("project", Json::str(&relative)),
        ("revision", head),
        ("working_tree_status", Json::Array(status_items)),
        ("lockfile", Json::str(&lock_rel)),
        ("lock_sha256", Json::str(&sha256(&lock_bytes))),
        ("lock_scope", Json::str(scope)),
        ("source_sha256", Json::Object(hashes)),
        (
            "source_scope",
            Json::str(
                "Git-listed source and fixtures with documented text extensions; local secrets, symlinks and ignored files excluded.",
            ),
        ),
    ]))
}
