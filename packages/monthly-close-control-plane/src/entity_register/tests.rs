// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use crate::test_support::TempDir;
use std::fs;

mod input;

fn fp(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn j3(a: &str, b: &str, c: &str) -> String {
    format!("{a}{b}{c}")
}

fn src(id: &str, kind: &str, entities: &str, extra: &str) -> String {
    format!(
        r#"{{"source_id":"{id}","source_kind":"{kind}","source_fingerprint":"{}","entities":[{entities}]{extra}}}"#,
        fp('a')
    )
}

fn doc(sources: &str, extra: &str) -> String {
    format!(r#"{{"schema_version":1,"as_of":"2026-06-30","sources":[{sources}]{extra}}}"#)
}

#[test]
fn validates_enum_labels_and_acn_tfn_checksums() {
    for raw in [
        "private_company",
        "trust",
        "individual_associate",
        "partnership",
        "smsf",
    ] {
        assert_eq!(EntityType::parse(raw).unwrap().as_str(), raw);
    }
    for raw in ["cash", "accrual", "not_registered"] {
        assert_eq!(GstBasis::parse(raw).unwrap().as_str(), raw);
    }
    for raw in ["monthly", "quarterly", "annual"] {
        assert_eq!(BasFrequency::parse(raw).unwrap().as_str(), raw);
    }
    for raw in [
        "practice_management",
        "ledger",
        "corporate_register",
        "tax_register",
        "other",
    ] {
        assert_eq!(SourceKind::parse(raw).unwrap().as_str(), raw);
    }
    assert!(is_valid_acn("004 085 616"));
    assert!(is_valid_acn("123456780"));
    assert!(!is_valid_acn("004 085 617"));
    assert!(!is_valid_acn("000000000"));
    assert!(!is_valid_acn("12345678"));
    assert!(!is_valid_acn("12345678a"));
    assert!(is_valid_tfn9(&j3("123", "456", "782")));
    assert!(!is_valid_tfn9(&j3("123", "456", "789")));
    assert!(!is_valid_tfn9("000000000"));
    assert!(!is_valid_tfn9("12345678"));
    assert!(!is_valid_tfn9("12345678a"));
}

fn sample_three_registers() -> (String, String) {
    let abn_co = j3("53", "004085", "616");
    let abn_part = j3("61", "000000", "002");
    let part_abn = j3("78", "005749", "986");
    let co_dash = format!("53-004-{}-616", "085");
    let co_a = format!(
        r#"{{"entity_id":"ent_a1b2c3d4e5f6a7b8","entity_type":"private_company","abn":"{co_dash}","acn":"004 085 616","gst_basis":"accrual","bas_frequency":"quarterly","group_id":"grp_a1b2c3d4e5f6a7b1"}}"#
    );
    let co_b = format!(
        r#"{{"entity_id":"ent_a1b2c3d4e5f6a7b8","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"accrual","bas_frequency":"quarterly","group_id":"grp_a1b2c3d4e5f6a7b1"}}"#
    );
    let tr = r#"{"entity_id":"ENT-002","entity_type":"trust","abn":"51 824 753 556","acn":null,"gst_basis":"cash","bas_frequency":"monthly","group_id":"GRP-01"}"#;
    let ind = r#"{"entity_id":"ENT-003","entity_type":"individual_associate","abn":"80000000001","acn":null,"gst_basis":"not_registered","bas_frequency":null,"group_id":"org_a1b2c3d4e5f6a7b1"}"#;
    let smsf = format!(
        r#"{{"entity_id":"ENT-004","entity_type":"smsf","abn":"{abn_part}","gst_basis":"not_registered","bas_frequency":"annual","group_id":"GRP-Q1-01"}}"#
    );
    let part = format!(
        r#"{{"entity_id":"ENT-2026-M06","entity_type":"partnership","abn":"{part_abn}","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-FY26-01"}}"#
    );
    let pms = format!("{co_a},{tr},{ind},{smsf},{part}");
    let s1 = src("src_pms", "practice_management", &pms, "");
    let s2 = src(
        "xero",
        "ledger",
        &format!("{part},{smsf},{ind},{tr},{co_b}"),
        "",
    );
    let asic_ents = [
        format!(
            r#"{{"entity_id":"ent_a1b2c3d4e5f6a7b8","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","group_id":"grp_a1b2c3d4e5f6a7b1"}}"#
        ),
        r#"{"entity_id":"ENT-002","entity_type":"trust","abn":"51824753556","group_id":"GRP-01"}"#.to_string(),
        r#"{"entity_id":"ENT-003","entity_type":"individual_associate","abn":"80000000001","group_id":"org_a1b2c3d4e5f6a7b1"}"#.to_string(),
        format!(r#"{{"entity_id":"ENT-004","entity_type":"smsf","abn":"{abn_part}","group_id":"GRP-Q1-01"}}"#),
        format!(r#"{{"entity_id":"ENT-2026-M06","entity_type":"partnership","abn":"{part_abn}","group_id":"GRP-FY26-01"}}"#),
    ]
    .join(",");
    let s3 = src(
        "asic",
        "corporate_register",
        &asic_ents,
        r#","tracks_tax_config":false"#,
    );
    (
        doc(&format!("{s1},{s2},{s3}"), ""),
        doc(&format!("{s3},{s2},{s1}"), ""),
    )
}

#[test]
fn matches_across_three_registers_with_order_independence() {
    let (doc_a, doc_b) = sample_three_registers();
    let out1 = run_from_str(&doc_a).unwrap();
    let out2 = run_from_str(&doc_b).unwrap();
    assert!(out1.json.at("status").is_str("PASS"));
    assert_eq!(
        out1.json.at("requires_manager_signoff").as_bool(),
        Some(false)
    );
    assert!(
        out1.json
            .at("evidence_payload")
            .at("gst_bas_status")
            .is_str("reconciled")
    );
    let dumped = pyjson::dumps(&out1.json, true);
    assert!(dumped.contains("source_fingerprint_digest"));
    assert!(!dumped.contains(&fp('a')) && !out1.markdown.contains(&fp('a')));
    assert_eq!(
        pyjson::dumps(out1.json.at("evidence_payload").at("entities"), true),
        pyjson::dumps(out2.json.at("evidence_payload").at("entities"), true)
    );
    assert_eq!(
        pyjson::dumps(out1.json.at("evidence_payload").at("summary"), true),
        pyjson::dumps(out2.json.at("evidence_payload").at("summary"), true)
    );
    assert!(out1.markdown.contains("GST/BAS configuration: reconciled"));
    assert!(
        out1.markdown
            .contains("None. Core entity attributes and GST/BAS configuration reconciled")
    );
    assert!(out1.markdown.contains(DIGEST_SCOPE_NOTICE));
    assert!(out1.markdown.contains(REVIEW_NOTICE));
}

#[test]
fn classifies_missing_mismatch_checksum_drifts_and_redacts_invalid_ids() {
    let abn_bad = "80000000002";
    let abn_co = j3("53", "004085", "616");
    let abn_part = j3("61", "000000", "002");
    let s1_ents = format!(
        concat!(
            r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_bad}","acn":"004085617","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-01"}},"#,
            r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_co}","gst_basis":"accrual","bas_frequency":"monthly","group_id":"GRP-01"}},"#,
            r#"{{"entity_id":"ENT-003","entity_type":"smsf","abn":"80000000001","gst_basis":"not_registered","group_id":"GRP-01"}}"#
        ),
        abn_bad = abn_bad,
        abn_co = abn_co
    );
    let s2_ents = format!(
        concat!(
            r#"{{"entity_id":"ENT-001","entity_type":"trust","abn":"{abn_co}","gst_basis":"accrual","bas_frequency":"annual","group_id":"GRP-02"}},"#,
            r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_part}","gst_basis":"accrual","bas_frequency":"monthly","group_id":"GRP-01"}}"#
        ),
        abn_co = abn_co,
        abn_part = abn_part
    );
    let s1 = src("src_pms", "tax_register", &s1_ents, "");
    let s2 = src("xero", "other", &s2_ents, "");
    let out = run_from_str(&doc(&format!("{s1},{s2}"), "")).unwrap();
    assert!(out.json.at("status").is_str("REVIEW"));
    let ev = out.json.at("evidence_payload");
    assert!(ev.at("gst_bas_status").is_str("drift"));
    let sum = ev.at("summary");
    for (key, n) in [
        ("invalid_abn_acn_checksum_count", 1),
        ("abn_acn_mismatch_count", 2),
        ("entity_type_or_group_drift_count", 1),
        ("gst_bas_config_drift_count", 1),
        ("missing_in_source_count", 1),
    ] {
        assert_eq!(sum.at(key).as_plain_int(), Some(&n.into()), "{key}");
    }
    let dumped = pyjson::dumps(&out.json, true);
    assert!(!dumped.contains(abn_bad) && !dumped.contains("004085617"));
    assert!(!out.markdown.contains(abn_bad) && !out.markdown.contains("004085617"));
    assert!(dumped.contains(REDACTED_INVALID_ID));
    assert!(out.markdown.contains("GST/BAS configuration: drift"));
}

#[test]
fn flags_missing_identifiers_company_without_acn_and_divergent_abn_acn() {
    let abn_co = j3("53", "004085", "616");
    let s1 = format!(
        concat!(
            r#"{{"source_id":"src_pms","entities":["#,
            r#"{{"entity_id":"ENT-001","entity_type":"individual_associate","gst_basis":"not_registered"}},"#,
            r#"{{"entity_id":"ENT-002","entity_type":"private_company","abn":"{abn_co}","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
            r#"{{"entity_id":"ENT-003","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
        ),
        abn_co = abn_co
    );
    let s2 = format!(
        concat!(
            r#"{{"source_id":"xero","entities":["#,
            r#"{{"entity_id":"ENT-001","entity_type":"individual_associate","gst_basis":"not_registered"}},"#,
            r#"{{"entity_id":"ENT-002","entity_type":"private_company","abn":"{abn_co}","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
            r#"{{"entity_id":"ENT-003","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
        ),
        abn_co = abn_co
    );
    let out = run_from_str(&doc(&format!("{s1},{s2}"), "")).unwrap();
    assert!(out.json.at("status").is_str("REVIEW"));
    let sum = out.json.at("evidence_payload").at("summary");
    assert_eq!(
        sum.at("abn_acn_mismatch_count").as_plain_int(),
        Some(&3.into())
    );
    assert!(out.markdown.contains("lacks both ABN and ACN"));
    assert!(out.markdown.contains("lacks required ASIC ACN"));
    assert!(out.markdown.contains("do not match its 9-digit ACN"));
}

#[test]
fn distinguishes_not_assessed_gst_bas_when_no_source_tracks_tax_config() {
    let abn_co = j3("53", "004085", "616");
    let ent = format!(
        r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","group_id":"GRP-01"}}"#
    );
    let s1 = src(
        "asic_a",
        "corporate_register",
        &ent,
        r#","tracks_tax_config":false"#,
    );
    let s2 = src(
        "asic_b",
        "corporate_register",
        &ent,
        r#","tracks_tax_config":false"#,
    );
    let out = run_from_str(&doc(&format!("{s1},{s2}"), "")).unwrap();
    assert!(out.json.at("status").is_str("PASS"));
    assert!(
        out.json
            .at("evidence_payload")
            .at("gst_bas_status")
            .is_str("not_assessed")
    );
    let sum = out.json.at("evidence_payload").at("summary");
    assert_eq!(
        sum.at("gst_bas_not_assessed_count").as_plain_int(),
        Some(&1.into())
    );
    assert_eq!(
        sum.at("gst_bas_reconciled_count").as_plain_int(),
        Some(&0.into())
    );
    assert!(
        out.markdown
            .contains("GST/BAS configuration: not assessed (no source provided GST/BAS fields)")
    );
    assert!(!out.markdown.contains("consistent GST/BAS"));
}

#[test]
fn classifies_within_source_and_cross_source_duplicates_without_leaking_invalid_keys() {
    let abn_co = j3("53", "004085", "616");
    let abn_part = j3("11", "123456", "780");
    let abn_bad = "80000000002";
    let s1 = format!(
        concat!(
            r#"{{"source_id":"src_a1b2c3d4e5f6a7b8","entities":["#,
            r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
            r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
            r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_bad}","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
            r#"{{"entity_id":"ENT-003","entity_type":"trust","abn":"{abn_bad}","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
        ),
        abn_co = abn_co,
        abn_bad = abn_bad
    );
    let s2 = format!(
        concat!(
            r#"{{"source_id":"xero","entities":["#,
            r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
            r#"{{"entity_id":"ENT-004","entity_type":"private_company","abn":"{abn_part}","acn":"123456780","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
        ),
        abn_co = abn_co,
        abn_part = abn_part
    );
    let s3 = format!(
        concat!(
            r#"{{"source_id":"asic","entities":["#,
            r#"{{"entity_id":"ENT-005","entity_type":"private_company","abn":"{abn_part}","acn":"123456780","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
        ),
        abn_part = abn_part
    );
    let out = run_from_str(&doc(&format!("{s1},{s2},{s3}"), "")).unwrap();
    assert!(out.json.at("status").is_str("REVIEW"));
    assert_eq!(
        out.json
            .at("evidence_payload")
            .at("summary")
            .at("duplicate_entity_key_count")
            .as_plain_int(),
        Some(&5.into())
    );
    assert!(out.markdown.contains("Duplicate entity_id 'ENT-001'"));
    assert!(
        out.markdown
            .contains(&format!("Duplicate abn '{REDACTED_INVALID_ID}'"))
    );
    assert!(!out.markdown.contains(abn_bad));
    assert!(out.markdown.contains("Ambiguous acn '123456780'"));
}

