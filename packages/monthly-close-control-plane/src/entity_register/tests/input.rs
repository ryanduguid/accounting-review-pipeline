// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

#[test]
fn rejects_tfn_in_acn_bsb_bank_account_opaque_bypasses_and_sanitises_errors() {
    let tfn_v = j3("123", "456", "782");
    let bsb_v = j3("062", "-", "000");
    let abn_co = j3("53", "004085", "616");
    let bad_cases = [
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), tfn_v.clone()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"trust","tfn":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), tfn_v.clone()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"trust","tax_file_number":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), tfn_v.clone()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"individual_associate","date_of_birth":"1980-01-01","gst_basis":"not_registered"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "1980-01-01".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"trust","bank_account":"12345678","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "12345678".to_string()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ent_0000000{tfn_v}","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), tfn_v.clone()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_0000000{tfn_v}","entities":[{{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), tfn_v.clone()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-{bsb_v}","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), bsb_v.clone()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"trust","abn":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), tfn_v.clone()),
        (format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"trust","abn":"{bsb_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"xero","entities":[]}}]}}"#), bsb_v),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"trust","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "004085616".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"individual_associate","acn":"004085616","gst_basis":"not_registered"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "004085616".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-Alice","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "Alice".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_alice","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "alice".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"xero_zebedee","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "zebedee".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"JohnSmith","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "JohnSmith".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC123456","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "123456".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "src".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"trust","group_id":"Alice@secret.test","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "Alice@secret.test".to_string()),
        (r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"trust","group_id":"bad value","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#.to_string(), "bad value".to_string()),
    ];
    let pairs: Vec<(&str, &str)> = bad_cases
        .iter()
        .map(|(case, needle)| (case.as_str(), needle.as_str()))
        .collect();
    assert_rejected_no_echo(&pairs);
}

fn assert_rejected_no_echo(cases: &[(&str, &str)]) {
    for (i, (case, needle)) in cases.iter().enumerate() {
        let err = run_from_str(case).unwrap_err();
        assert!(
            needle.is_empty() || !err.contains(needle),
            "case {i} echoed rejected token in '{err}'"
        );
    }
}

#[test]
fn rejects_root_schema_without_echo() {
    let v = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001","gst_basis":"not_registered"}"#;
    let ok = doc(
        &format!(
            "{},{}",
            src("src_01", "other", v, ""),
            src("src_02", "other", v, "")
        ),
        "",
    );
    assert!(run_from_str(&ok).is_ok());
    assert!(run_from_str(&doc(&src("src_01", "other", v, ""), "")).is_err());
    assert_rejected_no_echo(&[
        ("not json", "not json"),
        ("[]", "[]"),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":["\uD800"]},{"source_id":"src_b","entities":[]}]}"#,
            "D800",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"\uD800":"x"}]},{"source_id":"src_b","entities":[]}]}"#,
            "D800",
        ),
        (
            r#"{"as_of":"2026-06-30","secret_root_key":1,"sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "secret_root_key",
        ),
        (
            r#"{"schema_version":2,"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[]}]}"#,
            "",
        ),
        (r#"{"as_of":"2026-06-30"}"#, ""),
        (
            r#"{"as_of":"2026-99-99","sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "2026-99-99",
        ),
    ]);
}

#[test]
fn rejects_pii_or_unexpected_object_keys_without_echo() {
    assert_rejected_no_echo(&[
        (
            r#"{"as_of":"2026-06-30","Alice_Payroll_99":1,"sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "Alice_Payroll_99",
        ),
        (
            r#"{"as_of":"2026-06-30","custom_key":"bad value","sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "custom_key",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":["bad item"]},{"source_id":"src_b","entities":[]}]}"#,
            "bad item",
        ),
    ]);
}

