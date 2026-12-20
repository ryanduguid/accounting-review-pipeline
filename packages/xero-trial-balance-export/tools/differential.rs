//! Seeded, offline comparison with the pinned CPython release.
#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use xero_trial_balance_export::{
    pyjson::{self, Json},
    report,
    tokens::TokenSession,
};

const LOCK_ORACLE: &str = r#"
import json, sys
sys.path.insert(0, sys.argv[1])
import xero_client
with open(sys.argv[2], 'r+b') as lock:
    for line in sys.stdin:
        action=json.loads(line)
        if action == 'release':
            xero_client._release_token_lock(lock)
            result=True
        else:
            result=xero_client._try_token_lock(lock)
            if result and action == 'try': xero_client._release_token_lock(lock)
        print(json.dumps(result), flush=True)
"#;

const CLI_MIGRATION: &str = concat!(
    r#"
import argparse, sys
original_add_argument=argparse.ArgumentParser.add_argument
def add_argument(self,*args,**kwargs):
    if '--token-file' in args:
        kwargs['help']=kwargs['help'].replace('module-adjacent','executable-adjacent')
    if '--no-manifest' in args:
        kwargs['help']="Do not write the <out>.manifest.json that records the tenant, basis, SHA-256 of the export and the organisation's base currency, GST basis and country code, and skip the Xero Organisation request that reads them"
    action=original_add_argument(self,*args,**kwargs)
    if '--help' in args:
        original_add_argument(self,'--version',action='version',version='%(prog)s "#,
    env!("CARGO_PKG_VERSION"),
    r#"')
    return action
argparse.ArgumentParser.add_argument=add_argument
sys.path.insert(0,sys.argv.pop(1))
"#
);

const ORACLE: &str = r#"
import base64, contextlib, datetime, decimal, io, json, os, pathlib, sys, tempfile
from unittest import mock
sys.path.insert(0, sys.argv[1])
import export_tb, xero_client, auth
def serial(value):
    if isinstance(value, decimal.Decimal): return export_tb.format_amount(value)
    if isinstance(value, (tuple, list)): return [serial(v) for v in value]
    if isinstance(value, dict): return {k:serial(v) for k,v in value.items()}
    return value
def run(request):
    op, args = request['op'], request.get('args', [])
    module = xero_client if op in ['retry_after_seconds', 'validate_rotated_response', 'validate_token_response'] else auth if op == 'callback_server_config' else export_tb
    kwargs = {}
    if op == 'format_amount': args = [decimal.Decimal(args[0])]
    if op in ['add_totals', 'check_balanced']: args = [tuple(decimal.Decimal(v) for v in group) for group in args]
    if op == 'check_balanced' and 'account_count' in request: kwargs['account_count'] = request['account_count']
    if op == 'retry_after_seconds': kwargs['now'] = datetime.datetime.fromtimestamp(request.get('now', 1760000000), datetime.timezone.utc)
    if op == 'validate_token_response':
        kwargs['label'] = args[1]
        kwargs['cached'] = request.get('cached', False)
        args = args[:1]
    out, err = io.StringIO(), io.StringIO()
    try:
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            if op == 'csv_artifact':
                rows, totals = export_tb.build_rows(*args)
                export_tb.check_balanced(totals, account_count=len(rows))
                class Clock:
                    @staticmethod
                    def now(zone): return datetime.datetime(2026,6,30,12,34,56,tzinfo=datetime.timezone.utc)
                with tempfile.TemporaryDirectory() as directory, mock.patch.object(export_tb, 'datetime', Clock):
                    path = os.path.join(directory, 'report.csv')
                    digest = export_tb.write_csv(rows, path)
                    export_tb.write_manifest(path, digest, args[1], args[2], 'accrual')
                    result = {'csv': base64.b64encode(pathlib.Path(path).read_bytes()).decode('ascii'), 'manifest': pathlib.Path(path + '.manifest.json').read_bytes().decode('utf-8')}
            else: result = getattr(module, op)(*args, **kwargs)
        result = serial(result)
        if op == 'validate_rotated_response': result = {'value': result, 'stderr': err.getvalue()}
        return {'ok': result}
    except BaseException as error:
        if isinstance(error, UnicodeError) and op == 'csv_artifact': return {'code': 1, 'stdout': out.getvalue(), 'stderr': 'error: the export contains an unpaired Unicode surrogate and cannot be encoded as UTF-8; nothing was written.\n'}
        if isinstance(error, SystemExit):
            code = error.code if isinstance(error.code, int) else 1
            message = '' if isinstance(error.code, (int, type(None))) else str(error.code) + '\n'
        else: code, message = 1, str(error) + '\n'
        return {'code': code, 'stdout': out.getvalue(), 'stderr': message}
for line in sys.stdin:
    try: response = run(json.loads(line))
    except BaseException as error: response = {'oracle_error': type(error).__name__ + ': ' + str(error)}
    print(json.dumps(response, ensure_ascii=True, separators=(',', ':')), flush=True)
"#;

struct Process {
    child: Child,
    transport: OracleTransport,
}

struct Request {
    line: String,
    reply: mpsc::Sender<io::Result<String>>,
}

struct OracleTransport {
    label: &'static str,
    sequence: usize,
    requests: Option<mpsc::Sender<Request>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Process {
    fn start(command: &mut Command, label: &'static str) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let transport = OracleTransport::start(input, output, label);
        Ok(Self { child, transport })
    }

    fn query(&mut self, value: &Json) -> io::Result<Json> {
        self.transport.ask(value)
    }
}

/// The first reply also waits for the child to start and import its baseline; a cold
/// Windows runner once took more than 5 s for that alone (run 44949697827, attempt 1).
const FIRST_REPLY_DEADLINE: Duration = Duration::from_secs(60);
const REPLY_DEADLINE: Duration = Duration::from_secs(5);

impl OracleTransport {
    fn start(
        mut input: impl Write + Send + 'static,
        mut output: impl BufRead + Send + 'static,
        label: &'static str,
    ) -> Self {
        let (send_request, requests) = mpsc::channel::<Request>();
        // Put both pipe operations under the caller's response deadline.
        let worker = thread::spawn(move || {
            for request in requests {
                let result = exchange(&mut input, &mut output, &request.line);
                let failed = result.is_err();
                // A response after the caller's deadline belongs only to this request.
                let _ = request.reply.send(result);
                if failed {
                    break;
                }
            }
        });
        Self {
            label,
            sequence: 0,
            requests: Some(send_request),
            worker: Some(worker),
        }
    }

    fn ask(&mut self, value: &Json) -> io::Result<Json> {
        let deadline = if self.sequence == 0 {
            FIRST_REPLY_DEADLINE
        } else {
            REPLY_DEADLINE
        };
        self.query(value, deadline)
    }

    fn query(&mut self, value: &Json, deadline: Duration) -> io::Result<Json> {
        self.sequence += 1;
        let context = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("{} request {}: {error}", self.label, self.sequence),
            )
        };
        let (reply, response) = mpsc::channel();
        self.requests
            .as_ref()
            .unwrap()
            .send(Request {
                line: pyjson::canonical(value),
                reply,
            })
            .map_err(|_| {
                context(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "request pipe closed",
                ))
            })?;
        let response = response
            .recv_timeout(deadline)
            .map_err(|error| {
                let error = match error {
                    mpsc::RecvTimeoutError::Timeout => io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("no response within {deadline:?}"),
                    ),
                    mpsc::RecvTimeoutError::Disconnected => {
                        io::Error::new(io::ErrorKind::BrokenPipe, "response pipe closed")
                    }
                };
                context(error)
            })?
            .map_err(context)?;
        pyjson::loads(&response).map_err(|_| {
            context(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid JSON response",
            ))
        })
    }
}