#[test]
fn gst_bas_duplicate_from_one_source_is_not_assessed() {
    let ent_t = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001","gst_basis":"cash","bas_frequency":"quarterly"}"#;
    let ent_n = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001"}"#;
    let dup_one = doc(
        &format!(
            "{},{}",
            src(
                "xpm",
                "practice_management",
                &format!("{ent_t},{ent_t}"),
                ""
            ),
            src(
                "asic",
                "corporate_register",
                ent_n,
                r#","tracks_tax_config":false"#
            ),
        ),
        "",
    );
    let r_dup = run_from_str(&dup_one).unwrap();
    assert!(r_dup.json.at("status").is_str("REVIEW"));
    assert!(
        r_dup
            .json
            .at("evidence_payload")
            .at("gst_bas_status")
            .is_str("not_assessed")
    );
    assert!(r_dup.markdown.contains("only 1 source provided GST/BAS fields; at least 2 distinct sources are required to reconcile"));
}

#[test]
fn gst_bas_one_source_and_disjoint_sources_are_not_assessed() {
    let ent_t = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001","gst_basis":"cash","bas_frequency":"quarterly"}"#;
    let ent_n = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001"}"#;
    let one_clean = doc(
        &format!(
            "{},{}",
            src("xero_au", "ledger", ent_t, ""),
            src(
                "trust_register_fy26",
                "corporate_register",
                ent_n,
                r#","tracks_tax_config":false"#
            ),
        ),
        "",
    );
    let r_one = run_from_str(&one_clean).unwrap();
    assert!(r_one.json.at("status").is_str("PASS"));
    assert!(
        r_one
            .markdown
            .contains("only 1 source provided GST/BAS fields")
    );
    assert!(!r_one.markdown.contains("no source provided GST/BAS fields"));

    let ent2 = r#"{"entity_id":"ENT-002","entity_type":"trust","abn":"51824753556","gst_basis":"accrual","bas_frequency":"monthly"}"#;
    let disjoint = doc(
        &format!(
            "{},{}",
            src("src_01", "ledger", ent_t, ""),
            src("src_02", "other", ent2, "")
        ),
        "",
    );
    let r_dis = run_from_str(&disjoint).unwrap();
    assert!(
        r_dis
            .json
            .at("evidence_payload")
            .at("gst_bas_status")
            .is_str("not_assessed")
    );
    assert!(
        r_dis
            .markdown
            .contains("no entity had GST/BAS fields in 2+ distinct sources")
    );
}

