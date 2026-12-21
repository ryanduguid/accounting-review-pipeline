// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;
#[path = "../../../tests/support/directory_link.rs"]
mod directory_link;
#[cfg(target_os = "linux")]
#[path = "support/headless_auth.rs"]
mod headless_auth;
#[path = "support/https_proxy.rs"]
mod https_proxy;
#[path = "support/report_fixture.rs"]
mod report_fixture;
#[path = "support/scratch.rs"]
mod scratch;
#[cfg(windows)]
// The shared module follows Evatt and Elizabeth Anne Alexander's 120-column format.
#[rustfmt::skip]
#[path = "../../../tests/support/windows_console.rs"]
mod windows_console;

use base64::Engine;
use https_proxy::{Proxy, Request};
use scratch::Scratch;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};
use xero_trial_balance_export::{
    export, publication,
    pyjson::{self, Json},
    tokens::TokenSession,
};

const EXPECTED_CSV: &str = concat!(
    "\u{feff}ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\r\n",
    "2026-06-30,Fabricated Organisation,Assets,00000000-0000-0000-0000-000000000001,Bank,090,1.0,0.0,1.0,0.0\r\n",
    "2026-06-30,Fabricated Organisation,Assets,00000000-0000-0000-0000-000000000002,Payables,800,0.0,1.0,0.0,1.0\r\n",
);

const TOKEN_TRANSPORT_REFUSAL: &str = "error: could not reach Xero (error decoding response body for url (https://identity.xero.com/connect/token)) - re-run later.\n";

#[cfg(windows)]
#[test]
fn export_help_uses_the_real_windows_console_width() {
    windows_console::check(
        "export_help_uses_the_real_windows_console_width",
        env!("CARGO_BIN_EXE_export-tb"),
        60,
        &[windows_console::Case {
            name: "help",
            args: &["--help"],
            expected: include_str!("fixtures/cli/export-help60.txt"),
            exit_code: 0,
            colour: false,
        }],
    );
}

fn command(program: &str, directory: &Path) -> Command {
    let mut cmd = child_profile::command(program);
    cmd.current_dir(directory);
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "NO_PROXY",
        "no_proxy",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "XERO_CLIENT_ID",
        "XERO_CLIENT_SECRET",
        "XERO_TOKEN_FILE",
        "XERO_REDIRECT_URI",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("XERO_CLIENT_ID", "fabricated-client")
        .env("XERO_CLIENT_SECRET", "fabricated-client-secret")
        // A nonempty override prevents Windows registry proxy-bypass fallback.
        .env("NO_PROXY", "localhost,127.0.0.1");
    cmd
}

// A sibling test can fork whilst a fixture executable is being copied and
// briefly hold its write handle. Only retry a launch that never started.
fn retry_busy_executable<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..10 {
        match spawn() {
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy => {
                thread::sleep(Duration::from_millis(5));
            }
            result => return result,
        }
    }
    spawn()
}

#[test]
fn only_a_busy_executable_gets_bounded_retries() {
    use io::ErrorKind::{ExecutableFileBusy, PermissionDenied};

    let mut results = [Err(ExecutableFileBusy.into()), Ok(())].into_iter();
    retry_busy_executable(|| results.next().unwrap()).unwrap();
    let mut results = [Err(PermissionDenied.into()), Ok(())].into_iter();
    let error = retry_busy_executable(|| results.next().unwrap()).unwrap_err();
    assert_eq!(error.kind(), PermissionDenied);

    let mut attempts = 0;
    let error = retry_busy_executable::<()>(|| {
        attempts += 1;
        Err(ExecutableFileBusy.into())
    })
    .unwrap_err();
    assert_eq!(error.kind(), ExecutableFileBusy);
    assert_eq!(attempts, 11);
}

fn run(mut command: Command) -> Output {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = retry_busy_executable(|| command.spawn()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!(
                "native command deadline; stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(feature = "probe")]
#[test]
fn differential_refuses_wrong_argument_counts_before_creating_files() {
    let scratch = Scratch::new();
    for args in [&[][..], &["unused"; 6][..]] {
        let mut cmd = command(env!("CARGO_BIN_EXE_xero-tb-differential"), &scratch.0);
        cmd.args(args).stdin(Stdio::null());
        let output = run(cmd);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stderr)
                .unwrap()
                .replace("\r\n", "\n"),
            "Error: \"usage: xero-tb-differential PYTHON BASELINE_COMPONENT PROBE SEED COUNT\"\n"
        );
        assert!(fs::read_dir(&scratch.0).unwrap().next().is_none());
    }
}

#[cfg(feature = "probe")]
#[test]
fn differential_refuses_invalid_numbers_before_reading_components() {
    let scratch = Scratch::new();
    for (seed, count) in [("not-a-seed", "0"), ("1", "-1")] {
        let mut cmd = command(env!("CARGO_BIN_EXE_xero-tb-differential"), &scratch.0);
        cmd.args([
            "absent-python",
            "absent-oracle",
            "absent-probe",
            seed,
            count,
        ])
        .stdin(Stdio::null());
        let output = run(cmd);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stderr)
                .unwrap()
                .replace("\r\n", "\n"),
            "Error: ParseIntError { kind: InvalidDigit }\n"
        );
        assert!(fs::read_dir(&scratch.0).unwrap().next().is_none());
    }
}