fn exchange(
    input: &mut impl Write,
    output: &mut impl BufRead,
    request: &str,
) -> io::Result<String> {
    writeln!(input, "{request}")?;
    input.flush()?;
    let mut response = String::new();
    if output.read_line(&mut response)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "oracle output ended",
        ));
    }
    Ok(response)
}

impl Drop for Process {
    fn drop(&mut self) {
        self.transport.requests.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
            }
        }
        if let Some(worker) = self.transport.worker.take() {
            let _ = worker.join();
        }
    }
}

fn check_lock_contention(result: Result<(), fs::TryLockError>) -> io::Result<()> {
    match result {
        Err(fs::TryLockError::WouldBlock) => Ok(()),
        Err(fs::TryLockError::Error(error)) => Err(error),
        Ok(()) => Err(io::Error::other("Rust acquired the Python-held token lock")),
    }
}

/// Fail with `message` unless `holds`.
fn ensure(holds: bool, message: &str) -> Result<(), Box<dyn std::error::Error>> {
    if holds { Ok(()) } else { Err(message.into()) }
}

fn compare_locks(python: &Path, baseline: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let directory = env::temp_dir().join(format!("xero-differential-lock-{}", std::process::id()));
    fs::create_dir(&directory)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    let path = directory.join("token.json");
    let session = TokenSession::new(&path).map_err(|e| e.stderr)?;
    let held = session.lock().map_err(|e| e.stderr)?;
    let lock_path = path.with_file_name("token.json.lock");
    let mut command = Command::new(python);
    command
        .args(["-I", "-B", "-u", "-c", LOCK_ORACLE])
        .arg(baseline)
        .arg(&lock_path)
        .env_remove("XERO_CLIENT_ID")
        .env_remove("XERO_CLIENT_SECRET")
        .env("XERO_TOKEN_FILE", &path);
    let mut oracle = Process::start(&mut command, "Python token lock oracle")?;
    let refused = matches!(oracle.query(&Json::str("try"))?, Json::Bool(false));
    ensure(refused, "Python acquired the native-held token lock")?;
    drop(held);
    let reacquired = matches!(oracle.query(&Json::str("try"))?, Json::Bool(true));
    ensure(reacquired, "Python could not take the released native lock")?;
    let held = matches!(oracle.query(&Json::str("hold"))?, Json::Bool(true));
    ensure(held, "Python could not hold the token lock")?;
    let native = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)?;
    check_lock_contention(native.try_lock())?;
    let released = matches!(oracle.query(&Json::str("release"))?, Json::Bool(true));
    ensure(released, "Python did not release the token lock")?;
    native.try_lock()?;
    drop(native);
    drop(oracle);
    let created = path.exists();
    ensure(!created, "lock interoperability created a token cache")?;
    println!("Token lock: Python and Rust exclude each other and release successfully");
    Ok(())
}

