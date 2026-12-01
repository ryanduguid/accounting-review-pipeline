//! CPython 3.15 comparison against the frozen pre-port workflow.

#[path = "workflow_differential/adversarial.rs"]
mod adversarial;
#[path = "workflow_differential/cases.rs"]
mod cases;
#[path = "workflow_differential/rehearsal.rs"]
mod rehearsal;

use australian_accounting_power_bi::workflow::probe;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio},
};

type Result<T> = std::result::Result<T, String>;

#[cfg(test)]
thread_local! {
    /// The operating-system call a test makes fail; no test can make it fail otherwise.
    static FAULT: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

/// Test-only failure injection at the call named by `FAULT`.
#[cfg(test)]
fn fault(point: &str) -> std::io::Result<()> {
    if FAULT.get() == point {
        return Err(std::io::Error::other(format!("{point} unavailable")));
    }
    Ok(())
}

struct Settings {
    python: PathBuf,
    oracle: PathBuf,
    bin: PathBuf,
    seed: u64,
}

fn settings() -> Result<Settings> {
    let mut values = std::collections::BTreeMap::new();
    // Oracle paths come from the developer running the comparison; they grant nothing.
    // nosemgrep: rust.lang.security.args-os.args-os
    let mut args = std::env::args_os().skip(1);
    while let Some(name) = args.next() {
        if !["--python", "--oracle", "--bin-dir", "--seed"]
            .iter()
            .any(|key| name == *key)
        {
            return Err("Use --python PATH --oracle APP --bin-dir PATH [--seed INTEGER].".into());
        }
        values.insert(name, args.next().ok_or("Missing argument value.")?);
    }
    let path = |key| {
        values
            .get(std::ffi::OsStr::new(key))
            .map(PathBuf::from)
            .ok_or_else(|| format!("Missing {key}."))
    };
    let seed = values
        .get(std::ffi::OsStr::new("--seed"))
        .map(|value| value.to_string_lossy().parse::<u64>())
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or(16);
    Ok(Settings {
        python: path("--python")?,
        oracle: path("--oracle")?,
        bin: path("--bin-dir")?,
        seed,
    })
}

struct Oracle {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Oracle {
    fn new(settings: &Settings) -> Result<Self> {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/differential/workflow_oracle.py");
        let mut child = Command::new(&settings.python)
            .args(["-I", "-B"])
            .arg(script)
            .arg(&settings.oracle)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| error.to_string())?;
        let input = child.stdin.take().ok_or("Oracle stdin unavailable.")?;
        let output = BufReader::new(child.stdout.take().ok_or("Oracle stdout unavailable.")?);
        Ok(Self { child, input, output })
    }
}

impl Drop for Oracle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Sends one request line and reads the one response line that answers it.
fn exchange(input: &mut impl Write, output: &mut impl BufRead, request: &Value) -> Result<Value> {
    serde_json::to_writer(&mut *input, request).map_err(|error| error.to_string())?;
    input
        .write_all(b"\n")
        .and_then(|()| input.flush())
        .map_err(|error| error.to_string())?;
    let mut line = String::new();
    if output.read_line(&mut line).map_err(|error| error.to_string())? == 0 {
        return Err("Oracle exited before its response.".into());
    }
    serde_json::from_str(&line).map_err(|error| format!("Invalid oracle response: {error}"))
}

/// Compares every case with the oracle's answer and reports the differences.
fn compare(cases: &[Value], seed: u64, mut oracle: impl FnMut(&Value) -> Result<Value>) -> Result<()> {
    let (mut counts, mut failures) = (std::collections::BTreeMap::<String, usize>::new(), 0);
    for (index, request) in cases.iter().enumerate() {
        let expected = oracle(request)?;
        let actual = probe::evaluate(request);
        *counts.entry(request["op"].as_str().unwrap().into()).or_default() += 1;
        if actual != expected {
            failures += 1;
            if failures <= 8 {
                eprintln!("Case {index}: {request}\nPython {expected}\nRust {actual}");
            }
        }
    }
    println!(
        "Seed {seed}: {} core cases {counts:?}; {failures} unexplained differences. Two-month six-command CLI, sealed files, CSV/HTML/ZIP bytes and comparison checked.",
        cases.len()
    );
    if failures != 0 {
        return Err("Differential comparison failed.".into());
    }
    Ok(())
}

/// Keeps the oracle program frozen while comparing both implementations on current inputs.
fn stage_oracle(settings: &mut Settings, root: &Path) -> Result<()> {
    let staged = root.join("oracle");
    std::fs::create_dir(&staged).map_err(|error| error.to_string())?;
    std::fs::create_dir(staged.join("tools")).map_err(|error| error.to_string())?;
    std::fs::create_dir(staged.join("samples")).map_err(|error| error.to_string())?;
    std::fs::copy(
        settings.oracle.join("tools/review_workflow.py"),
        staged.join("tools/review_workflow.py"),
    )
    .map_err(|error| error.to_string())?;
    for (name, data) in probe::bundled_fixture_files()? {
        std::fs::write(staged.join("samples").join(name), data).map_err(|error| error.to_string())?;
    }
    settings.oracle = staged;
    Ok(())
}

fn run() -> Result<()> {
    let mut settings = settings()?;
    let workspace = rehearsal::Temporary::new()?;
    stage_oracle(&mut settings, &workspace.0)?;
    let runs = rehearsal::run(&settings, &workspace.0)?;
    let cases = cases::generate(&runs[1], settings.seed)?;
    let mut oracle = Oracle::new(&settings)?;
    compare(&cases, settings.seed, |request| {
        exchange(&mut oracle.input, &mut oracle.output, request)
    })
}

// Returning the status lets the process end normally, so a refused run still
// flushes what it wrote and, when instrumented, its coverage profile.
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_frozen_program_uses_current_validated_fixtures_without_changing_its_checkout() {
        let original = rehearsal::Temporary::new().unwrap();
        let workspace = rehearsal::Temporary::new().unwrap();
        std::fs::create_dir(original.0.join("tools")).unwrap();
        std::fs::create_dir(original.0.join("samples")).unwrap();
        let program = b"# frozen program bytes\n";
        std::fs::write(original.0.join("tools/review_workflow.py"), program).unwrap();
        let old_case = original.0.join("samples/shared-review-case.json");
        std::fs::write(&old_case, b"old case").unwrap();
        let mut settings = Settings {
            python: "unused".into(),
            oracle: original.0.clone(),
            bin: "unused".into(),
            seed: 16,
        };
        stage_oracle(&mut settings, &workspace.0).unwrap();
        assert_eq!(
            std::fs::read(settings.oracle.join("tools/review_workflow.py")).unwrap(),
            program
        );
        let files = probe::bundled_fixture_files().unwrap();
        assert_eq!(files.len(), 7);
        for (name, expected) in files {
            assert_eq!(
                std::fs::read(settings.oracle.join("samples").join(name)).unwrap(),
                expected
            );
        }
        assert_eq!(std::fs::read(&old_case).unwrap(), b"old case");
        assert_eq!(
            std::fs::read(original.0.join("tools/review_workflow.py")).unwrap(),
            program
        );
    }

    #[test]
    fn a_missing_frozen_program_or_python_is_reported() {
        let original = rehearsal::Temporary::new().unwrap();
        let workspace = rehearsal::Temporary::new().unwrap();
        std::fs::create_dir(original.0.join("tools")).unwrap();
        let mut settings = Settings {
            python: original.0.join("missing-python"),
            oracle: original.0.clone(),
            bin: "unused".into(),
            seed: 16,
        };
        let copied = stage_oracle(&mut settings, &workspace.0).unwrap_err();
        assert!(copied.ends_with("(os error 2)"), "{copied}");
        let spawned = Oracle::new(&settings).err().unwrap();
        assert!(spawned.ends_with("(os error 2)"), "{spawned}");
    }

    /// Accepts every byte but cannot flush, as when the oracle has closed its input.
    struct Unflushed;

    impl Write for Unflushed {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("oracle input closed"))
        }
    }

    #[test]
    fn a_request_the_oracle_cannot_receive_is_reported() {
        let refused = exchange(&mut Unflushed, &mut &b""[..], &request()).unwrap_err();
        assert_eq!(refused, "oracle input closed");
    }

    fn request() -> Value {
        json!({"op":"json","text":"{}"})
    }

    #[test]
    fn an_exchange_writes_one_request_line_and_refuses_a_missing_or_malformed_response() {
        let mut sent = Vec::new();
        let response = exchange(&mut sent, &mut &b"{\"ok\":true}\n"[..], &request()).unwrap();
        assert_eq!(response, json!({"ok":true}));
        assert_eq!(sent, format!("{}\n", request()).into_bytes());
        let ended = exchange(&mut Vec::new(), &mut &b""[..], &request()).unwrap_err();
        assert_eq!(ended, "Oracle exited before its response.");
        let malformed = exchange(&mut Vec::new(), &mut &b"not json\n"[..], &request()).unwrap_err();
        assert!(malformed.starts_with("Invalid oracle response: "), "{malformed}");
    }

    #[test]
    fn a_comparison_passes_only_when_every_answer_matches() {
        let cases = vec![request(); 9];
        compare(&cases, 16, |request| Ok(probe::evaluate(request))).unwrap();
        let mut asked = 0;
        let differing = compare(&cases, 16, |_| {
            asked += 1;
            Ok(Value::Null)
        });
        assert_eq!(differing.unwrap_err(), "Differential comparison failed.");
        assert_eq!(asked, cases.len());
        let stopped = compare(&cases, 16, |_| Err("Oracle exited before its response.".into()));
        assert_eq!(stopped.unwrap_err(), "Oracle exited before its response.");
    }
}