fn tenant() -> Json {
    Json::object([
        ("tenantId", Json::str("fabricated-tenant")),
        ("tenantName", Json::str("Fabricated Organisation")),
    ])
}

fn token_pair(access: &str, refresh: &str, expiry: i64) -> Json {
    Json::object([
        ("access_token", Json::str(access)),
        ("refresh_token", Json::str(refresh)),
        ("expires_in", Json::int(expiry)),
    ])
}

fn refresh_reply(request: Request) -> String {
    assert_eq!(
        (request.authority.as_str(), request.method.as_str()),
        ("identity.xero.com:443", "POST")
    );
    let basic = base64::engine::general_purpose::STANDARD
        .encode("fabricated-client:fabricated-client-secret");
    assert_eq!(request.headers["authorization"], format!("Basic {basic}"));
    let form: Vec<_> = reqwest::Url::parse(&format!(
        "http://fixture.invalid/?{}",
        String::from_utf8(request.body).unwrap()
    ))
    .unwrap()
    .query_pairs()
    .map(|(k, v)| (k.into_owned(), v.into_owned()))
    .collect();
    assert_eq!(
        form,
        [
            ("grant_type".into(), "refresh_token".into()),
            ("refresh_token".into(), "fabricated-refresh".into())
        ]
    );
    pyjson::canonical(&token_pair(
        "fabricated-rotated-access",
        "fabricated-rotated-refresh",
        1800,
    ))
}

fn service_reply(request: Request, cache: &Path, refresh: bool, cash: bool) -> String {
    if request.target == "/connect/token" {
        assert!(refresh);
        return refresh_reply(request);
    }
    assert_eq!(
        (request.authority.as_str(), request.method.as_str()),
        ("api.xero.com:443", "GET")
    );
    assert!(request.body.is_empty());
    let expected = if refresh {
        "fabricated-rotated-access"
    } else {
        "fabricated-access"
    };
    assert_eq!(
        request.headers["authorization"],
        format!("Bearer {expected}")
    );
    // Read the actual protected cache before returning the first API response.
    let saved = TokenSession::new(cache).unwrap().load().unwrap();
    assert!(saved.at("access_token").is_str(expected));
    if refresh {
        assert!(
            saved
                .at("refresh_token")
                .is_str("fabricated-rotated-refresh")
        );
    }
    if request.target == "/connections" {
        assert!(!request.headers.contains_key("xero-tenant-id"));
        return pyjson::canonical(&Json::Array(vec![tenant()]));
    }
    assert_eq!(request.headers["xero-tenant-id"], "fabricated-tenant");
    if request.target == "/api.xro/2.0/Organisation" {
        return ORGANISATION.into();
    }
    let suffix = if cash { "&paymentsOnly=true" } else { "" };
    assert_eq!(
        request.target,
        format!("/api.xro/2.0/Reports/TrialBalance?date=2026-06-30{suffix}")
    );
    pyjson::canonical(&Json::object([(
        "Reports",
        Json::Array(vec![report_fixture::balanced_report()]),
    )]))
}

/// A fabricated Organisation reply whose names, numbers, address, phone, year end
/// and keys must not leave it.
const ORGANISATION: &str = r#"{"Organisations":[{"APIKey":"FABRICATEDAPIKEY0000","Name":"Fabricated Display Name","LegalName":"Fabricated Legal Name Pty Ltd","ShortCode":"!Fab01","TaxNumber":"00 000 000 000","RegistrationNumber":"000 000 000","BaseCurrency":"AUD","CountryCode":"AU","SalesTaxBasis":"ACCRUALS","SalesTaxPeriod":"QUARTERLY1","FinancialYearEndDay":30,"FinancialYearEndMonth":6,"Phones":[{"PhoneType":"MOBILE","PhoneNumber":"0400 000 001","PhoneAreaCode":"","PhoneCountryCode":"61"}],"Addresses":[{"AddressLine1":"1 Fabricated Street"}]}]}"#;

/// The reply's private values and member names must not leave it.
fn assert_private(text: &str) {
    for private in [
        "Fabricated Display",
        "Legal Name",
        "00 000",
        "Fabricated Street",
        "QUARTERLY1",
        "FABRICATEDAPIKEY",
        "!Fab01",
        "Phone",
        "FinancialYearEnd",
        "APIKey",
        "ShortCode",
    ] {
        assert!(!text.contains(private), "{private}");
    }
}

fn assert_published(path: &Path, cash: bool) {
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes, EXPECTED_CSV.as_bytes());
    assert_private(EXPECTED_CSV);
    let text = fs::read_to_string(publication::manifest_path(path)).unwrap();
    assert_private(&text);
    let manifest = pyjson::loads(&text).unwrap();
    assert_eq!(
        pyjson::canonical(manifest.at("organisation")),
        r#"{"base_currency":"AUD","country_code":"AU","gst_basis":"ACCRUALS"}"#
    );
    assert!(
        manifest
            .at("schema_version")
            .is_str("xero-source-manifest.v1")
    );
    assert!(manifest.at("mode").is_str("live"));
    let entity = manifest.at("entity_ref");
    assert!(entity.at("tenant_id").is_str("fabricated-tenant"));
    assert!(entity.at("tenant_name").is_str("Fabricated Organisation"));
    let report = manifest.at("report");
    assert!(report.at("name").is_str("Trial Balance"));
    assert!(report.at("as_at").is_str("2026-06-30"));
    assert!(
        report
            .at("basis")
            .is_str(if cash { "cash" } else { "accrual" })
    );
    assert!(manifest.at("export").at("csv").is_str("tb.csv"));
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(manifest.at("export").at("sha256").is_str(&digest));
}