struct Random(u64);
impl Random {
    fn next(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
    fn leaf(&mut self) -> Json {
        let texts = [
            "",
            " ",
            "0",
            "-0.0000",
            "1_000.01",
            "٠.٢",
            "1e-31",
            "1e31",
            "NaN",
            "∞",
            "=SUM(A1)",
            "\t+1",
            "\u{a0}@x",
            "ßΣς",
            "e\u{301}",
            "200",
            "200 Account",
            "Revenue (200)",
            "synthetic",
        ];
        match self.next(5) {
            0 => Json::Null,
            1 => Json::Bool(self.next(2) == 1),
            2 => Json::int(self.next(2000) as i64 - 1000),
            _ => Json::str(texts[self.next(texts.len())]),
        }
    }
    fn mutate_request(&mut self, request: &mut Json) {
        let Json::Object(fields) = request else {
            return;
        };
        let Some((_, op)) = fields.iter().find(|(key, _)| key.is("op")) else {
            return;
        };
        let is_report = matches!(
            report::text(op).as_str(),
            "flatten_report" | "validate_report_identity"
        );
        let Some((_, Json::Array(params))) = fields.iter_mut().find(|(key, _)| key.is("args"))
        else {
            return;
        };
        let Some(first) = params.first_mut() else {
            return;
        };
        // Reports mutate one field below the top; other requests their first argument.
        if is_report {
            if let Json::Object(items) = first
                && !items.is_empty()
            {
                let index = self.next(items.len());
                self.mutate(&mut items[index].1, 1);
            }
        } else {
            self.mutate(first, 0);
        }
    }
    fn mutate(&mut self, value: &mut Json, depth: usize) {
        if depth > 7 || self.next(4) == 0 {
            *value = self.leaf();
            return;
        }
        match value {
            Json::Array(items) if !items.is_empty() => {
                let i = self.next(items.len());
                if self.next(5) == 0 {
                    items.remove(i);
                } else {
                    self.mutate(&mut items[i], depth + 1);
                }
            }
            Json::Object(items) if !items.is_empty() => {
                let i = self.next(items.len());
                if self.next(5) == 0 {
                    items.remove(i);
                } else {
                    self.mutate(&mut items[i].1, depth + 1);
                }
            }
            _ => *value = self.leaf(),
        }
    }
}
fn request(op: &str, args: Vec<Json>) -> Json {
    Json::object([("op", Json::str(op)), ("args", Json::Array(args))])
}

const CLI_LICENCE_NOTICE: &str = concat!(
    "\nCopyright 2026 Ryan Duguid. No warranty.\n",
    "AGPL-3.0-or-later with additional terms (see NOTICE).\n",
    "Licence: https://github.com/ryanduguid/accounting-review-pipeline/blob/main/packages/xero-trial-balance-export/LICENSE\n",
);

type CapturedOutput = (i32, Vec<u8>, Vec<u8>);
fn command_output(command: &mut Command) -> Result<CapturedOutput, Box<dyn std::error::Error>> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()?;
    let read = |pipe: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let mut pipe = pipe;
            pipe.read_to_end(&mut bytes).map(|_| bytes)
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout.join();
            let _ = stderr.join();
            return Err("CLI exceeded ten-second deadline".into());
        }
        thread::sleep(Duration::from_millis(5));
    };
    Ok((
        status.code().unwrap_or(-1),
        stdout.join().map_err(|_| "stdout reader failed")??,
        stderr.join().map_err(|_| "stderr reader failed")??,
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "compares the CLI outputs case by case"
)]
fn compare_cli(
    python: &std::ffi::OsStr,
    baseline: &Path,
    probe: &Path,
) -> Result<usize, Box<dyn std::error::Error>> {
    let directory = env::temp_dir().join(format!("xero-differential-cli-{}", std::process::id()));
    fs::create_dir(&directory)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    let cases: &[&[&str]] = &[
        &[],
        &["--help"],
        &["-h"],
        &["--help=x"],
        &["-hfoo"],
        &["--he"],
        &["--unknown"],
        &["--unknown", "--help"],
        &["--date"],
        &["--date", "bad"],
        &["--date=2024-W01-1"],
        &["--date", "20240101"],
        &["--out"],
        &["--out", "-1"],
        &["--out", "x.txt"],
        &["--out", "../outside.csv"],
        &["--q=x"],
        &["--t"],
        &["--quiet", "--no-manifest"],
        &["--", "--help"],
        &["--token-file", "wrong.json"],
        &["--token-file", "token.json"],
        &["-"],
        &["-hfoo=1"],
        &["--quiet=1"],
        &["--pay"],
        &["--date", "--help"],
    ];
    let mut differences = 0;
    let notice = CLI_LICENCE_NOTICE.replace('\n', if cfg!(windows) { "\r\n" } else { "\n" });
    for (module, binary) in [("export_tb", "export-tb"), ("auth", "xero-tb-auth")] {
        for (columns, lines) in [
            ("20", "0"),
            (" \u{0664}_\u{0660} ", "+\u{0662}\u{0664}"),
            ("80", "0"),
            ("120", "0"),
        ] {
            for flags in cases {
                let script = format!(
                    "{CLI_MIGRATION}\nsys.argv[0]='{binary}';import {module};{module}.{}()",
                    if module == "auth" { "main" } else { "run" }
                );
                let mut source = Command::new(python);
                source
                    .args(["-I", "-B", "-c", &script])
                    .arg(baseline)
                    .args(*flags);
                let executable =
                    probe.with_file_name(format!("{binary}{}", env::consts::EXE_SUFFIX));
                let mut rust = child_profile::command(executable);
                rust.args(*flags);
                for command in [&mut source, &mut rust] {
                    command
                        .current_dir(&directory)
                        .env_remove("XERO_CLIENT_ID")
                        .env_remove("XERO_CLIENT_SECRET")
                        .env("XERO_TOKEN_FILE", directory.join("synthetic/token.json"))
                        .env("COLUMNS", columns)
                        .env("LINES", lines)
                        .env("TERM", "dumb")
                        .env("NO_COLOR", "1")
                        .env("PYTHONIOENCODING", "utf-8");
                }
                let mut expected = command_output(&mut source)?;
                if expected.0 == 0 && expected.1.starts_with(b"usage: ") {
                    expected.1.extend_from_slice(notice.as_bytes());
                }
                let actual = command_output(&mut rust)?;
                if expected != actual {
                    differences += 1;
                    if differences <= 20 {
                        println!(
                            "CLI {binary} columns={columns:?} lines={lines:?} {flags:?}\nPython {:?}\nRust {:?}",
                            (
                                expected.0,
                                String::from_utf8_lossy(&expected.1),
                                String::from_utf8_lossy(&expected.2)
                            ),
                            (
                                actual.0,
                                String::from_utf8_lossy(&actual.1),
                                String::from_utf8_lossy(&actual.2)
                            )
                        );
                    }
                }
            }
        }
    }
    println!("CLI: {} cases, {differences} differences", cases.len() * 8);
    Ok(differences)
}

