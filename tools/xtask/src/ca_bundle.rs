// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Compare the Xero exporter's embedded CA bundle with the current certifi release.
//!
//! PACKAGE_DIR (default `packages/xero-trial-balance-export`) holds NOTICE,
//! which records the certifi version and SHA-256 of `data/cacert.pem`. The
//! check confirms that record, takes the current certifi wheel from PyPI with
//! `curl`, checks it against the SHA-256 PyPI lists and compares its
//! `certifi/cacert.pem` with `data/cacert.pem` byte for byte. Any difference
//! fails with the refresh step.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::{Command, Stdio};

const PYPI: &str = "https://pypi.org/pypi/certifi/json";
const REFRESH: &str = "Follow 'CA bundle refresh' in packages/xero-trial-balance-export/CONTRIBUTING.md.";
const ENTRY: &str = "certifi/cacert.pem";

type Fetch<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The certifi version and bundle SHA-256 NOTICE records: the first
/// `CA bundle from certifi <version><space>...Its SHA-256 is <64 hex>.`
fn recorded(notice: &str) -> Result<(String, String), String> {
    const START: &str = "CA bundle from certifi ";
    const DIGEST: &str = "Its SHA-256 is";
    for (at, _) in notice.match_indices(START) {
        let rest = &notice[at + START.len()..];
        let version_end = rest.find(is_space).unwrap_or(rest.len());
        if version_end == 0 || version_end == rest.len() {
            continue;
        }
        let after = &rest[version_end..];
        for (from, _) in after.match_indices(DIGEST) {
            let tail = &after[from + DIGEST.len()..];
            let digits = tail.trim_start_matches(is_space);
            let hex_len = digits
                .find(|c: char| !matches!(c, '0'..='9' | 'a'..='f'))
                .unwrap_or(digits.len());
            if digits.len() < tail.len() && hex_len >= 64 && digits[64..].starts_with('.') {
                return Ok((rest[..version_end].to_owned(), digits[..64].to_owned()));
            }
        }
    }
    Err("NOTICE no longer records the certifi version and SHA-256; update this check".to_owned())
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    fetch_with("curl", url)
}

/// The `curl` arguments: `--disable` leads (curl reads it only as the first argument, so no `.curlrc`
/// applies) and `--globoff` stops `{}` and `[]` in the URL from being expanded.
fn curl_args(url: &str) -> Vec<&str> {
    vec![
        "--disable",
        "--globoff",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        "60",
        "--",
        url,
    ]
}

/// Fetch `url` over HTTPS only with `curl` (a parameter so a test can name a missing program).
fn fetch_with(curl: &str, url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("refusing a URL that is not HTTPS: {url}"));
    }
    let output = Command::new(curl).args(curl_args(url)).stdin(Stdio::null()).output();
    let output = output.map_err(|error| format!("{curl}: {error}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    output
        .status
        .success()
        .then_some(output.stdout)
        .ok_or_else(|| format!("{url}: {}", stderr.lines().next().unwrap_or_default()))
}

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?)))
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?)).ok()
}

/// One stored or deflated member of a zip archive, found through its central directory.
fn zip_member(archive: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let bad = || "the certifi wheel is not a readable zip archive".to_owned();
    let end = (0..=archive.len().saturating_sub(22))
        .rev()
        .find(|&at| archive[at..].starts_with(b"PK\x05\x06"))
        .ok_or_else(bad)?;
    let (count, mut at) = (
        u16_at(archive, end + 10).ok_or_else(bad)?,
        u32_at(archive, end + 16).ok_or_else(bad)?,
    );
    for _ in 0..count {
        if !archive.get(at..).ok_or_else(bad)?.starts_with(b"PK\x01\x02") {
            return Err(bad());
        }
        let field = |offset| u16_at(archive, at + offset).ok_or_else(bad);
        let (method, length) = (field(10)?, field(28)?);
        let entry = archive.get(at + 46..at + 46 + length).ok_or_else(bad)?;
        if entry == name.as_bytes() {
            let size = u32_at(archive, at + 20).ok_or_else(bad)?;
            let local = u32_at(archive, at + 42).ok_or_else(bad)?;
            let start = local
                + 30
                + u16_at(archive, local + 26).ok_or_else(bad)?
                + u16_at(archive, local + 28).ok_or_else(bad)?;
            let data = archive.get(start..start + size).ok_or_else(bad)?;
            return match method {
                0 => Ok(data.to_vec()),
                8 => miniz_oxide::inflate::decompress_to_vec(data).map_err(|_| bad()),
                _ => Err(format!("{name} uses zip compression method {method}")),
            };
        }
        at += 46 + length + field(30)? + field(32)?;
    }
    Err(format!("There is no item named '{name}' in the archive"))
}