fn export_command(
    directory: &Path,
    cache: &Path,
    path: &Path,
    proxy: &Proxy,
    cash: bool,
) -> Command {
    let mut cmd = proxied_export(directory, cache, proxy);
    cmd.arg("--out").arg(path);
    if cash {
        cmd.arg("--payments-only");
    }
    cmd
}

fn proxied_export(directory: &Path, cache: &Path, proxy: &Proxy) -> Command {
    let mut cmd = command(env!("CARGO_BIN_EXE_export-tb"), directory);
    cmd.env("HTTPS_PROXY", format!("http://{}", proxy.address))
        .env(
            "REQUESTS_CA_BUNDLE",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native-https/ca.pem"),
        )
        .args([
            "--date",
            "2026-06-30",
            "--tenant",
            "fabricated-tenant",
            "--token-file",
        ])
        .arg(cache);
    cmd
}

fn native_export(refresh: bool, cash: bool) {
    let scratch = Scratch::new();
    let cache = scratch.0.join("token.json");
    let session = TokenSession::new(&cache).unwrap();
    session
        .save(&token_pair(
            "fabricated-access",
            "fabricated-refresh",
            if refresh { 1 } else { 1800 },
        ))
        .unwrap();
    let before = fs::read(&cache).unwrap();
    let server_cache = cache.clone();
    let proxy = Proxy::new(if refresh { 4 } else { 3 }, move |request| {
        service_reply(request, &server_cache, refresh, cash)
    });
    let path = scratch.0.join("export").join("tb.csv");
    let output = run(export_command(&scratch.0, &cache, &path, &proxy, cash));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    proxy.finish();
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(stdout.starts_with("Tenant: Fabricated Organisation\n"));
    assert!(stdout.contains("Wrote 2 accounts to "));
    assert!(stdout.contains("Balance check OK: movement debits = credits = 1.00; YTD = 1.00"));
    assert!(stdout.contains("Wrote manifest "));
    assert_published(&path, cash);
    assert_private(&stdout);
    if refresh {
        assert_ne!(fs::read(&cache).unwrap(), before);
        assert!(
            session
                .load()
                .unwrap()
                .at("refresh_token")
                .is_str("fabricated-rotated-refresh")
        );
    } else {
        assert_eq!(fs::read(&cache).unwrap(), before);
    }
}

#[test]
fn native_export_fetches_and_publishes_a_balanced_accrual_report_over_real_tls() {
    native_export(false, false);
}

fn fresh_cache(directory: &Path) -> PathBuf {
    let cache = directory.join("token.json");
    TokenSession::new(&cache)
        .unwrap()
        .save(&token_pair("fabricated-access", "fabricated-refresh", 1800))
        .unwrap();
    cache
}

#[test]
fn native_export_preserves_an_existing_pack_when_the_report_is_empty() {
    let scratch = Scratch::new();
    let cache = fresh_cache(&scratch.0);
    let cache_before = fs::read(&cache).unwrap();
    let server_cache = cache.clone();
    let proxy = Proxy::new(2, move |request| {
        let is_report = request.target != "/connections";
        let balanced_reply = service_reply(request, &server_cache, false, false);
        if is_report {
            r#"{"Reports":[]}"#.into()
        } else {
            balanced_reply
        }
    });
    let path = scratch.0.join("tb.csv");
    let manifest = publication::manifest_path(&path);
    fs::write(&path, b"previous fabricated export\n").unwrap();
    fs::write(&manifest, b"previous fabricated manifest\n").unwrap();

    let output = run(export_command(&scratch.0, &cache, &path, &proxy, false));
    proxy.finish();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    let stderr = String::from_utf8(output.stderr)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(stdout, "Tenant: Fabricated Organisation\n");
    assert_eq!(
        stderr,
        "Empty Reports payload - check the date parameter and API scopes.\n"
    );
    assert_eq!(fs::read(&path).unwrap(), b"previous fabricated export\n");
    assert_eq!(
        fs::read(&manifest).unwrap(),
        b"previous fabricated manifest\n"
    );
    assert_eq!(fs::read(&cache).unwrap(), cache_before);
}