#[test]
fn rejects_source_schema_without_echo() {
    let v = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001","gst_basis":"not_registered"}"#;
    let bad_kind = format!(
        r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_a","source_kind":"weird_src","entities":[{v}]}},{{"source_id":"src_b","entities":[]}}]}}"#
    );
    let bad_fp = format!(
        r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_a","source_fingerprint":"badfp","entities":[{v}]}},{{"source_id":"src_b","entities":[]}}]}}"#
    );
    let tfn_fp = format!("{}{}{}", "a".repeat(55), "123", "456782");
    let pii_fp = format!(
        r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_a","source_fingerprint":"{tfn_fp}","entities":[{v}]}},{{"source_id":"src_b","entities":[]}}]}}"#
    );
    let bad_tax = format!(
        r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"src_a","tracks_tax_config":"yes","entities":[{v}]}},{{"source_id":"src_b","entities":[]}}]}}"#
    );
    assert_rejected_no_echo(&[
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_01","entities":[]},{"source_id":"src_01","entities":[]}]}"#,
            "src_01",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":"bad"},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (&bad_kind, "weird_src"),
        (&bad_fp, "badfp"),
        (&pii_fp, "456782"),
        (&bad_tax, ""),
    ]);
}

#[test]
fn rejects_entity_enum_schema_without_echo() {
    assert_rejected_no_echo(&[
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash"}]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","tracks_tax_config":false,"entities":[{"entity_id":"ENT-001","entity_type":"trust","bas_frequency":"monthly"}]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","tracks_tax_config":true,"entities":[{"entity_id":"ENT-001","entity_type":"trust"}]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"weird_type","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "weird_type",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"weird_gst"}]},{"source_id":"src_b","entities":[]}]}"#,
            "weird_gst",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"not_registered","bas_frequency":"weird_freq"}]},{"source_id":"src_b","entities":[]}]}"#,
            "weird_freq",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","secret_ent_key":1,"gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "secret_ent_key",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"BAD-ID","entity_type":"trust","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "BAD-ID",
        ),
    ]);
}

#[test]
fn rejects_identifier_schema_without_echo() {
    assert_rejected_no_echo(&[
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":"","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":"51  824753556","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "824753556",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":"5182475355","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "5182475355",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":123,"gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"private_company","acn":"12345678","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "12345678",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-001","entity_type":"private_company","acn":"062-000","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "062-000",
        ),
        (
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_a","entities":[{"entity_id":"ENT-BAD","entity_type":"trust","gst_basis":"not_registered"}]},{"source_id":"src_b","entities":[]}]}"#,
            "ENT-BAD",
        ),
    ]);
    assert!(has_bsb_pattern(&j3("062", "-", "000-A")));
    assert!(!has_bsb_pattern(&j3("9062", "-", "000")));
    assert!(!has_bsb_pattern(&j3("062", "-", "0009")));
}

#[test]
fn acn_tfn_overlap_requires_corroborating_company_abn() {
    let overlap_acn = j3("004", "085", "063");
    let abn_corrob = j3("26", "004085", "063");
    let abn_mismatch = j3("53", "004085", "616");
    assert!(is_valid_acn(&overlap_acn) && is_valid_tfn9(&overlap_acn));
    let standalone = format!(
        r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"xero","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","acn":"{overlap_acn}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"asic","entities":[]}}]}}"#
    );
    let mismatched = format!(
        r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"xero","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_mismatch}","acn":"{overlap_acn}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"asic","entities":[]}}]}}"#
    );
    assert_rejected_no_echo(&[(&standalone, &overlap_acn), (&mismatched, &overlap_acn)]);
    let ent = format!(
        r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_corrob}","acn":"{overlap_acn}","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-01"}}"#
    );
    let ok = doc(
        &format!(
            "{},{}",
            src("xero", "ledger", &ent, ""),
            src("asic", "corporate_register", &ent, "")
        ),
        "",
    );
    assert!(run_from_str(&ok).unwrap().json.at("status").is_str("PASS"));
}
