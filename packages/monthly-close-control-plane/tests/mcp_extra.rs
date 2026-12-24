// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Integration tests for the read-only MCP tools in `mcp_extra`:
//! health-check, schedule-tieout, bank-prep, clearing-tieout,
//! inter-entity-tieout, entity-register, payment-check and query-digest.

#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{
    beneath::Root,
    clearing_tieout, mcp,
    pyjson::{self, Json},
};
use std::{fs, path::Path};

fn call_tool(root: &Root, name: &str, arguments: &str) -> (String, bool) {
    let request = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{name}","arguments":{arguments}}}}}"#
    );
    let reply = mcp::handle(&request, root).expect("tools/call replies");
    let result = reply.at("result");
    let text = result.at("content").as_array().unwrap()[0]
        .at("text")
        .as_pystr()
        .unwrap()
        .to_utf8()
        .unwrap();
    (text, result.at("isError").as_bool().unwrap())
}

fn assert_pass(root: &Root, tool: &str, args: &str) {
    let (text, is_err) = call_tool(root, tool, args);
    assert!(!is_err, "{tool}: {text}");
    assert!(
        pyjson::loads(&text).unwrap().at("status").is_str("PASS"),
        "{tool}: {text}"
    );
}

fn make_aba(t_bsb: &str, t_acct: &str, bsb: &str, acct: &str) -> String {
    let header = format!(
        "0{:17}01NAB{:7}{:<26}309001{:<12}091226{:40}",
        "", "", "VARROCK VENTURES PTY LTD", "SUPPLIERS", ""
    );
    let cents = 12_500u64;
    let detail = format!(
        "1{bsb}{acct:>9} 50{cents:010}{:<32}{:<18}{t_bsb}{t_acct:>9}{:<16}00000000",
        "LUMBRIDGE SUPPLIES", "INV-101", "VARROCK VENTURES"
    );
    let trailer = format!(
        "7999-999{:12}{cents:010}{cents:010}{:010}{:24}{:06}{:40}",
        "", 0, "", 1, ""
    );
    format!("{header}\n{detail}\n{trailer}\n")
}

fn write_clearing_and_inter_entity(dir: &Path) {
    fs::write(
        dir.join("clearing.json"),
        concat!(
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":["#,
            r#"{"account_kind":"gst_control","account_code":"820","gl_balance_cents":10000,"source_balance_cents":10000,"gst_basis":"accrual","reconciling_items":[]},"#,
            r#"{"account_kind":"paygw_payable","account_code":"825","gl_balance_cents":25000,"source_balance_cents":25000,"stp_ytd_paygw_cents":100000,"reconciling_items":[]},"#,
            r#"{"account_kind":"super_payable","account_code":"826","gl_balance_cents":15000,"source_balance_cents":15000,"reconciling_items":[]},"#,
            r#"{"account_kind":"wages_payable","account_code":"804","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[]},"#,
            r#"{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":35000,"source_balance_cents":35000,"reconciling_items":[]}]}"#
        ),
    )
    .unwrap();
    let fp = "a".repeat(64);
    fs::write(
        dir.join("inter.json"),
        format!(
            concat!(
                r#"{{"reporting_period":"2026-06-30","currency":"AUD","max_timing_days":5,"entities":["#,
                r#"{{"entity_id":"ent_000000000000000a","counterparty_id":"ent_000000000000000b","entity_type":"trust","reporting_period":"2026-06-30","account_code":"1-2100","currency":"AUD","opening_balance_cents":100000,"closing_balance_cents":150000,"source_fingerprint":"{fp}","movements":[{{"tx_id":"TX-001","date":"2026-06-15","amount_cents":50000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}}]}},"#,
                r#"{{"entity_id":"ent_000000000000000b","counterparty_id":"ent_000000000000000a","entity_type":"trust","reporting_period":"2026-06-30","account_code":"2-2100","currency":"AUD","opening_balance_cents":-100000,"closing_balance_cents":-150000,"source_fingerprint":"{fp}","movements":[{{"tx_id":"TX-002","date":"2026-06-15","amount_cents":-50000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}}]}}]}}"#
            ),
            fp = fp
        ),
    )
    .unwrap();
}