#[test]
fn native_export_preserves_an_existing_pack_when_the_organisation_reply_is_unusable() {
    let scratch = Scratch::new();
    let cache = fresh_cache(&scratch.0);
    let server_cache = cache.clone();
    let proxy = Proxy::new(3, move |request| {
        let is_organisation = request.target == "/api.xro/2.0/Organisation";
        let reply = service_reply(request, &server_cache, false, false);
        if is_organisation {
            r#"{"Organisations":[]}"#.into()
        } else {
            reply
        }
    });
    let path = scratch.0.join("tb.csv");
    let manifest = publication::manifest_path(&path);
    fs::write(&path, b"previous fabricated export\n").unwrap();
    fs::write(&manifest, b"previous fabricated manifest\n").unwrap();

    let output = run(export_command(&scratch.0, &cache, &path, &proxy, false));
    proxy.finish();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr)
            .unwrap()
            .replace("\r\n", "\n"),
        "error: Xero's Organisation response does not hold exactly one organisation.\n"
    );
    assert_eq!(fs::read(&path).unwrap(), b"previous fabricated export\n");
    assert_eq!(
        fs::read(&manifest).unwrap(),
        b"previous fabricated manifest\n"
    );
}

#[test]
fn native_export_without_a_manifest_skips_the_organisation_read() {
    let scratch = Scratch::new();
    let cache = fresh_cache(&scratch.0);
    let server_cache = cache.clone();
    // Two requests: connections and the trial balance, never the Organisation.
    let proxy = Proxy::new(2, move |request| {
        assert_ne!(request.target, "/api.xro/2.0/Organisation");
        service_reply(request, &server_cache, false, false)
    });
    let path = scratch.0.join("tb.csv");
    let mut command = export_command(&scratch.0, &cache, &path, &proxy, false);
    command.arg("--no-manifest");
    let output = run(command);
    proxy.finish();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&path).unwrap(), EXPECTED_CSV.as_bytes());
    assert!(!publication::manifest_path(&path).exists());
}

fn dangling_link_target(scratch: &Path, name: &Path, spelling: &str) -> PathBuf {
    match spelling {
        // Windows TEMP can use an 8.3 spelling that the working directory expands.
        "absolute" => xero_trial_balance_export::paths::resolved(scratch)
            .unwrap()
            .join(name),
        "canonical-parent" | "long-canonical" => fs::canonicalize(scratch).unwrap().join(name),
        "relative" => PathBuf::from("future-exports"),
        _ => unreachable!(),
    }
}

