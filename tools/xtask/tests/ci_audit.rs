// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Exercise `ci.yml`'s `dependency-audit` shell steps against disposable tracked trees.
//!
//! Replaces `tests/test_ci_audit.py`.

use std::env;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use regex::Regex;

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .replace("\r\n", "\n")
}

fn to_posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn find_bash() -> PathBuf {
    if cfg!(windows)
        && let Ok(output) = Command::new("where").arg("git").output()
        && output.status.success()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let git = Path::new(line.trim());
            for parent in git.ancestors().skip(1) {
                let candidate = parent.join("bin/bash.exe");
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    PathBuf::from("bash")
}

fn dedent(block: &str) -> String {
    let min_indent = block
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for line in block.lines() {
        let stripped = if line.len() >= min_indent {
            &line[min_indent..]
        } else {
            line.trim_start_matches(' ')
        };
        out.push_str(stripped);
        out.push('\n');
    }
    out
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).expect("chmod");
    }
    let _ = path;
}

fn init_tracked_locks(dir: &Path, locks: &[&str]) {
    let status = Command::new("git")
        .args(["init", "--quiet"])
        .arg(dir)
        .status()
        .expect("git init");
    assert!(status.success());
    for name in locks {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(&path, "# fabricated lock fixture\n").expect("write lock");
        let add = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["add", "--", name])
            .status()
            .expect("git add");
        assert!(add.success());
    }
}

fn dependency_audit_job() -> String {
    let text = read(&root().join(".github/workflows/ci.yml"));
    let start = text.find("\n  dependency-audit:\n").expect("dependency-audit job") + "\n  dependency-audit:\n".len();
    let rest = &text[start..];
    let end = Regex::new(r"(?m)^  \S")
        .expect("re")
        .find(rest)
        .map_or(rest.len(), |m| m.start());
    rest[..end].to_owned()
}

fn prepend_path(bin_dir: &Path) -> std::ffi::OsString {
    let existing = env::var_os("PATH").unwrap_or_default();
    env::join_paths(std::iter::once(bin_dir.to_path_buf()).chain(env::split_paths(&existing)))
        .expect("join PATH entries")
}

fn sorted(items: Vec<String>) -> Vec<String> {
    let mut out = items;
    out.sort();
    out
}

fn read_nul_log(log: &Path) -> Vec<String> {
    if !log.is_file() {
        return Vec::new();
    }
    let text = String::from_utf8(fs::read(log).expect("read log")).expect("utf8");
    let mut items: Vec<&str> = text.split('\0').collect();
    if items.last() == Some(&"") {
        items.pop();
    }
    items.into_iter().map(str::to_owned).collect()
}

fn write_fake_cargo(bin_dir: &Path) {
    fs::create_dir_all(bin_dir).expect("bin dir");
    let cargo = bin_dir.join("cargo");
    fs::write(
        &cargo,
        "#!/usr/bin/env bash\nfile=Cargo.lock\n\
         while (($#)); do\n  if [[ \"$1\" == --file ]]; then file=$2; shift; fi\n  shift\ndone\n\
         printf \"%s\\0\" \"$file\" >> \"$AUDIT_LOG\"\n\
         [[ -f \"$file\" && \"$file\" != \"$FAIL_LOCK\" ]]\n",
    )
    .expect("write fake cargo");
    make_executable(&cargo);
}