/// The current certifi version and the cacert.pem its wheel ships.
fn current_release(fetch: Fetch) -> Result<(String, Vec<u8>), String> {
    let release: Value = serde_json::from_slice(&fetch(PYPI)?).map_err(|error| format!("PyPI: {error}"))?;
    let field = |value: &Value, key: &str| value.get(key).cloned().ok_or_else(|| format!("PyPI omits '{key}'"));
    let version = field(&field(&release, "info")?, "version")?;
    let version = version.as_str().ok_or("PyPI's version is not a string")?.to_owned();
    let urls = field(&release, "urls")?;
    let mut wheels = Vec::new();
    for file in urls.as_array().ok_or("PyPI's urls is not a list")? {
        if field(file, "packagetype")? == "bdist_wheel" {
            wheels.push(file);
        }
    }
    let [wheel] = wheels[..] else {
        return Err(format!(
            "expected one wheel for certifi {version} on PyPI, found {}",
            wheels.len()
        ));
    };
    let url = field(wheel, "url")?;
    let digest = field(&field(wheel, "digests")?, "sha256")?;
    let bytes = fetch(url.as_str().ok_or("PyPI's wheel url is not a string")?)?;
    if digest.as_str() != Some(hex(&Sha256::digest(&bytes)).as_str()) {
        return Err(format!(
            "the certifi {version} wheel does not match the SHA-256 PyPI lists"
        ));
    }
    Ok((version, zip_member(&bytes, ENTRY)?))
}

/// Why the embedded bundle needs a refresh, or None when it is current.
fn check(notice: &str, bundle: &[u8], version: &str, upstream: &[u8]) -> Result<Option<String>, String> {
    let (recorded_version, digest) = recorded(notice)?;
    Ok(if hex(&Sha256::digest(bundle)) != digest {
        Some(format!(
            "data/cacert.pem does not match the SHA-256 NOTICE records for certifi {recorded_version}. {REFRESH}"
        ))
    } else if bundle != upstream {
        Some(format!(
            "data/cacert.pem is certifi {recorded_version}, but certifi {version} ships a different bundle. {REFRESH}"
        ))
    } else {
        None
    })
}

fn check_package(args: &[String], fetch: Fetch) -> Result<String, String> {
    if args.len() > 1 {
        return Err("expected at most one PACKAGE_DIR".to_owned());
    }
    let package = Path::new(
        args.first()
            .map_or("packages/xero-trial-balance-export", String::as_str),
    );
    let read = |path: &Path| std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()));
    let notice = String::from_utf8(read(&package.join("NOTICE"))?).map_err(|_| "NOTICE is not UTF-8".to_owned())?;
    let bundle = read(&package.join("data").join("cacert.pem"))?;
    let (version, upstream) = current_release(fetch)?;
    match check(&notice, &bundle, &version, &upstream)? {
        Some(problem) => Err(problem),
        None => Ok(format!(
            "data/cacert.pem matches the current certifi release, {version}.\n"
        )),
    }
}

pub fn run(args: &[String]) -> Result<String, String> {
    check_package(args, &fetch)
}

#[cfg(test)]
mod tests;