#[test]
fn dangling_output_links_publish_only_beneath_the_working_directory() {
    for spelling in ["absolute", "canonical-parent", "relative", "long-canonical"] {
        let scratch = Scratch::new();
        let name = if spelling == "long-canonical" {
            // Two valid filename components exceed MAX_PATH even in a short temp root.
            PathBuf::from("fabricated-output-".repeat(9)).join("fabricated-output-".repeat(9))
        } else {
            PathBuf::from("future-exports")
        };
        let target = scratch.0.join(&name);
        let alias = scratch.0.join("linked");
        let link_target = dangling_link_target(&scratch.0, &name, spelling);
        if !directory_link::create(&link_target, &alias) {
            return;
        }
        assert!(!target.exists());
        let cache = fresh_cache(&scratch.0);
        let before = fs::read(&cache).unwrap();
        let server_cache = cache.clone();
        let proxy = Proxy::new(3, move |request| {
            service_reply(request, &server_cache, false, false)
        });
        let output = run(export_command(
            &scratch.0,
            &cache,
            Path::new("linked/tb.csv"),
            &proxy,
            false,
        ));
        assert!(
            output.status.success(),
            "spelling={spelling} root={:?} link_target={link_target:?}: {output:?}",
            scratch.0
        );
        proxy.finish();
        assert!(output.stderr.is_empty());
        assert_published(&target.join("tb.csv"), false);
        assert_eq!(fs::read(cache).unwrap(), before);
        assert!(
            fs::symlink_metadata(alias)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

#[test]
fn dangling_output_links_outside_the_working_directory_are_refused() {
    let scratch = Scratch::new();
    let outside = Scratch::new();
    let target = outside.0.join("future-exports");
    if !directory_link::create(&target, &scratch.0.join("linked")) {
        return;
    }
    let mut cmd = command(env!("CARGO_BIN_EXE_export-tb"), &scratch.0);
    cmd.args(["--date", "2026-06-30", "--out", "linked/tb.csv"]);
    let output = run(cmd);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("--out must be a relative path beneath the current working directory")
    );
    assert!(!target.exists());
}

#[test]
fn native_export_persists_a_refresh_before_fetching_a_cash_report_over_real_tls() {
    native_export(true, true);
}

/// Serves the connection list, the report and the Organisation to an export that names no
/// `--out`, so the filename comes from the tenant. Returns the command's output after the
/// proxy has seen all 3 requests.
fn default_name_export(directory: &Path, extra: &[&str]) -> Output {
    let cache = fresh_cache(directory);
    let server_cache = cache.clone();
    let proxy = Proxy::new(3, move |request| {
        service_reply(request, &server_cache, false, false)
    });
    let mut cmd = proxied_export(directory, &cache, &proxy);
    cmd.args(extra);
    let output = run(cmd);
    proxy.finish();
    output
}

const DEFAULT_NAME: &str = "fabricated-organisation-fabricat-tb-2026-06-30-accrual.csv";

#[test]
fn quiet_export_names_no_tenant() {
    let scratch = Scratch::new();
    let output = default_name_export(&scratch.0, &["--quiet"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("Tenant:")
    );
    assert!(scratch.0.join(DEFAULT_NAME).exists());
}

#[test]
fn a_default_filename_that_resolves_outside_the_working_directory_is_refused() {
    let scratch = Scratch::new();
    let outside = Scratch::new();
    let target = outside.0.join("future.csv");
    if !directory_link::create(&target, &scratch.0.join(DEFAULT_NAME)) {
        return;
    }
    let output = default_name_export(&scratch.0, &[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("--out must be a relative path beneath the current working directory")
    );
    assert!(!target.exists());
}

#[test]
fn an_ignore_rule_that_misses_the_default_filename_is_refused_after_the_fetch() {
    let scratch = Scratch::new();
    // Every stand-in name the preflight tries is ignored; the tenant's real filename is not.
    let init = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&scratch.0)
        .status()
        .unwrap();
    assert!(init.success());
    fs::write(
        scratch.0.join(".gitignore"),
        format!("*\n!{DEFAULT_NAME}\n"),
    )
    .unwrap();
    let output = default_name_export(&scratch.0, &[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains(DEFAULT_NAME)
    );
    assert!(!scratch.0.join(DEFAULT_NAME).exists());
}

#[test]
fn explicit_short_help_value_is_refused_before_configuration_or_file_access() {
    let scratch = Scratch::new();
    let marker = scratch.0.join("fixture.txt");
    fs::write(&marker, b"fabricated unchanged input").unwrap();
    let mut cmd = command(env!("CARGO_BIN_EXE_export-tb"), &scratch.0);
    cmd.arg("-h=1");
    let output = run(cmd);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .trim_end_matches(['\r', '\n'])
            .ends_with("argument -h/--help: ignored explicit argument '1'")
    );
    assert_eq!(fs::read(&marker).unwrap(), b"fabricated unchanged input");
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}

#[test]
fn version_answers_before_configuration_token_cache_or_network() {
    let scratch = Scratch::new();
    let dotenv = scratch.0.join(".env");
    fs::write(&dotenv, b"\xff fabricated invalid UTF-8\n").unwrap();
    let cache = scratch.0.join("token.json");
    let hostile = |program: &str, args: &[&str]| {
        let mut cmd = command(program, &scratch.0);
        cmd.args(args)
            .env_remove("XERO_CLIENT_ID")
            .env("XERO_TOKEN_FILE", &cache)
            .env("HTTPS_PROXY", "http://127.0.0.1:9");
        run(cmd)
    };
    let programs = [
        (env!("CARGO_BIN_EXE_export-tb"), "export-tb"),
        (env!("CARGO_BIN_EXE_xero-tb-auth"), "xero-tb-auth"),
    ];
    for (program, name) in programs {
        for args in [
            &["--version"][..],
            &["--unknown", "--version", "--help"][..],
        ] {
            let output = hostile(program, args);
            assert_eq!(output.status.code(), Some(0), "{name} {args:?}");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!(
                    "{name} {}{}",
                    env!("CARGO_PKG_VERSION"),
                    if cfg!(windows) { "\r\n" } else { "\n" }
                )
            );
            assert!(output.stderr.is_empty(), "{name} {args:?}");
        }
    }
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    // Without --version the same setup fails on its configuration.
    for (program, name) in programs {
        assert_ne!(hostile(program, &[]).status.code(), Some(0), "{name}");
    }
    assert_eq!(
        fs::read(&dotenv).unwrap(),
        b"\xff fabricated invalid UTF-8\n"
    );
    assert!(!cache.exists());
}

#[test]
fn native_authorisation_rejects_an_invalid_redirect_without_creating_a_cache() {
    let scratch = Scratch::new();
    let cache = scratch.0.join("token.json");
    let mut cmd = command(env!("CARGO_BIN_EXE_xero-tb-auth"), &scratch.0);
    cmd.env("XERO_TOKEN_FILE", &cache)
        .env("XERO_REDIRECT_URI", "https://localhost/callback");
    let output = run(cmd);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .starts_with("Invalid XERO_REDIRECT_URI:")
    );
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
}

#[test]
fn authorisation_without_a_redirect_uri_listens_on_the_default_port() {
    let scratch = Scratch::new();
    // Holding the port makes the command fail at once instead of waiting for a browser.
    // A port another process already holds has the same effect; any other bind error
    // would leave the port free, so it fails here rather than as a 40 second hang.
    let _held = match std::net::TcpListener::bind(("127.0.0.1", 8400)) {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => None,
        Err(error) => panic!("cannot hold the default callback port: {error}"),
    };
    let mut cmd = command(env!("CARGO_BIN_EXE_xero-tb-auth"), &scratch.0);
    cmd.env("XERO_TOKEN_FILE", scratch.0.join("token.json"));
    let output = run(cmd);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("cannot listen on localhost:8400 for the OAuth callback")
    );
}