fn run_audit(locks: &[&str], failed_lock: &str, broken_git: bool) -> (Output, Vec<String>) {
    let job = dependency_audit_job();
    let step = Regex::new(r"(?m)^        run: (.+)\n((?:          .*\n)*)")
        .expect("re")
        .captures(&job)
        .expect("audit run step");
    let mut script = if &step[1] == "|" {
        dedent(&step[2])
    } else {
        step[1].to_owned()
    };
    let temp = TempDir::new("xtask-ci-audit");
    init_tracked_locks(temp.path(), locks);
    let untracked = temp.path().join("untracked/Cargo.lock");
    fs::create_dir_all(untracked.parent().expect("parent")).expect("mkdir");
    fs::write(&untracked, "# not a maintained lock\n").expect("write");
    let bin_dir = temp.path().join("bin");
    write_fake_cargo(&bin_dir);
    if broken_git {
        script = format!("git() {{ printf \"packages/first/Cargo.lock\\0\"; return 42; }}\n{script}");
    }
    let log = temp.path().join("audit.log");
    let new_path = prepend_path(&bin_dir);
    let cwd = Regex::new(r"(?m)^        working-directory: (.+)$")
        .expect("re")
        .captures(&job)
        .map_or_else(|| temp.path().to_path_buf(), |c| temp.path().join(&c[1]));
    fs::create_dir_all(&cwd).expect("cwd");
    let output = Command::new(find_bash())
        .args(["-eo", "pipefail", "-c", &script])
        .current_dir(&cwd)
        .env("PATH", new_path)
        .env("RUNNER_TEMP", to_posix(temp.path()))
        .env("AUDIT_LOG", to_posix(&log))
        .env("FAIL_LOCK", failed_lock)
        .output()
        .expect("run bash");
    (output, read_nul_log(&log))
}

#[test]
fn audits_all_tracked_locks_including_fuzz_and_new_components() {
    let inventory = Command::new("git")
        .args(["ls-files", "-z", "--", "Cargo.lock", "**/Cargo.lock"])
        .current_dir(root())
        .output()
        .expect("git ls-files");
    assert!(inventory.status.success());
    let mut locks: Vec<String> = String::from_utf8(inventory.stdout)
        .expect("utf8")
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    assert!(!locks.is_empty());
    locks.push("packages/new component/Cargo.lock".to_owned());
    let refs: Vec<&str> = locks.iter().map(String::as_str).collect();
    let (result, audited) = run_audit(&refs, "", false);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(sorted(audited), sorted(locks));
}

#[test]
fn one_failed_audit_fails_job_and_keeps_checking_other_locks() {
    let locks = ["packages/first/Cargo.lock", "packages/second/Cargo.lock"];
    let (result, audited) = run_audit(&locks, locks[0], false);
    assert!(!result.status.success(), "expected audit failure");
    let expected: Vec<String> = locks.into_iter().map(str::to_owned).collect();
    assert_eq!(sorted(audited), sorted(expected));
}

#[test]
fn missing_inventory_or_failed_git_cannot_pass() {
    for broken_git in [false, true] {
        let locks: &[&str] = if broken_git {
            &["packages/first/Cargo.lock"]
        } else {
            &[]
        };
        let (result, audited) = run_audit(locks, "", broken_git);
        assert!(!result.status.success(), "broken_git={broken_git}");
        assert!(audited.is_empty(), "broken_git={broken_git}");
    }
}

#[test]
fn one_failed_deny_check_fails_job_and_keeps_checking_other_locks() {
    let job = dependency_audit_job();
    let step = Regex::new(
        r"(?m)^      - name: Check licences and sources for every native dependency lock\n        shell: bash\n        run: \|\n((?:          .*\n)*)",
    )
    .expect("re")
    .captures(&job)
    .expect("deny step");
    let script = dedent(&step[1]);
    let locks = ["packages/first/Cargo.lock", "packages/second/Cargo.lock"];
    let temp = TempDir::new("xtask-ci-deny");
    fs::write(temp.path().join("deny.toml"), "# fabricated deny fixture\n").expect("deny.toml");
    init_tracked_locks(temp.path(), &locks);
    let bin_dir = temp.path().join("bin");
    fs::create_dir_all(&bin_dir).expect("bin dir");
    let cargo = bin_dir.join("cargo");
    fs::write(
        &cargo,
        "#!/usr/bin/env bash\nrel=\"$(git rev-parse --show-prefix)Cargo.lock\"\n\
         printf \"%s\\0\" \"$rel\" >> \"$DENY_LOG\"\n\
         [[ -f \"$GITHUB_WORKSPACE/deny.toml\" && \"$rel\" != \"$FAIL_LOCK\" ]]\n",
    )
    .expect("write cargo");
    make_executable(&cargo);
    let log = temp.path().join("deny.log");
    let new_path = prepend_path(&bin_dir);
    let output = Command::new(find_bash())
        .args(["-eo", "pipefail", "-c", &script])
        .current_dir(temp.path())
        .env("PATH", new_path)
        .env("RUNNER_TEMP", to_posix(temp.path()))
        .env("GITHUB_WORKSPACE", to_posix(temp.path()))
        .env("DENY_LOG", to_posix(&log))
        .env("FAIL_LOCK", locks[0])
        .output()
        .expect("run bash");
    assert!(!output.status.success(), "expected cargo-deny failure");
    let expected: Vec<String> = locks.into_iter().map(str::to_owned).collect();
    assert_eq!(sorted(read_nul_log(&log)), sorted(expected));
}