#[expect(
    clippy::too_many_lines,
    reason = "runs the differential stages in order"
)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 5 {
        return Err(
            "usage: xero-tb-differential PYTHON BASELINE_COMPONENT PROBE SEED COUNT".into(),
        );
    }
    let seed: u64 = args[3].to_string_lossy().parse()?;
    let count: usize = args[4].to_string_lossy().parse()?;
    let baseline = fs::canonicalize(&args[1])?;
    // Keep the venv symlink: resolving it selects the base interpreter's packages.
    let python_path = std::path::absolute(&args[0])?;
    let probe_path = fs::canonicalize(&args[2])?;
    let mut python_cmd = Command::new(&python_path);
    python_cmd
        .args(["-I", "-B", "-u", "-c", ORACLE])
        .arg(&baseline)
        .env_remove("XERO_CLIENT_ID")
        .env_remove("XERO_CLIENT_SECRET")
        .env(
            "XERO_TOKEN_FILE",
            env::temp_dir().join("xero-differential-synthetic/token.json"),
        );
    let mut python = Process::start(&mut python_cmd, "frozen Python oracle")?;
    let mut probe = child_profile::command(&probe_path);
    let mut native = Process::start(&mut probe, "native Xero probe")?;
    // The committed fixture is valid JSON: `compat_probe` and the report fixture parse the same file with `unwrap`.
    let fixture = pyjson::loads(include_str!("../tests/fixtures/python-value-cases.json"))
        .expect("the committed fixture is valid JSON");
    let field = fixture.at("cases");
    let cases: &[Json] = if let Json::Array(c) = field { c } else { &[] };
    ensure(!cases.is_empty(), "missing cases")?;
    let seeds: Vec<_> = cases
        .iter()
        .filter_map(|case| {
            let value = case.at("request");
            let op = report::text(value.at("op"));
            (matches!(
                op.as_str(),
                "to_number"
                    | "excel_safe"
                    | "flatten_report"
                    | "validate_report_identity"
                    | "validated_connections"
                    | "validate_token_response"
                    | "validate_rotated_response"
            ) && pyjson::canonical(value).len() < 16000)
                .then_some(value)
        })
        .collect();
    let mut random = Random(seed.max(1));
    let mut inputs = Vec::new();
    for case in cases {
        let original = case.at("request");
        if report::text(original.at("op")) == "build_rows"
            && let Some(Json::Array(args)) = original.get("args")
        {
            let mut args = args.clone();
            if let Some(Json::Object(tenant)) = args.get_mut(1)
                && !tenant.iter().any(|(key, _)| key.is("tenantId"))
            {
                tenant.push(("tenantId".into(), Json::str("synthetic-tenant-id")));
            }
            inputs.push(request("csv_artifact", args));
        }
    }
    for points in [
        vec![0xd800],
        vec![0x10f7ff, 0x10f800],
        vec![61, 0xd800],
        vec![49, 0xdcff],
        vec![0, 49, 0x2028],
    ] {
        for operation in ["to_number", "excel_safe"] {
            inputs.push(request(
                operation,
                vec![Json::Str(pyjson::PyStr(points.clone()))],
            ));
        }
    }
    for _ in 0..count {
        let mut seed = (*seeds[random.next(seeds.len())]).clone();
        random.mutate_request(&mut seed);
        inputs.push(seed);
    }
    for exponent in -40..=40 {
        for coefficient in [
            "0",
            "-0",
            "1",
            "-1",
            "1.000000000000000000000000000001",
            "999999999999999999999999999999999999",
        ] {
            inputs.push(request(
                "to_number",
                vec![Json::str(&format!("{coefficient}e{exponent}"))],
            ));
        }
    }
    for text in [
        "2024-01-01",
        "20240101",
        "2024-W01",
        "2024W011",
        "2024-W01-1suffix",
        "2024-001",
        "0000-01-01",
        "10000-01-01",
        "1",
        "",
        "2024-02-30",
    ] {
        inputs.push(request("iso_date", vec![Json::str(text)]));
    }
    for uri in [
        "http:/callback",
        "http:///callback",
        "http://",
        "http://localhost?next=/callback",
        "http://localhost:bad/a",
        "HTTP://LOCALHOST:8400/../callback",
        "http://localhost:65536/a",
        "http://localhost:0/a",
        "http://user@localhost/a",
        "http://localhost/a%2Fb",
        "http://localhost/callback;parameters",
        " http://localhost/callback",
        "http://local\thost/callback",
        "http://%6cocalhost/callback",
        "http://localhost\\other/callback",
        "http://localhost./callback",
        "http://[::1]/callback",
    ] {
        inputs.push(request("callback_server_config", vec![Json::str(uri)]));
    }
    for year in [1, 2000, 2024, 9999] {
        for week in [0, 1, 52, 53, 99] {
            for day in [0, 1, 7, 8] {
                inputs.push(request(
                    "iso_date",
                    vec![Json::str(&format!("{year:04}-W{week:02}-{day}"))],
                ));
            }
        }
    }
    for value in [
        "Sun, 06 Nov 1994 08:49:37 GMT",
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
        "06 Nov 1994 08:49:37",
        "Fri, 09 Oct 2026 01:02:03 +1000",
        "000000000000000000000003",
        "+3",
        "1_0",
    ] {
        inputs.push(Json::object([
            ("op", Json::str("retry_after_seconds")),
            ("args", Json::Array(vec![Json::str(value)])),
            ("now", Json::int(784111770)),
        ]));
    }
    let mut differences = 0;
    for (index, value) in inputs.iter().enumerate() {
        let mut expected = python.query(value)?;
        xero_trial_balance_export::compat_probe::migrate_guidance(&mut expected);
        let actual = native.query(value)?;
        if !pyjson::py_eq(&expected, &actual, true) {
            differences += 1;
            if differences <= 20 {
                println!(
                    "{}",
                    pyjson::canonical(&Json::object([
                        ("index", Json::int(index as i64)),
                        ("request", value.clone()),
                        ("python", expected),
                        ("rust", actual)
                    ]))
                );
            }
        }
    }
    println!(
        "seed {seed}: {} cases, {differences} differences; baseline {}",
        inputs.len(),
        Path::new(&baseline).display()
    );
    differences += compare_cli(python_path.as_os_str(), &baseline, &probe_path)?;
    compare_locks(&python_path, &baseline)?;
    if differences > 0 {
        return Err("unexplained behaviour differences".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EOF_FIXTURE: &str = "XERO_DIFFERENTIAL_EOF_FIXTURE";
    const NO_READ_FIXTURE: &str = "XERO_DIFFERENTIAL_NO_READ_FIXTURE";
    static FIXTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn failed_differential_requirement_keeps_its_diagnostic() {
        assert!(ensure(true, "fixture commands diverged").is_ok());
        let error = ensure(false, "fixture commands diverged").unwrap_err();
        assert_eq!(error.to_string(), "fixture commands diverged");
    }

    #[test]
    fn mutation_preserves_seeds_without_an_eligible_argument() {
        let mut random = Random(1);
        for mut seed in [
            Json::Null,
            Json::object([("op", Json::str("excel_safe"))]),
            Json::object([("args", Json::Array(vec![Json::int(9)]))]),
            Json::object([("op", Json::str("excel_safe")), ("args", Json::Null)]),
            request("excel_safe", vec![]),
            request("flatten_report", vec![Json::Array(vec![Json::int(9)])]),
            request("validate_report_identity", vec![Json::object([])]),
        ] {
            let before = pyjson::canonical(&seed);
            random.mutate_request(&mut seed);
            assert_eq!(pyjson::canonical(&seed), before);
        }
        assert_eq!(random.0, 1);
    }

    #[test]
    fn expected_lock_contention_is_distinct_from_an_io_error_or_acquisition() {
        assert!(check_lock_contention(Err(fs::TryLockError::WouldBlock)).is_ok());
        let denied = io::ErrorKind::PermissionDenied;
        let error = check_lock_contention(Err(fs::TryLockError::Error(denied.into()))).unwrap_err();
        assert_eq!(error.kind(), denied);
        let error = check_lock_contention(Ok(())).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Rust acquired the Python-held token lock"
        );
    }

    #[test]
    fn teardown_allows_the_child_to_finish_after_input_eof() {
        if let Some(directory) = env::var_os(EOF_FIXTURE) {
            let directory = Path::new(&directory);
            fs::write(directory.join("ready"), b"ready").unwrap();
            if env::var_os(NO_READ_FIXTURE).is_some() {
                let release = directory.join("release");
                let deadline = Instant::now() + Duration::from_secs(30);
                while !release.is_file() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                return;
            }
            let mut input = String::new();
            io::stdin().read_to_string(&mut input).unwrap();
            let delay = if env::var_os("XERO_DIFFERENTIAL_STALL_FIXTURE").is_some() {
                Duration::from_secs(30)
            } else {
                Duration::from_millis(50)
            };
            thread::sleep(delay);
            fs::write(directory.join("finished"), b"normal shutdown").unwrap();
            return;
        }

        let (finished, _) = run_fixture(false);
        assert_eq!(finished.unwrap(), b"normal shutdown");
    }

    #[test]
    fn teardown_still_terminates_a_child_that_ignores_eof() {
        let (finished, elapsed) = run_fixture(true);
        assert_eq!(finished.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(elapsed >= Duration::from_secs(5));
        assert!(elapsed < Duration::from_secs(10));
    }

    #[test]
    fn oracle_exchange_times_out_even_if_the_child_never_reads() {
        let _guard = FIXTURE_LOCK.lock().unwrap();
        let (directory, mut command) = fixture_command(false);
        command.env(NO_READ_FIXTURE, "1");
        let mut process = Process::start(&mut command, "stalled oracle").unwrap();
        let ready = wait_for_fixture(&directory);
        let request = Json::str(&"x".repeat(1024 * 1024));
        let result = process
            .transport
            .query(&request, Duration::from_millis(100));
        let release = fs::write(directory.join("release"), b"release");
        drop(process);
        fs::remove_dir_all(directory).unwrap();
        assert!(ready);
        release.unwrap();
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            error.to_string(),
            "stalled oracle request 1: no response within 100ms"
        );
    }

    #[test]
    fn oracle_reports_invalid_json_output_eof_and_closed_input() {
        let output = io::Cursor::new(b"true\nmalformed\n");
        let mut transport = OracleTransport::start(io::sink(), output, "fixture oracle");
        let probe = Json::Null;
        let deadline = Duration::from_secs(5);
        assert!(matches!(
            transport.query(&probe, deadline),
            Ok(Json::Bool(true))
        ));

        let error = transport.query(&probe, deadline).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            "fixture oracle request 2: invalid JSON response"
        );

        let error = transport.query(&probe, deadline).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(
            error.to_string(),
            "fixture oracle request 3: oracle output ended"
        );
        transport.worker.take().unwrap().join().unwrap();

        let error = transport.query(&probe, deadline).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(
            error.to_string(),
            "fixture oracle request 4: request pipe closed"
        );
    }

    #[test]
    fn dropping_a_process_without_its_worker_waits_for_the_child_to_exit() {
        // nosemgrep: rust.lang.security.current-exe.current-exe
        let mut child = Command::new(env::current_exe().unwrap())
            .arg("--list")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let transport = OracleTransport {
            label: "fixture oracle",
            sequence: 0,
            requests: None,
            worker: None,
        };
        drop(Process { child, transport });
        // End of file arrives only once the child has exited and closed its output.
        io::Read::read_to_end(&mut stdout, &mut Vec::new()).unwrap();
    }

    #[test]
    fn oracle_worker_keeps_late_replies_separate() {
        let (output, mut writer) = io::pipe().unwrap();
        let mut transport =
            OracleTransport::start(io::sink(), BufReader::new(output), "fixture oracle");
        let error = transport.query(&Json::Null, Duration::ZERO).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);

        writer.write_all(b"false\ntrue\n").unwrap();
        assert!(matches!(
            transport.query(&Json::Null, Duration::from_secs(5)),
            Ok(Json::Bool(true))
        ));
        transport.requests.take();
        transport.worker.take().unwrap().join().unwrap();
    }

    #[test]
    fn oracle_first_reply_may_outlast_the_reply_deadline() {
        let (output, mut writer) = io::pipe().unwrap();
        let mut transport =
            OracleTransport::start(io::sink(), BufReader::new(output), "slow oracle");
        let writer = thread::spawn(move || {
            thread::sleep(REPLY_DEADLINE + Duration::from_millis(500));
            writer.write_all(b"true\nfalse\n").unwrap();
        });
        assert!(matches!(transport.ask(&Json::Null), Ok(Json::Bool(true))));
        assert!(matches!(transport.ask(&Json::Null), Ok(Json::Bool(false))));
        writer.join().unwrap();
        transport.requests.take();
        transport.worker.take().unwrap().join().unwrap();
    }

    #[test]
    fn oracle_reports_a_lost_reply() {
        let (send_request, requests) = mpsc::channel::<Request>();
        let worker = thread::spawn(move || {
            // The transport can accept a request and then close without replying.
            drop(requests.recv().unwrap());
        });
        let mut transport = OracleTransport {
            label: "fixture oracle",
            sequence: 0,
            requests: Some(send_request),
            worker: Some(worker),
        };
        let error = transport
            .query(&Json::Null, Duration::from_secs(5))
            .unwrap_err();
        transport.worker.take().unwrap().join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(
            error.to_string(),
            "fixture oracle request 1: response pipe closed"
        );
    }

    #[test]
    fn cli_timeout_terminates_the_child_and_allows_recovery() {
        let _guard = FIXTURE_LOCK.lock().unwrap();
        let (directory, mut command) = fixture_command(true);
        let started = Instant::now();
        let error = command_output(&mut command).unwrap_err();
        let elapsed = started.elapsed();
        let ready = fs::read(directory.join("ready")).unwrap();
        let finished = fs::read(directory.join("finished"));
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(error.to_string(), "CLI exceeded ten-second deadline");
        assert!(elapsed >= Duration::from_secs(10));
        assert_eq!(ready, b"ready");
        assert_eq!(finished.unwrap_err().kind(), io::ErrorKind::NotFound);

        let (directory, mut command) = fixture_command(false);
        let (code, _, stderr) = command_output(&mut command).unwrap();
        let finished = fs::read(directory.join("finished")).unwrap();
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(code, 0);
        assert!(stderr.is_empty());
        assert_eq!(finished, b"normal shutdown");
    }

    fn fixture_command(stall: bool) -> (std::path::PathBuf, Command) {
        let mut nonce = [0_u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let nonce: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
        let directory = env::temp_dir().join(format!("xero-differential-eof-{nonce}"));
        fs::create_dir(&directory).unwrap();
        let mut command = child_profile::command(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "tests::teardown_allows_the_child_to_finish_after_input_eof",
                "--nocapture",
            ])
            .env(EOF_FIXTURE, &directory)
            .env_remove(NO_READ_FIXTURE)
            .env_remove("XERO_DIFFERENTIAL_STALL_FIXTURE");
        if stall {
            command.env("XERO_DIFFERENTIAL_STALL_FIXTURE", "1");
        }
        (directory, command)
    }

    fn wait_for_fixture(directory: &Path) -> bool {
        let ready = directory.join("ready");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        ready.is_file()
    }

    fn run_fixture(stall: bool) -> (io::Result<Vec<u8>>, Duration) {
        let _guard = FIXTURE_LOCK.lock().unwrap();
        let (directory, mut command) = fixture_command(stall);
        let process = Process::start(&mut command, "EOF fixture").unwrap();
        let ready = wait_for_fixture(&directory);
        let started = Instant::now();
        drop(process);
        let elapsed = started.elapsed();
        let finished = fs::read(directory.join("finished"));
        fs::remove_dir_all(&directory).unwrap();
        assert!(ready, "the child did not start");
        (finished, elapsed)
    }
}