#[test]
fn blocked_output_parent_preserves_the_existing_file() {
    let scratch = Scratch::new();
    let occupied = scratch.0.join("occupied");
    fs::write(&occupied, b"fabricated obstruction").unwrap();
    let modified = fs::metadata(&occupied).unwrap().modified().unwrap();
    let rows = export::validated_rows(
        &Json::object([(
            "Reports",
            Json::Array(vec![report_fixture::balanced_report()]),
        )]),
        "2026-06-30",
    )
    .unwrap();
    let error = export::publish(
        &rows,
        &tenant(),
        "2026-06-30",
        &occupied.join("tb.csv"),
        false,
        false,
        Some(&Json::object([])),
    )
    .unwrap_err();
    assert_eq!(error.code, 1);
    assert!(error.stderr.contains("cannot create the output directory"));
    assert_eq!(fs::read(&occupied).unwrap(), b"fabricated obstruction");
    assert_eq!(
        fs::metadata(&occupied).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}

fn assert_blocked_manifest(scratch: &Scratch, path: &Path, sentinel: &Path) {
    let rows = export::validated_rows(
        &Json::object([(
            "Reports",
            Json::Array(vec![report_fixture::balanced_report()]),
        )]),
        "2026-06-30",
    )
    .unwrap();
    let error = export::publish(
        &rows,
        &tenant(),
        "2026-06-30",
        path,
        false,
        false,
        Some(&Json::object([])),
    )
    .unwrap_err();
    assert_eq!(error.code, 1);
    assert!(error.stderr.contains("could not be set aside"));
    assert_eq!(fs::read(path).unwrap(), b"fabricated prior csv");
    assert_eq!(fs::read(sentinel).unwrap(), b"fabricated prior manifest");
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 2);
}

#[test]
fn occupied_manifest_directory_keeps_both_prior_outputs_and_cleans_the_reservation() {
    let scratch = Scratch::new();
    let path = scratch.0.join("tb.csv");
    let manifest = publication::manifest_path(&path);
    fs::write(&path, b"fabricated prior csv").unwrap();
    fs::create_dir(&manifest).unwrap();
    let sentinel = manifest.join("sentinel");
    fs::write(&sentinel, b"fabricated prior manifest").unwrap();
    assert_blocked_manifest(&scratch, &path, &sentinel);
    assert_eq!(fs::read_dir(&manifest).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn locked_manifest_keeps_both_prior_outputs_and_cleans_the_reservation() {
    use std::os::windows::fs::OpenOptionsExt;
    let scratch = Scratch::new();
    let path = scratch.0.join("tb.csv");
    let manifest = publication::manifest_path(&path);
    fs::write(&path, b"fabricated prior csv").unwrap();
    fs::write(&manifest, b"fabricated prior manifest").unwrap();
    // Permit reads and writes but deny delete sharing, which also prevents rename.
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&manifest)
        .unwrap();
    assert_blocked_manifest(&scratch, &path, &manifest);
}

struct TokenLayout {
    root: Scratch,
    home: PathBuf,
    work: PathBuf,
    temp: PathBuf,
    install: PathBuf,
    outside: PathBuf,
    program: PathBuf,
}

impl TokenLayout {
    fn new() -> Self {
        let root = Scratch::new();
        let [home, work, temp, install, outside] =
            ["home", "work", "temp", "install", "outside"].map(|name| root.0.join(name));
        for directory in [&home, &work, &temp, &install, &outside] {
            fs::create_dir(directory).unwrap();
        }
        let original = Path::new(env!("CARGO_BIN_EXE_export-tb"));
        let program = install.join(original.file_name().unwrap());
        fs::copy(original, &program).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&program, fs::metadata(original).unwrap().permissions()).unwrap();
        Self {
            root,
            home,
            work,
            temp,
            install,
            outside,
            program,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = command(self.program.to_str().unwrap(), &self.work);
        cmd.env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("TMPDIR", &self.temp)
            .env("TMP", &self.temp)
            .env("TEMP", &self.temp)
            .args([
                "--date",
                "2026-06-30",
                "--tenant",
                "fabricated-tenant",
                "--out",
                "tb.csv",
            ]);
        cmd
    }

    fn caches(&self) -> [PathBuf; 4] {
        let state = if cfg!(windows) {
            "AppData/Local"
        } else {
            ".local/state"
        };
        [
            self.home.join(".xero/token.json"),
            self.home.join("environment/token.json"),
            self.install.join("token.json"),
            self.home
                .join(state)
                .join("xero-trial-balance-export/token.json"),
        ]
    }
}

#[cfg(unix)]
fn assert_selected_token_root_refusal() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let work = std::env::current_dir().unwrap();
    let cache = home.join("token.json");
    let target = work.join("token.json");
    let session = TokenSession::new(&cache).unwrap();
    let retained = b"fabricated cache bytes left unchanged\n";
    fs::write(&target, retained).unwrap();
    std::os::unix::fs::symlink(&target, &cache).unwrap();
    assert!(TokenSession::new(&target).is_ok());
    let mut refreshes = 0;
    let failures = [
        session.load().unwrap_err(),
        session
            .save(&token_pair("fabricated-access", "fabricated-refresh", 1800))
            .unwrap_err(),
        session
            .access_token(true, |_| {
                refreshes += 1;
                Ok(token_pair("fabricated-access", "fabricated-refresh", 1800))
            })
            .unwrap_err(),
    ];
    for failure in failures {
        assert_eq!(failure.code, 1);
        assert_eq!(failure.stdout, "");
        assert_eq!(
            failure.stderr,
            "error: token cache path escaped its allowed directory\n"
        );
    }
    assert_eq!(refreshes, 0);
    assert_eq!(fs::read(&target).unwrap(), retained);
    assert_eq!(fs::read_link(&cache).unwrap(), target);
    for directory in [&home, &work] {
        let entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, ["token.json"]);
    }
    assert_eq!(fs::read_dir(std::env::temp_dir()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn token_session_keeps_its_selected_root_after_symlink_retarget() {
    const CHILD: &str = "ARP_TEST_TOKEN_SELECTED_ROOT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        assert_selected_token_root_refusal();
        return;
    }
    let layout = TokenLayout::new();
    let program = std::env::current_exe().unwrap();
    let mut child = command(program.to_str().unwrap(), &layout.work);
    child
        .env(CHILD, "1")
        .env("HOME", &layout.home)
        .env("USERPROFILE", &layout.home)
        .env("TMPDIR", &layout.temp)
        .env("TMP", &layout.temp)
        .env("TEMP", &layout.temp)
        .args([
            "--exact",
            "token_session_keeps_its_selected_root_after_symlink_retarget",
            "--nocapture",
        ]);
    let output = run(child);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("1 passed; 0 failed;")
    );
}