/// `gh` for the bundle step: `release view` finds a draft, the REST endpoint only a published
/// release, and a release turns immutable on the second read after its creation.
const FAKE_GH: &str = r##"#!/usr/bin/env bash
echo "$1 $2" >> calls
release() {
  printf '{"draft":false,"prerelease":false,"immutable":%s,"assets":[{"name":"%s","digest":"sha256:%s"}]}' "$1" "$BUNDLE" "$SHA256"
}
case "$1 $2" in
  "api "*)
    if [[ "$CASE" == fault ]]; then echo "gh: Bad Gateway (HTTP 502)" >&2; exit 1; fi
    if [[ -f published ]]; then release true
    elif [[ -f created ]]; then mv created published; release false
    else echo '{"message":"Not Found"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; fi ;;
  "release view") [[ "$CASE" == draft || -f published ]] ;;
  "release download") printf 'bundle' > "$BUNDLE" ;;
  "attestation verify") ;;
  "release create") touch created ;;
  *) exit 9 ;;
esac
"##;

#[test]
fn bundle_release_is_created_only_when_none_is_published() {
    let text = read(&root().join(".github/workflows/publish-mcp.yml"));
    let step = Regex::new(
        r"(?m)^      - name: Copy the bundle to its own release, once\n(?:        .*\n)*?        run: \|\n((?:          .*\n)*)",
    )
    .expect("re")
    .captures(&text)
    .expect("bundle step");
    let script = dedent(&step[1]);
    for (case, succeeds, creates) in [
        ("none", true, true),
        ("draft", true, true),
        ("published", true, false),
        ("fault", false, false),
    ] {
        let temp = TempDir::new("xtask-mcp-bundle");
        let bin_dir = temp.path().join("bin");
        fs::create_dir_all(&bin_dir).expect("bin dir");
        for (name, body) in [("gh", FAKE_GH), ("sleep", "#!/usr/bin/env bash\n")] {
            fs::write(bin_dir.join(name), body).expect("write fake");
            make_executable(&bin_dir.join(name));
        }
        if case == "published" {
            fs::write(temp.path().join("published"), "").expect("published");
        }
        let output = Command::new(find_bash())
            .args(["-c", &script])
            .current_dir(temp.path())
            .env("PATH", prepend_path(&bin_dir))
            .env("RUNNER_TEMP", to_posix(temp.path()))
            .env("CASE", case)
            .env("BUNDLE", "bundle.mcpb")
            .env("BUNDLE_TAG", "component-v1.0.0")
            .env("TAG", "component/v1.0.0")
            .env("COMMIT", "0".repeat(40))
            .env("GH_REPO", "owner/repo")
            .env("GITHUB_SERVER_URL", "https://github.com")
            // SHA-256 of "bundle".
            .env(
                "SHA256",
                "1e6ed65d77d6364eeaed5a745ba5c4985ae2b700dd85d7cf7f027bdf294a33fc",
            )
            .output()
            .expect("run bash");
        let calls = read(&temp.path().join("calls"));
        assert_eq!(output.status.success(), succeeds, "{case}: {output:?}\n{calls}");
        assert_eq!(calls.contains("release create"), creates, "{case}: {calls}");
    }
}