#[test]
fn health_check_schedule_tieout_and_bank_prep_run_read_only() {
    let dir = temp::TempDir::new();
    fs::write(
        dir.join("contacts.csv"),
        "ContactName,TaxNumber\nClean Co,\n",
    )
    .unwrap();
    fs::write(
        dir.join("tb.csv"),
        "AccountCode,ClosingBalance\n130,900.00\n",
    )
    .unwrap();
    fs::write(
        dir.join("sched.csv"),
        "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n\
         prepaid_expenses,130,1000.00,200.00,300.00,900.00\n",
    )
    .unwrap();
    let line = "Date,Reference,Amount\n2026-10-01,DEP1,100.00\n";
    fs::write(dir.join("stmt.csv"), line).unwrap();
    fs::write(dir.join("led.csv"), line).unwrap();
    fs::write(
        dir.join("txs.csv"),
        "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n\
         2026-10-15,400,Clean Co,Service,INV-1,GST on Expenses,10.00,0.00\n",
    )
    .unwrap();

    let root = Root::open(&dir.0).unwrap();
    assert_pass(&root, "health-check", r#"{"contacts":"contacts.csv"}"#);
    assert_pass(
        &root,
        "health-check",
        r#"{"contacts":"contacts.csv","transactions":"txs.csv","as_of":"2026-10-31","period_start":"2026-10-01","period_end":"2026-10-31","stale_days":30,"duplicate_window_days":7,"concentration_pct":30}"#,
    );
    assert_pass(
        &root,
        "schedule-tieout",
        r#"{"schedule":"sched.csv","trial_balance":"tb.csv"}"#,
    );
    assert_pass(
        &root,
        "bank-prep",
        r#"{"statement":"stmt.csv","ledger":"led.csv","opening_statement":"500.00","closing_statement":"600.00","opening_ledger":"500.00","closing_ledger":"600.00"}"#,
    );
}

#[test]
fn clearing_inter_entity_and_entity_register_run_read_only() {
    let dir = temp::TempDir::new();
    write_clearing_and_inter_entity(&dir.0);
    let abn = format!("53{}616", "004085");
    fs::write(
        dir.join("reg.json"),
        format!(
            concat!(
                r#"{{"schema_version":1,"as_of":"2026-06-30","sources":["#,
                r#"{{"source_id":"src_pms","source_kind":"practice_management","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}}]}},"#,
                r#"{{"source_id":"xero","source_kind":"ledger","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}}]}}]}}"#
            ),
            abn = abn
        ),
    )
    .unwrap();

    let root = Root::open(&dir.0).unwrap();
    for (tool, file) in [
        ("clearing-tieout", "clearing.json"),
        ("inter-entity-tieout", "inter.json"),
        ("entity-register", "reg.json"),
    ] {
        assert_pass(&root, tool, &format!(r#"{{"input":"{file}"}}"#));
    }
}

#[test]
fn payment_check_and_query_digest_run_read_only() {
    let dir = temp::TempDir::new();
    let bsb = format!("{}-{}", "062", "000");
    let acct = format!("{}{}", "1234", "5678");
    let t_bsb = format!("{}-{}", "082", "001");
    let t_acct = format!("{}{}", "9876", "5432");
    fs::write(
        dir.join("batch.aba"),
        make_aba(&t_bsb, &t_acct, &bsb, &acct),
    )
    .unwrap();
    let baseline = Json::object([
        ("schema_version", Json::int(1)),
        ("digest_key", Json::str(&"ab".repeat(32))),
        (
            "suppliers",
            Json::Array(vec![Json::object([
                ("account_title", Json::str("LUMBRIDGE SUPPLIES")),
                ("bsb", Json::str(&bsb)),
                ("account_number", Json::str(&acct)),
                ("supplier_ref", Json::str("INV-101")),
            ])]),
        ),
    ]);
    fs::write(dir.join("base.json"), pyjson::dumps(&baseline, true)).unwrap();
    fs::write(
        dir.join("empty.json"),
        r#"{"schema_version":1,"queries":[]}"#,
    )
    .unwrap();

    let root = Root::open(&dir.0).unwrap();
    assert_pass(
        &root,
        "payment-check",
        r#"{"aba":"batch.aba","baseline":"base.json","as_of":"2026-12-09T00:00:00Z"}"#,
    );
    let (text, is_err) = call_tool(&root, "query-digest", r#"{"inputs":["empty.json"]}"#);
    assert!(!is_err, "{text}");
    let digest = pyjson::loads(&text).unwrap();
    assert!(digest.at("status").is_str("PASS"));
    assert_eq!(digest.at("draft_only").as_bool(), Some(true));
}

fn assert_tool_err(root: &Root, tool: &str, args: &str, expected: &str) {
    let (text, is_err) = call_tool(root, tool, args);
    assert!(is_err, "{tool} should error for {args}: {text}");
    assert!(
        text.contains(expected),
        "{tool}: expected '{expected}' in '{text}'"
    );
}

#[test]
fn extra_tools_refuse_invalid_args_and_bad_utf8() {
    let dir = temp::TempDir::new();
    let contacts = "ContactName,TaxNumber\nClean Co,\n";
    let stmt = "Date,Reference,Amount\n2026-10-01,DEP1,100.00\n";
    fs::write(dir.join("contacts.csv"), contacts).unwrap();
    fs::write(dir.join("stmt.csv"), stmt).unwrap();
    fs::write(dir.join("bad_utf8.bin"), [0xff, 0xfe]).unwrap();
    let root = Root::open(&dir.0).unwrap();

    for (tool, args, expected) in [
        (
            "health-check",
            r#"{"contacts":"contacts.csv","as_of":"not-a-date"}"#,
            "invalid as_of date; expected YYYY-MM-DD",
        ),
        (
            "health-check",
            r#"{"contacts":"contacts.csv","stale_days":true}"#,
            "stale_days must be an integer.",
        ),
        (
            "health-check",
            r#"{"contacts":"contacts.csv","stale_days":99999999999999}"#,
            "stale_days must be an integer.",
        ),
        (
            "health-check",
            r#"{"contacts":"bad_utf8.bin"}"#,
            "cannot read contacts CSV:",
        ),
        (
            "clearing-tieout",
            r#"{"input":"bad_utf8.bin"}"#,
            "cannot read clearing-tieout input:",
        ),
        (
            "bank-prep",
            r#"{"statement":"stmt.csv","ledger":"stmt.csv","opening_statement":"bad","closing_statement":"1.00","opening_ledger":"1.00","closing_ledger":"1.00"}"#,
            "opening_statement",
        ),
    ] {
        assert_tool_err(&root, tool, args, expected);
    }
}

#[test]
fn extra_tools_refuse_escape_paths_missing_files_and_direct_root_miss() {
    let dir = temp::TempDir::new();
    let root = Root::open(&dir.0).unwrap();

    for (tool, args, expected) in [
        ("schedule-tieout", r#"{}"#, "schedule is required."),
        (
            "inter-entity-tieout",
            r#"{"input":"../outside.json"}"#,
            "give a path relative to the server's directory",
        ),
        (
            "entity-register",
            r#"{"input":"/abs.json"}"#,
            "give a path relative to the server's directory",
        ),
        ("payment-check", r#"{"aba":"missing.aba"}"#, "missing.aba"),
        (
            "query-digest",
            r#"{"inputs":[]}"#,
            "inputs must be a non-empty list of paths.",
        ),
    ] {
        assert_tool_err(&root, tool, args, expected);
    }

    let missing = root.join("absent.json").unwrap();
    let err = root
        .within(|| clearing_tieout::run_file(&missing, None, None))
        .err()
        .expect("missing file fails under root");
    assert!(err.contains("cannot read clearing-tieout input:"), "{err}");
}

#[cfg(unix)]
#[test]
fn extra_tools_refuse_symlinks_under_root() {
    let dir = temp::TempDir::new();
    let outside = temp::TempDir::new();
    let target = outside.join("secret.json");
    fs::write(&target, r#"{"schema_version":1,"queries":[]}"#).unwrap();
    std::os::unix::fs::symlink(&target, dir.join("link.json")).unwrap();
    let root = Root::open(&dir.0).unwrap();
    for (tool, args) in [
        ("health-check", r#"{"contacts":"link.json"}"#),
        ("clearing-tieout", r#"{"input":"link.json"}"#),
        ("query-digest", r#"{"inputs":["link.json"]}"#),
    ] {
        let (text, is_err) = call_tool(&root, tool, args);
        assert!(is_err, "{tool} must refuse symlink: {text}");
        assert!(text.contains("link"), "{tool}: {text}");
    }
}