#[derive(Clone, Copy)]
enum TokenSelection {
    Tilde,
    BlankFlag,
    Install,
    State,
}

fn seed_cache(path: &Path, access: &str) -> Vec<u8> {
    TokenSession::new(path)
        .unwrap()
        .save(&token_pair(access, "fabricated-refresh", 1800))
        .unwrap();
    fs::read(path).unwrap()
}

fn selection_command(layout: &TokenLayout, selection: TokenSelection, proxy: &Proxy) -> Command {
    let mut cmd = layout.command();
    cmd.env("HTTPS_PROXY", format!("http://{}", proxy.address))
        .env(
            "REQUESTS_CA_BUNDLE",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native-https/ca.pem"),
        );
    match selection {
        TokenSelection::Tilde => {
            cmd.env("XERO_TOKEN_FILE", &layout.caches()[1])
                .args(["--token-file", "~/.xero/token.json"]);
        }
        TokenSelection::BlankFlag => {
            cmd.env("XERO_TOKEN_FILE", &layout.caches()[1])
                .arg("--token-file=");
        }
        TokenSelection::Install => {}
        TokenSelection::State => {
            cmd.env("XERO_TOKEN_FILE", " \t ");
        }
    }
    cmd
}

fn assert_token_selection(selection: TokenSelection) {
    let layout = TokenLayout::new();
    let caches = layout.caches();
    let selected = match selection {
        TokenSelection::Tilde => 0,
        TokenSelection::BlankFlag => 1,
        TokenSelection::Install => 2,
        TokenSelection::State => 3,
    };
    let before: Vec<_> = caches
        .iter()
        .enumerate()
        .filter(|(index, _)| selected != 3 || *index != 2)
        .map(|(index, path)| {
            let access = if index == selected {
                "fabricated-access"
            } else {
                "fabricated-decoy"
            };
            (path.clone(), seed_cache(path, access))
        })
        .collect();
    let server_cache = caches[selected].clone();
    let proxy = Proxy::new(3, move |request| {
        service_reply(request, &server_cache, false, false)
    });
    let output = run(selection_command(&layout, selection, &proxy));
    proxy.finish();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(stdout.starts_with("Tenant: Fabricated Organisation\n"));
    assert!(stdout.contains("Wrote 2 accounts to "));
    assert!(stdout.contains("Balance check OK: movement debits = credits = 1.00; YTD = 1.00"));
    assert!(stdout.contains("Wrote manifest "));
    assert_published(&layout.work.join("tb.csv"), false);
    for (path, bytes) in before {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    if selected == 3 {
        assert!(!caches[2].exists());
    }
}

#[test]
fn native_token_cache_selection_honours_flags_environment_install_and_state() {
    for selection in [
        TokenSelection::Tilde,
        TokenSelection::BlankFlag,
        TokenSelection::Install,
        TokenSelection::State,
    ] {
        assert_token_selection(selection);
    }
}

fn owned_inventory(directory: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        result.push(path.clone());
        if path.is_dir() {
            result.extend(owned_inventory(&path));
        }
    }
    result.sort();
    result
}

fn cache_snapshot(cache: &Path) -> (Vec<u8>, Vec<u8>, SystemTime) {
    (
        fs::read(cache).unwrap(),
        fs::read(publication::append(cache, ".lock")).unwrap(),
        fs::metadata(cache).unwrap().modified().unwrap(),
    )
}