#[test]
fn gst_bas_mixed_reconciled_and_not_assessed_reports_partially_assessed() {
    let e1 = r#"{"entity_id":"ENT-001","entity_type":"trust","abn":"80000000001","gst_basis":"cash","bas_frequency":"quarterly"}"#;
    let e2 = r#"{"entity_id":"ENT-002","entity_type":"trust","abn":"51824753556"}"#;
    let d = doc(
        &format!(
            "{},{}",
            src(
                "practice_register_01",
                "practice_management",
                &format!("{e1},{e2}"),
                r#","tracks_tax_config":false"#
            ),
            src(
                "xero",
                "ledger",
                &format!("{e1},{e2}"),
                r#","tracks_tax_config":false"#
            ),
        ),
        "",
    );
    let out = run_from_str(&d).unwrap();
    assert!(out.json.at("status").is_str("PASS"));
    assert!(
        out.json
            .at("evidence_payload")
            .at("gst_bas_status")
            .is_str("partially_assessed")
    );
    assert!(out.markdown.contains("partially assessed (some entities were reconciled whilst others lacked GST/BAS fields from 2+ distinct sources)"));
    assert!(
        out.markdown
            .contains("Supplied entity identity, entity type and group attributes matched")
    );
    assert!(!out.markdown.contains("consistent GST/BAS"));
}

#[test]
fn writes_json_and_markdown_workpapers_atomically() {
    let dir = TempDir::new();
    let inp = dir.join("register.json");
    let abn_co = j3("53", "004085", "616");
    let s1 = src(
        "src_pms",
        "practice_management",
        &format!(
            r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-H1-01"}}"#
        ),
        "",
    );
    let s2 = src(
        "xero",
        "ledger",
        &format!(
            r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-H1-01"}}"#
        ),
        "",
    );
    fs::write(&inp, doc(&format!("{s1},{s2}"), "")).unwrap();
    let out_j = dir.join("out.json");
    let out_m = dir.join("out.md");
    let res = run_file(&inp, Some(&out_j), Some(&out_m)).unwrap();
    assert!(res.json.at("status").is_str("PASS"));
    assert!(
        fs::read_to_string(&out_j)
            .unwrap()
            .contains("\"status\": \"PASS\"")
    );
    assert!(
        fs::read_to_string(&out_m)
            .unwrap()
            .contains("Entity Register Reconciliation Workpaper")
    );
    assert!(run_file(&inp, None, None).is_ok());
    assert!(run_file(&dir.join("missing.json"), None, None).is_err());
    assert!(run_file(&inp, Some(&inp), None).is_err());
}
