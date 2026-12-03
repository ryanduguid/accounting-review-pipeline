// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Feature-gated behaviour oracle interface used only by migration checks.
pub use crate::pyjson::{Json, PyStr};
use crate::{
    Result,
    decimal::Decimal,
    loader::{self, SourceSnapshot},
    models::*,
    pyjson, pypath,
};
use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

pub fn encode(value: &Json) -> String {
    pyjson::canonical(value)
}
pub fn decimal_digits() -> Vec<char> {
    crate::tables::DECIMAL_ZEROS
        .iter()
        .flat_map(|&zero| (zero..zero + 10).filter_map(char::from_u32))
        .collect()
}

fn text(value: &Json) -> Result<String> {
    value
        .as_pystr()
        .map(|s| s.to_utf8().unwrap_or_else(|| s.os_text()))
        .ok_or_else(|| "probe requires a string".into())
}
fn path(value: &Json) -> Result<PathBuf> {
    let raw = value.as_pystr().ok_or("probe requires a string")?.os_text();
    Ok(PathBuf::from(pypath::encode_os(&pypath::display(&raw))))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(value: &str) -> Result<Vec<u8>> {
    if !value.len().is_multiple_of(2) || !value.is_ascii() {
        return Err("invalid probe hex".into());
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| {
            u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16)
                .map_err(|_| "invalid probe hex".into())
        })
        .collect()
}
fn snapshot(request: &Json) -> Result<SourceSnapshot> {
    Ok(SourceSnapshot::new(
        &path(request.at("path"))?,
        unhex(&text(request.at("hex"))?)?,
    ))
}
fn tb_json(r: TrialBalanceRow) -> Json {
    Json::object([
        ("report_date", Json::str(&r.report_date.iso())),
        ("tenant", Json::str(&r.tenant)),
        ("section", Json::str(&r.section)),
        ("account_id", Json::str(&r.account_id)),
        ("account_name", Json::str(&r.account_name)),
        ("account_code", Json::str(&r.account_code)),
        ("debit", Json::str(&r.debit.to_sci_string())),
        ("credit", Json::str(&r.credit.to_sci_string())),
        ("ytd_debit", Json::str(&r.ytd_debit.to_sci_string())),
        ("ytd_credit", Json::str(&r.ytd_credit.to_sci_string())),
    ])
}
#[expect(
    clippy::too_many_lines,
    reason = "one branch per CSV kind the probe reads"
)]
fn csv(request: &Json) -> Result<Json> {
    let snapshot = snapshot(request)?;
    let kind = text(request.at("kind"))?;
    let rows = match kind.as_str() {
        "trial_balance" => loader::load_canonical_tb(&snapshot)?
            .into_iter()
            .map(tb_json)
            .collect(),
        "open_items" => loader::load_open_items(&snapshot)?
            .into_iter()
            .map(|r| {
                Json::object([
                    ("item_id", Json::str(&r.item_id)),
                    ("severity", Json::str(&r.severity)),
                    ("owner", Json::str(&r.owner)),
                    ("due_date", Json::str(&r.due_date.iso())),
                    ("status", Json::str(&r.status)),
                    ("description", Json::str(&r.description)),
                    ("resolution", Json::str(&r.resolution)),
                ])
            })
            .collect(),
        "activity_statement" => loader::load_activity_statement(&snapshot)?
            .into_iter()
            .map(|r| {
                Json::object([
                    ("label", Json::str(&r.label)),
                    ("amount", Json::str(&r.amount.to_sci_string())),
                ])
            })
            .collect(),
        "gst_control_gl" => loader::load_gst_control(&snapshot)?
            .into_iter()
            .map(|r| {
                Json::object([
                    ("posted_on", Json::str(&r.posted_on.iso())),
                    ("account_id", Json::str(&r.account_id)),
                    ("account_name", Json::str(&r.account_name)),
                    ("debit", Json::str(&r.debit.to_sci_string())),
                    ("credit", Json::str(&r.credit.to_sci_string())),
                    ("description", Json::str(&r.description)),
                ])
            })
            .collect(),
        "bank_rec" => loader::load_bank_rec(&snapshot)?
            .into_iter()
            .map(|r| {
                Json::object([
                    ("account_id", Json::str(&r.account_id)),
                    (
                        "statement_balance",
                        Json::str(&r.statement_balance.to_sci_string()),
                    ),
                    ("gl_balance", Json::str(&r.gl_balance.to_sci_string())),
                ])
            })
            .collect(),
        "tie_out_matrix" => loader::load_tie_out_matrix(&snapshot)?
            .into_iter()
            .map(|r| {
                Json::object([
                    ("statement_line", Json::str(&r.statement_line)),
                    ("workpaper_ref", Json::str(&r.workpaper_ref)),
                    ("source_file", Json::str(&r.source_file)),
                    ("status", Json::str(&r.status)),
                ])
            })
            .collect(),
        "prior_findings" => loader::load_prior_findings(&snapshot)?
            .into_iter()
            .map(|r| {
                Json::object([
                    ("finding_code", Json::str(&r.finding_code)),
                    ("slot", Json::str(&r.slot)),
                    ("status", Json::str(&r.status)),
                ])
            })
            .collect(),
        _ => return Err("unsupported probe CSV kind".into()),
    };
    Ok(Json::Array(rows))
}
/// The frozen Python baseline predates the queue command, so CLI output
/// compared with it drops `queue` from the command choices.
/// The CLI text without the native additions the frozen baseline lacks: the
/// queue command and the ias profile.
fn without_queue_command(text: &str) -> String {
    text.replace("{gate,view,queue,compare,", "{gate,view,compare,")
        .replace("'view', 'queue', 'compare'", "'view', 'compare'")
        .replace("{bas,ias,month_end,year_end}", "{bas,month_end,year_end}")
        .replace("'bas', 'ias', 'month_end'", "'bas', 'month_end'")
        .replace("one of bas, ias, month_end", "one of bas, month_end")
        .replace("one of: bas, ias, month_end", "one of: bas, month_end")
}
#[expect(clippy::too_many_lines, reason = "one match arm per probe operation")]
fn operation(request: &Json) -> Result<Json> {
    match text(request.at("op"))?.as_str() {
        "cli" => {
            let Json::Array(args) = request.at("args") else {
                return Err("probe CLI arguments must be a list".into());
            };
            let args = args
                .iter()
                .map(|value| text(value).map(std::ffi::OsString::from))
                .collect::<Result<Vec<_>>>()?;
            let output = request.get("output_files").map(path).transpose()?;
            let (code, out, err) = crate::stdio::capture(|| crate::cli::main(args));
            let mut result = vec![
                ("code", Json::int(code.into())),
                ("stdout", Json::str(&without_queue_command(&out))),
                ("stderr", Json::str(&without_queue_command(&err))),
            ];
            if let Some(output) = output {
                result.push((
                    "files",
                    Json::Array(
                        crate::report::PACK_NAMES
                            .iter()
                            .map(|name| {
                                fs::read(output.join(name))
                                    .map_or(Json::Null, |bytes| Json::str(&hex(&bytes)))
                            })
                            .collect(),
                    ),
                ));
            }
            Ok(Json::Object(
                result
                    .into_iter()
                    .map(|(key, value)| (PyStr::from(key), value))
                    .collect(),
            ))
        }
        "money" => {
            let value = if matches!(request.at("value"), Json::Null) {
                None
            } else {
                Some(text(request.at("value"))?)
            };
            Ok(Json::str(
                &loader::parse_money(value.as_deref(), "Amount", 2, Path::new("input.csv"))?
                    .to_sci_string(),
            ))
        }
        "date" => Ok(Json::str(
            &loader::parse_iso_date(
                &text(request.at("value"))?,
                "Date",
                Path::new("input.csv"),
                Some(2),
            )?
            .iso(),
        )),
        "csv" => csv(request),
        "parse_pack_json" => crate::viewer::parse_json(&unhex(&text(request.at("hex"))?)?),
        "output_guard" => {
            let output =
                crate::report::require_output_outside_repository(&path(request.at("path"))?)?;
            Ok(Json::Str(PyStr::from_os_text(&pypath::decode_os(
                output.as_os_str(),
            ))))
        }
        "format_money" => {
            let value = Decimal::parse(&text(request.at("value"))?)
                .map_err(|_| "invalid probe decimal".to_owned())?;
            Ok(Json::str(&crate::report::money(&value)?))
        }
        "tb_integrity" => {
            let path = path(request.at("path"))?;
            let rows =
                loader::load_canonical_tb(&SourceSnapshot::capture(&path, "Trial-balance file")?)?;
            let (movement, ytd) = crate::engine::tb_balanced(&rows)?;
            Ok(Json::object([
                ("movement", Json::str(&movement.to_sci_string())),
                ("ytd", Json::str(&ytd.to_sci_string())),
                ("rows", Json::Array(rows.into_iter().map(tb_json).collect())),
            ]))
        }
        "review_note" => {
            let r =
                loader::load_reviewer_acknowledgement(Some(&path(request.at("path"))?))?.unwrap();
            Ok(Json::object([
                ("reviewer_initials", Json::str(&r.reviewer_initials)),
                ("reviewed_on", Json::str(&r.reviewed_on.iso())),
                ("comment", Json::str(&r.comment)),
            ]))
        }
        "self_review" => {
            let r = loader::load_self_review(&snapshot(request)?, &text(request.at("profile"))?)?;
            Ok(Json::object([
                ("preparer_initials", Json::str(&r.preparer_initials)),
                ("prepared_on", Json::str(&r.prepared_on.iso())),
                ("engagement_type", Json::str(&r.engagement_type)),
                ("period_end", Json::str(&r.period_end.iso())),
                (
                    "assertions",
                    Json::Object(
                        r.assertions
                            .iter()
                            .map(|(k, v)| (PyStr::from(k.as_str()), Json::Bool(*v)))
                            .collect(),
                    ),
                ),
            ]))
        }
        "review_pack" => {
            let dir = path(request.at("pack"))?;
            let profile = text(request.at("profile"))?;
            let tolerance = Decimal::parse(&text(request.at("tolerance"))?)
                .map_err(|_| "invalid probe tolerance".to_owned())?;
            let note = request.get("note").map(path).transpose()?;
            let documents = match request.get("documents") {
                Some(Json::Array(paths)) => paths.iter().map(path).collect::<Result<Vec<_>>>()?,
                _ => Vec::new(),
            };
            let pack =
                crate::engine::review_pack(&profile, &dir, note.as_deref(), tolerance, &documents)?;
            let rendered = crate::report::rendered(&pack)?;
            Ok(Json::object([
                ("pack", crate::report::as_json(&pack)?),
                (
                    "files",
                    Json::Array(
                        rendered
                            .iter()
                            .map(|bytes| Json::str(&hex(bytes)))
                            .collect(),
                    ),
                ),
            ]))
        }
        "document_value" => Ok(Json::str(&crate::documents::field_value(
            &text(request.at("field"))?,
            request.at("value"),
        )?)),
        "document_extract" => Ok(crate::documents::extract(&text(request.at("text"))?)),
        "view" => {
            let pack = crate::viewer::verify_pack(&path(request.at("pack"))?)?;
            Ok(pack.document)
        }
        "compare" => crate::comparison::compare_packs(
            &path(request.at("previous"))?,
            &path(request.at("current"))?,
        ),
        _ => Err("unsupported probe operation".into()),
    }
}
pub fn evaluate(request: &str) -> Result<String> {
    let request = pyjson::loads(request).map_err(|e| format!("invalid probe request: {e:?}"))?;
    let result = match operation(&request) {
        Ok(value) => Json::object([("ok", value)]),
        Err(e) => Json::object([("error", Json::str(&without_queue_command(&e)))]),
    };
    Ok(pyjson::canonical(&result))
}
/// Set by the probe binary: the frozen Python baseline predates the pack's
/// `producer` block, so CLI runs compared with it record none.
pub static OMIT_PRODUCER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn main() -> i32 {
    OMIT_PRODUCER.store(true, std::sync::atomic::Ordering::Relaxed);
    serve(io::stdin().lock(), io::stdout().lock())
}