#[test]
fn native_refresh_transport_failure_preserves_cache_and_recovers() {
    let layout = TokenLayout::new();
    let cache = layout.caches()[1].clone();
    TokenSession::new(&cache)
        .unwrap()
        .save(&token_pair("fabricated-access", "fabricated-refresh", 1))
        .unwrap();
    let before = cache_snapshot(&cache);
    let inventory = owned_inventory(&layout.root.0);
    let proxy = Proxy::incomplete(1, refresh_reply);
    let cmd = selection_command(&layout, TokenSelection::BlankFlag, &proxy);
    let output = run(cmd);
    proxy.finish();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr)
            .unwrap()
            .replace("\r\n", "\n"),
        TOKEN_TRANSPORT_REFUSAL
    );
    assert_eq!(cache_snapshot(&cache), before);
    assert_eq!(owned_inventory(&layout.root.0), inventory);
    let server_cache = cache.clone();
    let proxy = Proxy::new(4, move |request| {
        service_reply(request, &server_cache, true, false)
    });
    let cmd = selection_command(&layout, TokenSelection::BlankFlag, &proxy);
    let output = run(cmd);
    proxy.finish();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert_published(&layout.work.join("tb.csv"), false);
    let saved = TokenSession::new(&cache).unwrap().load().unwrap();
    assert!(saved.at("access_token").is_str("fabricated-rotated-access"));
    assert!(
        saved
            .at("refresh_token")
            .is_str("fabricated-rotated-refresh")
    );
    assert_eq!(
        fs::read(publication::append(&cache, ".lock")).unwrap(),
        before.1
    );
}

fn assert_empty_root_refusal(layout: &TokenLayout, cache: &Path, key: &str, empty: &Path) {
    let proxy = Proxy::new(0, |_| panic!("empty roots must refuse before a request"));
    let mut cmd = layout.command();
    cmd.env("XERO_TOKEN_FILE", cache)
        .env("HTTPS_PROXY", format!("http://{}", proxy.address))
        .env(key, empty);
    let output = run(cmd);
    proxy.finish();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr)
            .unwrap()
            .replace("\r\n", "\n"),
        "error: the TLS CA bundle contains no certificates; no Xero request was made.\n"
    );
}

fn assert_valid_roots_recover(layout: &TokenLayout, cache: &Path) {
    let server_cache = cache.to_path_buf();
    let proxy = Proxy::new(3, move |request| {
        service_reply(request, &server_cache, false, false)
    });
    let output = run(selection_command(layout, TokenSelection::BlankFlag, &proxy));
    proxy.finish();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Wrote 2 accounts to ")
    );
    assert_published(&layout.work.join("tb.csv"), false);
}

#[test]
fn empty_tls_roots_preserve_the_selected_cache_and_valid_roots_recover() {
    let layout = TokenLayout::new();
    let cache = layout.caches()[1].clone();
    let before_cache = seed_cache(&cache, "fabricated-access");
    let lock = publication::append(&cache, ".lock");
    let before_lock = fs::read(&lock).unwrap();
    let empty = layout.home.join("empty-roots.pem");
    fs::write(&empty, []).unwrap();
    let before = owned_inventory(&layout.root.0);
    for key in ["REQUESTS_CA_BUNDLE", "CURL_CA_BUNDLE"] {
        assert_empty_root_refusal(&layout, &cache, key, &empty);
        assert_eq!(owned_inventory(&layout.root.0), before);
        assert_eq!(fs::read(&cache).unwrap(), before_cache);
        assert_eq!(fs::read(&lock).unwrap(), before_lock);
        assert!(fs::read(&empty).unwrap().is_empty());
    }
    assert_valid_roots_recover(&layout, &cache);
    assert_eq!(fs::read(&cache).unwrap(), before_cache);
    assert_eq!(fs::read(&lock).unwrap(), before_lock);
    assert!(fs::read(&empty).unwrap().is_empty());
}

#[test]
fn native_token_cache_refusals_preserve_all_owned_files() {
    let layout = TokenLayout::new();
    let environment = layout.home.join("environment/token.json");
    let outside = layout.outside.join("token.json");
    let caches = [&environment, &outside].map(|path| (path, seed_cache(path, "fabricated-decoy")));
    let before = owned_inventory(&layout.root.0);
    for (flag, message) in [
        (
            outside.as_os_str(),
            "error: token cache path must stay under the home directory, the process working directory, the system temp directory, or the install directory.\n",
        ),
        (
            std::ffi::OsStr::new("~"),
            "error: token cache path must be named token.json\n",
        ),
    ] {
        let mut cmd = layout.command();
        cmd.env("XERO_TOKEN_FILE", &environment)
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .arg("--token-file")
            .arg(flag);
        let output = run(cmd);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr)
                .unwrap()
                .replace("\r\n", "\n"),
            message
        );
        assert_eq!(owned_inventory(&layout.root.0), before);
        for (path, bytes) in &caches {
            assert_eq!(fs::read(path).unwrap(), *bytes);
        }
    }
}

#[test]
fn api_redirect_to_plain_http_is_refused_without_contacting_target() {
    let scratch = Scratch::new();
    let cache = scratch.0.join("token.json");
    let before = seed_cache(&cache, "fabricated-access");
    let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    plain.set_nonblocking(true).unwrap();
    let target = format!(
        "http://{}/collect?date=2026-06-30",
        plain.local_addr().unwrap()
    );
    let reply = format!(
        "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let proxy = Proxy::raw(1, move |_| reply.clone());
    let path = scratch.0.join("tb.csv");
    let output = run(export_command(&scratch.0, &cache, &path, &proxy, false));
    proxy.finish();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        stderr.starts_with("error: could not reach Xero ("),
        "{stderr}"
    );
    assert_eq!(
        plain.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock,
        "downgraded redirect target must not be contacted"
    );
    assert!(!path.exists());
    assert_eq!(fs::read(&cache).unwrap(), before);
}
