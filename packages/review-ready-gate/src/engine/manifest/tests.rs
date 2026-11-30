// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::{
    decimal::Decimal,
    engine::review_pack,
    models::ReadinessPack,
    test_support::{self, TempDir},
};
use std::{fs, path::PathBuf};

const MANIFEST: &str = "trial_balance.csv.manifest.json";

/// The bas-ready pack with an exporter manifest holding `organisation` (a member
/// with its leading comma, or nothing) and `sha256`, or the trial balance's digest.
fn pack(tmp: &TempDir, organisation: &str, sha256: Option<&str>) -> PathBuf {
    let dir = tmp.join("pack");
    test_support::copy_example("bas-ready", &dir);
    let digest = sha256.map_or_else(
        || crate::sha256(&fs::read(dir.join("trial_balance.csv")).unwrap()),
        str::to_owned,
    );
    fs::write(
        dir.join(MANIFEST),
        format!(
            r#"{{"schema_version":"xero-source-manifest.v1","mode":"live","source_system":"xero-trial-balance-export"{organisation},"export":{{"sha256":"{digest}"}}}}"#
        ),
    )
    .unwrap();
    dir
}

fn organisation(currency: &str, basis: &str) -> String {
    format!(
        r#","organisation":{{"base_currency":"{currency}","gst_basis":"{basis}","country_code":"AU"}}"#
    )
}

fn review(dir: &std::path::Path) -> ReadinessPack {
    review_pack("bas", dir, None, Decimal::parse("0.01").unwrap(), &[]).unwrap()
}

fn codes(pack: &ReadinessPack) -> Vec<&str> {
    pack.findings.iter().map(|f| f.code.as_str()).collect()
}

#[test]
fn a_manifest_holds_the_pack_to_an_aud_ledger_with_a_recorded_gst_basis() {
    for (member, status, expected) in [
        (organisation("AUD", "INVOICE"), "READY", vec![]),
        (organisation("AUD", "PAYMENTS"), "READY", vec![]),
        (
            organisation("NZD", "INVOICE"),
            "BLOCKED",
            vec!["TB_CURRENCY"],
        ),
        (
            organisation("AUD", "QUARTERLY"),
            "NOT_READY",
            vec!["TB_MANIFEST_STALE"],
        ),
        (
            r#","organisation":{"base_currency":"AUD"}"#.to_owned(),
            "NOT_READY",
            vec!["TB_MANIFEST_STALE"],
        ),
        (
            r#","organisation":{"base_currency":" ","gst_basis":"INVOICE"}"#.to_owned(),
            "NOT_READY",
            vec!["TB_MANIFEST_STALE"],
        ),
        // A manifest written before the exporter read the organisation.
        (String::new(), "NOT_READY", vec!["TB_MANIFEST_STALE"]),
    ] {
        let tmp = TempDir::new();
        let result = review(&pack(&tmp, &member, None));
        assert_eq!(result.status, status, "{member}");
        assert_eq!(codes(&result), expected, "{member}");
        assert!(
            result
                .source_evidence
                .iter()
                .any(|e| e.filename == MANIFEST)
        );
    }
    let tmp = TempDir::new();
    let result = review(&pack(&tmp, &organisation("NZD", "INVOICE"), None));
    assert_eq!(
        result.findings[0].reason,
        "The trial balance's base currency is 'NZD', not AUD."
    );
    let stale = review(&pack(&tmp, "", None));
    assert!(stale.findings[0].reviewer_action.contains("re-export"));
}

#[test]
fn a_manifest_for_another_file_blocks_the_pack() {
    let tmp = TempDir::new();
    let zeros = "0".repeat(64);
    let result = review(&pack(&tmp, &organisation("AUD", "INVOICE"), Some(&zeros)));
    assert_eq!(result.status, "BLOCKED");
    assert_eq!(codes(&result), ["TB_MANIFEST_MISMATCH"]);
}

#[test]
fn a_manifest_the_exporter_did_not_write_is_malformed_input() {
    for text in [
        "not JSON",
        "[]",
        r#"{"schema_version":"xero-source-manifest.v2","source_system":"xero-trial-balance-export","export":{"sha256":"x"}}"#,
        r#"{"schema_version":"xero-source-manifest.v1","source_system":"another","export":{"sha256":"x"}}"#,
        r#"{"schema_version":"xero-source-manifest.v1","source_system":"xero-trial-balance-export","export":{}}"#,
    ] {
        let tmp = TempDir::new();
        let dir = pack(&tmp, "", None);
        fs::write(dir.join(MANIFEST), text).unwrap();
        let error =
            review_pack("bas", &dir, None, Decimal::parse("0.01").unwrap(), &[]).unwrap_err();
        assert!(
            error.ends_with(
                "trial balance manifest is not an xero-source-manifest.v1 from xero-trial-balance-export."
            ),
            "{text}: {error}"
        );
    }
}