fn serve(input: impl BufRead, mut output: impl Write) -> i32 {
    for line in input.lines() {
        let result = line
            .map_err(|e| e.to_string())
            .and_then(|line| evaluate(&line));
        let result = match result {
            Ok(value) => value,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
        if writeln!(output, "{result}")
            .and_then(|()| output.flush())
            .is_err()
        {
            return 1;
        }
    }
    0
}
pub fn equivalent(left: &str, right: &str) -> Result<bool> {
    let a = pyjson::loads(left).map_err(|e| format!("invalid oracle result: {e:?}"))?;
    let b = pyjson::loads(right).map_err(|e| format!("invalid native result: {e:?}"))?;
    Ok(pyjson::canonical(&a) == pyjson::canonical(&b))
}

pub fn decode(text: &str) -> Result<Json> {
    pyjson::loads(text).map_err(|e| format!("invalid fixture JSON: {e:?}"))
}

pub fn example_document(profile: &str, directory: &Path, tolerance: &str) -> Result<Json> {
    example_document_with_documents(profile, directory, tolerance, &[])
}
pub fn example_document_with_documents(
    profile: &str,
    directory: &Path,
    tolerance: &str,
    documents: &[PathBuf],
) -> Result<Json> {
    let tolerance =
        Decimal::parse(tolerance).map_err(|_| "invalid fixture tolerance".to_owned())?;
    crate::report::as_json(&crate::engine::review_pack(
        profile, directory, None, tolerance, documents,
    )?)
}

pub fn render_pack(document: &Json) -> Result<[Vec<u8>; 3]> {
    crate::viewer::verify_top_level(document)?;
    crate::viewer::verify_schema(document)?;
    let findings = document.at("findings").as_array().expect("verified list");
    for item in findings {
        for field in crate::report::CSV_FIELDS {
            if item
                .at(field)
                .as_pystr()
                .and_then(|s| s.to_utf8())
                .is_none()
            {
                return Err("fixture finding fields must be strings".into());
            }
        }
    }
    let sources = document
        .at("source_sha256")
        .as_object()
        .expect("verified object");
    let evidence = sources
        .iter()
        .map(|(slot, value)| SourceEvidence {
            slot: slot.to_utf8().unwrap(),
            filename: value.at("filename").as_pystr().unwrap().to_utf8().unwrap(),
            sha256: value.at("sha256").as_pystr().unwrap().to_utf8().unwrap(),
        })
        .collect();
    crate::report::rendered(&crate::viewer::canonical_pack(document, evidence)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_paths_preserve_literal_private_use_characters() {
        for name in [
            "case\u{10f7ff}\u{10f800}.csv",
            "case\u{10f7ff}\u{10f7ff}.csv",
        ] {
            let value = Json::str(name);
            let resolved = path(&value).unwrap();
            assert_eq!(
                pypath::decode_os(resolved.as_os_str()),
                value.as_pystr().unwrap().os_text(),
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn guarded_output_reply_preserves_non_utf8_path_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let scratch = crate::test_support::TempDir::new();
        let output = std::fs::canonicalize(&scratch.0)
            .unwrap()
            .join(std::ffi::OsStr::from_bytes(b"fabricated-\xff"));
        let encoded = Json::Str(PyStr::from_os_text(&pypath::decode_os(output.as_os_str())));
        let request = Json::object([("op", Json::str("output_guard")), ("path", encoded.clone())]);
        assert_eq!(
            evaluate(&pyjson::canonical(&request)).unwrap(),
            pyjson::canonical(&Json::object([("ok", encoded)])),
        );
        assert!(!output.exists());
    }

    #[test]
    fn probe_stops_processing_requests_when_a_reply_cannot_be_flushed() {
        #[derive(Default)]
        struct ClosedOutput(Vec<u8>);

        impl Write for ClosedOutput {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }

        let mut input = &b"{\"op\":\"unknown\"}\n{\"op\":\"another\"}\n"[..];
        let mut output = ClosedOutput::default();
        assert_eq!(serve(&mut input, &mut output), 1);
        assert_eq!(output.0, b"{\"error\":\"unsupported probe operation\"}\n");
        assert_eq!(input, b"{\"op\":\"another\"}\n");
    }

    #[test]
    fn missing_example_directory_preserves_the_original_diagnostic() {
        let scratch = crate::test_support::TempDir::new();
        let missing = scratch.join("missing-pack");
        assert_eq!(
            example_document("bas", &missing, "0.01").unwrap_err(),
            format!("pack directory does not exist: {}.", pypath::text(&missing))
        );
        assert!(!missing.exists());
    }

    #[test]
    fn rendering_refuses_a_finding_that_cannot_be_written_as_utf8() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/bas-not-ready");
        let mut document = example_document("bas", &fixtures, "0.01").unwrap();
        assert!(render_pack(&document).is_ok());

        let findings = document
            .get_mut("findings")
            .and_then(Json::as_array_mut)
            .expect("expected a list of findings");
        let reason = findings[0].get_mut("reason").expect("expected a reason");
        *reason = decode(r#""fabricated \uD800""#).unwrap();

        crate::viewer::verify_schema(&document).unwrap();
        assert_eq!(
            render_pack(&document).unwrap_err(),
            "fixture finding fields must be strings"
        );
    }

    #[test]
    fn dropping_the_queue_command_leaves_the_frozen_command_choices() {
        let (code, _, usage) = crate::stdio::capture(|| crate::cli::main(vec!["--".into()]));
        assert_eq!(code, 1);
        assert!(usage.contains("queue"), "{usage}");
        assert!(
            without_queue_command(&usage).starts_with(
                "usage: review-ready [-h] {gate,view,compare,intake,view-document} ...\n"
            ),
            "{usage}"
        );
        let (code, _, choice) = crate::stdio::capture(|| crate::cli::main(vec!["unknown".into()]));
        assert_eq!(code, 1);
        assert!(choice.contains("'queue'"), "{choice}");
        assert!(
            without_queue_command(&choice)
                .contains("(choose from 'gate', 'view', 'compare', 'intake', 'view-document')"),
            "{choice}"
        );
    }

    #[test]
    fn malformed_probe_requests_are_answered_with_their_error() {
        for (request, error) in [
            (r#"{"op":5}"#, "probe requires a string"),
            (
                r#"{"op":"parse_pack_json","hex":"zz"}"#,
                "invalid probe hex",
            ),
            (r#"{"op":"cli","args":[5]}"#, "probe requires a string"),
            (
                r#"{"op":"review_pack","pack":"p","profile":"bas","tolerance":"x"}"#,
                "invalid probe tolerance",
            ),
        ] {
            assert_eq!(
                evaluate(request).unwrap(),
                pyjson::canonical(&Json::object([("error", Json::str(error))])),
                "{request}"
            );
        }
    }

    #[test]
    fn review_pack_probe_renders_pack_and_attachments() {
        let scratch = crate::test_support::TempDir::new();
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let inv = examples.join("document-intake/invoice.txt");
        let opts = crate::documents::IntakeOptions {
            source: &inv,
            text: &inv,
            output: &scratch.join("bundle"),
            entity: "Cedar and Pine Consulting Pty Ltd",
            period: "2026-03-31",
            origin: "manual",
            version: "",
        };
        let bundle = crate::documents::create_intake(opts).unwrap();
        let note = scratch.join("note.json");
        let note_json = r#"{"reviewer_initials":"XY","reviewed_on":"2026-04-12","comment":"Ok"}"#;
        fs::write(&note, note_json).unwrap();
        let bas = examples.join("bas-ready").to_string_lossy().into_owned();
        let docs = Json::Array(vec![Json::str(&bundle.to_string_lossy())]);
        let req = Json::object([
            ("op", Json::str("review_pack")),
            ("pack", Json::str(&bas)),
            ("profile", Json::str("bas")),
            ("tolerance", Json::str(".010")),
            ("note", Json::str(&note.to_string_lossy())),
            ("documents", docs),
        ]);
        let res = decode(&evaluate(&encode(&req)).unwrap()).unwrap();
        let ok = res.at("ok");
        assert!(matches!(
            ok.at("pack").at("acknowledgement"),
            Json::Object(_)
        ));
        assert!(matches!(ok.at("files"), Json::Array(files) if files.len() == 3));
        let plain = Json::object([
            ("op", Json::str("review_pack")),
            ("pack", Json::str(&bas)),
            ("profile", Json::str("bas")),
            ("tolerance", Json::str("0.01")),
        ]);
        assert!(
            decode(&evaluate(&encode(&plain)).unwrap())
                .unwrap()
                .get("ok")
                .is_some()
        );
    }

    #[test]
    fn probe_stops_at_a_request_line_that_is_not_utf8() {
        let mut output = Vec::new();
        assert_eq!(serve(&b"\xff\n"[..], &mut output), 1);
        assert!(output.is_empty());
    }
}
