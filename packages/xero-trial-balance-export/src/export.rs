// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::{
    Failure, Result, amount,
    http::{self, Credentials, Http},
    publication,
    pyjson::Json,
    pytext, report,
    tokens::TokenSession,
};
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

pub fn validated_connections(value: &Json) -> Result<&[Json]> {
    let Json::Array(items) = value else {
        return Err(Failure::message(
            "error: Xero connections response is not a list.",
        ));
    };
    for (index, item) in items.iter().enumerate() {
        if !matches!(item, Json::Object(_)) {
            return Err(Failure::message(format!(
                "error: Xero connection {} is not an object.",
                index + 1
            )));
        }
        for field in ["tenantId", "tenantName"] {
            if !item.get(field).and_then(Json::as_pystr).is_some_and(|s| {
                let value = s.os_text();
                !pytext::strip(&value).is_empty()
                    && !s.0.iter().any(|&cp| cp <= 31 || (127..=159).contains(&cp))
            }) {
                return Err(Failure::message(format!(
                    "error: Xero connection {} has an invalid {field}.",
                    index + 1
                )));
            }
        }
    }
    Ok(items)
}

fn tenant_ids(items: &[&Json]) -> String {
    items
        .iter()
        .map(|item| report::text(item.at("tenantId")))
        .collect::<Vec<_>>()
        .join(", ")
}

fn require_connection_field(connections: &[Json], field: &str) -> Result<()> {
    if connections
        .iter()
        .any(|connection| connection.get(field).is_none())
    {
        return Err(Failure::message(format!("'{field}'")));
    }
    Ok(())
}

pub fn select_tenant<'a>(connections: &'a [Json], requested: Option<&str>) -> Result<&'a Json> {
    let requested = requested.filter(|value| !value.is_empty());
    if requested.is_some() || connections.len() > 1 {
        require_connection_field(connections, "tenantId")?;
    }
    let ambiguity = |requested: &str, matches: &[&Json]| {
        Failure::message(format!(
            "\"{requested}\" matches more than one organisation ({}; tenant ids: {}) - narrow it.",
            matches.len(),
            tenant_ids(matches)
        ))
    };
    if let Some(requested) = requested {
        let needle = pytext::lower(requested);
        let ids: Vec<_> = connections
            .iter()
            .filter(|item| needle == pytext::lower(&report::text(item.at("tenantId"))))
            .collect();
        if ids.len() == 1 {
            return Ok(ids[0]);
        }
        if ids.len() > 1 {
            return Err(ambiguity(requested, &ids));
        }
        require_connection_field(connections, "tenantName")?;
        let matches: Vec<_> = connections
            .iter()
            .filter(|item| pytext::lower(&report::text(item.at("tenantName"))).contains(&needle))
            .collect();
        return match matches.as_slice() {
            [] => Err(Failure::message(format!(
                "No tenant matching \"{requested}\". {} organisation(s) connected; tenant ids: {}.",
                connections.len(),
                tenant_ids(&connections.iter().collect::<Vec<_>>())
            ))),
            [one] => Ok(one),
            _ => Err(ambiguity(requested, &matches)),
        };
    }
    if connections.len() > 1 {
        return Err(Failure::message(format!(
            "More than one organisation connected ({}; tenant ids: {}) - pick one with --tenant.",
            connections.len(),
            tenant_ids(&connections.iter().collect::<Vec<_>>())
        )));
    }
    connections.first().ok_or_else(|| {
        Failure::message("No Xero organisations authorised for this app - run xero-tb-auth again.")
    })
}

fn filename_segment(value: &str) -> String {
    let mut out = String::new();
    let mut unsafe_run = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
            unsafe_run = false;
        } else if !unsafe_run {
            out.push('-');
            unsafe_run = true;
        }
    }
    out
}

pub fn default_filename(tenant: &Json, date: &str, basis: &str) -> String {
    let name: String = report::text(tenant.at("tenantName")).nfc().collect();
    let stem = filename_segment(&name)
        .trim_matches('-')
        .to_ascii_lowercase();
    let discriminator: String = filename_segment(&report::text(tenant.at("tenantId")))
        .chars()
        .take(8)
        .collect();
    let entity = [stem.as_str(), discriminator.trim_matches('-')]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!("{entity}-tb-{date}-{basis}.csv")
}

pub fn validate_report_identity(report: &Json, requested: &str) -> Result<()> {
    if ["ReportID", "ReportType"]
        .iter()
        .any(|key| !report.get(key).is_some_and(|v| v.is_str("TrialBalance")))
    {
        return Err(Failure::message(
            "error: returned report is not identified as a Trial Balance.",
        ));
    }
    let Some(Json::Array(titles)) = report.get("ReportTitles") else {
        return Err(Failure::message(
            "error: Trial Balance ReportTitles must be a list of text titles.",
        ));
    };
    if !titles.iter().all(|v| matches!(v, Json::Str(_))) {
        return Err(Failure::message(
            "error: Trial Balance ReportTitles must be a list of text titles.",
        ));
    }
    let as_at: Vec<_> = titles
        .iter()
        .map(report::text)
        .filter(|t| t.starts_with("As at "))
        .collect();
    let actual = match as_at.as_slice() {
        [one] => as_at_date(one),
        _ => None,
    };
    let Some(actual) = actual else {
        return Err(Failure::message(
            "error: Trial Balance needs one valid 'As at D Month YYYY' title.",
        ));
    };
    if actual != requested {
        return Err(Failure::message(
            "error: Trial Balance as-at title does not match the requested date.",
        ));
    }
    Ok(())
}

fn as_at_date(title: &str) -> Option<String> {
    let (day, rest) = title.strip_prefix("As at ")?.split_once(' ')?;
    let (month_name, year) = rest.split_once(' ')?;
    if !(1..=2).contains(&day.len())
        || year.len() != 4
        || !day.bytes().chain(year.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let month = months.iter().position(|&m| m == month_name)? as i8 + 1;
    let year: i16 = year.parse().ok()?;
    if !(1..=9999).contains(&year) {
        return None;
    }
    let date = jiff::civil::Date::new(year, month, day.parse().ok()?).ok()?;
    Some(date.to_string())
}

#[expect(
    clippy::too_many_lines,
    reason = "validates the response before building rows"
)]
pub fn validated_rows(payload: &Json, date: &str) -> Result<Vec<report::Record>> {
    if !matches!(payload, Json::Object(_)) {
        return Err(Failure::message(
            "error: Xero Trial Balance response is not a JSON object.",
        ));
    }
    let reports = payload.get("Reports").unwrap_or(&Json::Null);
    if !report::truth(reports) {
        return Err(Failure::message(
            "Empty Reports payload - check the date parameter and API scopes.",
        ));
    }
    let Json::Array(reports) = reports else {
        return Err(Failure::message(
            "error: Xero Trial Balance response has an unexpected Reports shape.",
        ));
    };
    if !reports
        .first()
        .is_some_and(|r| matches!(r, Json::Object(_)))
    {
        return Err(Failure::message(
            "error: Xero Trial Balance response has an unexpected Reports shape.",
        ));
    }
    if reports.len() != 1 {
        return Err(Failure::message(
            "error: Xero Trial Balance response must contain exactly one report.",
        ));
    }
    validate_report_identity(&reports[0], date)?;
    let (header, rows) = report::flatten(&reports[0])?;
    if rows.is_empty() {
        return Err(Failure::message(
            "Report contained no account rows - nothing to export.",
        ));
    }
    let mut missing: Vec<_> = ["Account", "Debit", "Credit", "YTD Debit", "YTD Credit"]
        .into_iter()
        .filter(|&c| !header.iter().any(|h| h == c))
        .collect();
    missing.sort();
    if !missing.is_empty() {
        return Err(Failure::message(format!(
            "Unexpected report columns - missing [{}]. Has the API shape changed?",
            missing
                .iter()
                .map(|v| pytext::repr(v))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(rows)
}

pub fn fetch_rows(
    http: &impl Http,
    session: &TokenSession,
    credentials: &Credentials,
    tenant: &Json,
    date: &str,
    cash: bool,
) -> Result<Vec<report::Record>> {
    let mut params = vec![("date", date)];
    if cash {
        params.push(("paymentsOnly", "true"));
    }
    let payload = http::api_get(
        http,
        session,
        credentials,
        http::REPORT_URL,
        Some(&report::text(tenant.at("tenantId"))),
        &params,
    )?;
    validated_rows(&payload, date)
}

/// Xero's `SalesTaxBasis` values, from the accounting API's `Organisation` schema.
const GST_BASES: [&str; 8] = [
    "PAYMENTS",
    "INVOICE",
    "NONE",
    "CASH",
    "ACCRUAL",
    "FLATRATECASH",
    "FLATRATEACCRUAL",
    "ACCRUALS",
];

/// Xero's 401 for a missing scope does not name it, so this does.
const ORGANISATION_REFUSED: &str = "error: Xero refused the Organisation read. Grant the accounting.settings.read scope by re-running xero-tb-auth and approving access to organisation settings; the Xero user also needs a role that can view them.";

/// The organisation's base currency, GST basis and country, and nothing else from
/// Xero's response: its names, tax numbers and addresses are never kept or shown.
pub fn organisation_fields(payload: &Json) -> Result<Json> {
    let organisation = match payload.get("Organisations") {
        Some(Json::Array(items)) if items.len() == 1 => &items[0],
        _ => {
            return Err(Failure::message(
                "error: Xero's Organisation response does not hold exactly one organisation.",
            ));
        }
    };
    let field = |name: &str| {
        organisation
            .get(name)
            .and_then(Json::as_pystr)
            .map(|value| value.os_text())
            .filter(|value| !pytext::strip(value).is_empty())
            .ok_or_else(|| {
                Failure::message(format!(
                    "error: Xero's Organisation response has no {name}."
                ))
            })
    };
    let (currency, basis, country) = (
        field("BaseCurrency")?,
        field("SalesTaxBasis")?,
        field("CountryCode")?,
    );
    if !GST_BASES.contains(&basis.as_str()) {
        return Err(Failure::message(format!(
            "error: Xero reported SalesTaxBasis {}, which is not one of its documented values.",
            pytext::repr(&basis)
        )));
    }
    Ok(Json::object([
        ("base_currency", Json::str(&currency)),
        ("gst_basis", Json::str(&basis)),
        ("country_code", Json::str(&country)),
    ]))
}

pub fn fetch_organisation(
    http: &impl Http,
    session: &TokenSession,
    credentials: &Credentials,
    tenant: &Json,
) -> Result<Json> {
    let payload = http::api_get_or_refuse(
        http,
        session,
        credentials,
        http::ORGANISATION_URL,
        Some(&report::text(tenant.at("tenantId"))),
        &[],
        Some(ORGANISATION_REFUSED),
    )?;
    organisation_fields(&payload)
}

/// Writes the CSV, then its manifest unless `organisation` is `None` (`--no-manifest`).
pub fn publish(
    rows: &[report::Record],
    tenant: &Json,
    date: &str,
    path: &Path,
    cash: bool,
    quiet: bool,
    organisation: Option<&Json>,
) -> Result<()> {
    let (output, totals) = report::build_rows(rows, tenant, date)?;
    amount::check_balanced(&totals, Some(output.len()))?;
    let aside = publication::set_aside_manifest(path, quiet)?;
    let digest = match publication::write_csv(&output, path, quiet) {
        Ok(digest) => digest,
        Err(error) => {
            if let Some(aside) = aside {
                publication::restore_manifest(&aside, path, quiet);
            }
            return Err(error);
        }
    };
    if let Some(aside) = aside {
        publication::discard_manifest(&aside, quiet);
    }
    if quiet {
        crate::outln!(
            "Wrote {} accounts to {} (filename withheld under --quiet)",
            output.len(),
            crate::pypath::text(path.parent().unwrap())
        );
    } else {
        crate::outln!(
            "Wrote {} accounts to {}",
            output.len(),
            crate::pypath::text(path)
        );
        crate::outln!(
            "Balance check OK: movement debits = credits = {}; YTD = {}",
            totals[0].grouped_two(),
            totals[2].grouped_two()
        );
    }
    if let Some(organisation) = organisation {
        let manifest = publication::write_manifest(
            path,
            &digest,
            tenant,
            organisation,
            date,
            if cash { "cash" } else { "accrual" },
            quiet,
        )?;
        if quiet {
            crate::outln!("Wrote manifest beside the export (filename withheld under --quiet)");
        } else {
            crate::outln!("Wrote manifest {}", crate::pypath::text(&manifest));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        publication::{self, Stage},
        stdio,
        testing::Scratch,
    };
    use sha2::Digest;
    use std::fs;

    fn fabricated() -> (Vec<report::Record>, Json) {
        let row = |id: &str, debit: &str, credit: &str, ytd_debit: &str, ytd_credit: &str| {
            [
                ("AccountID", id),
                ("Account", "Synthetic Account (200)"),
                ("Section", "Assets"),
                ("Debit", debit),
                ("Credit", credit),
                ("YTD Debit", ytd_debit),
                ("YTD Credit", ytd_credit),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), Json::str(value)))
            .collect()
        };
        (
            vec![
                row("synthetic-1", "1.250", "0", "12.50", "0"),
                row("synthetic-2", "0", "1.250", "0", "12.50"),
            ],
            Json::object([
                ("tenantId", Json::str("synthetic-tenant")),
                ("tenantName", Json::str("Synthetic Organisation")),
            ]),
        )
    }

    /// Fabricated names, numbers, an address, a phone, keys and a tax period that
    /// must never leave the response.
    const PRIVATE: [&str; 8] = [
        "Synthetic Display Name",
        "Synthetic Legal Name Pty Ltd",
        "00 000 000 000",
        "1 Synthetic Street",
        "QUARTERLY1",
        "0400 000 001",
        "SYNTHETICAPIKEY0000",
        "!Syn01",
    ];

    /// Member names of the reply's private fields, none of which may be echoed.
    const PRIVATE_KEYS: [&str; 5] = [
        "Phone",
        "FinancialYearEnd",
        "APIKey",
        "ShortCode",
        "Address",
    ];

    /// An Organisations reply holding the private fields plus `fields`.
    fn organisation_with(fields: &str) -> Json {
        crate::pyjson::loads(&format!(
            r#"{{"Organisations":[{{"Name":"{}","LegalName":"{}","TaxNumber":"{}","Addresses":[{{"AddressLine1":"{}"}}],"SalesTaxPeriod":"{}","Phones":[{{"PhoneType":"MOBILE","PhoneNumber":"{}"}}],"FinancialYearEndDay":30,"FinancialYearEndMonth":6,"APIKey":"{}","ShortCode":"{}"{fields}}}]}}"#,
            PRIVATE[0], PRIVATE[1], PRIVATE[2], PRIVATE[3], PRIVATE[4], PRIVATE[5], PRIVATE[6], PRIVATE[7]
        ))
        .unwrap()
    }

    /// None of the private values or member names appears in `text`.
    fn assert_private(text: &str) {
        for private in PRIVATE.iter().chain(&PRIVATE_KEYS) {
            assert!(!text.contains(private), "{private}");
        }
    }

    fn organisation_response(currency: &str, basis: &str) -> Json {
        organisation_with(&format!(
            r#","BaseCurrency":"{currency}","CountryCode":"AU","SalesTaxBasis":"{basis}""#
        ))
    }

    fn organisation() -> Json {
        organisation_fields(&organisation_response("AUD", "CASH")).unwrap()
    }

    #[test]
    fn the_manifest_and_output_keep_only_currency_basis_and_country() {
        let scratch = Scratch::new();
        let path = scratch.0.join("synthetic.csv");
        let (rows, tenant) = fabricated();
        let organisation = organisation_fields(&organisation_response("NZD", "PAYMENTS")).unwrap();
        let (result, stdout, stderr) = stdio::capture(|| {
            publish(
                &rows,
                &tenant,
                "2026-06-30",
                &path,
                false,
                false,
                Some(&organisation),
            )
        });
        result.unwrap();
        let text = fs::read_to_string(publication::manifest_path(&path)).unwrap();
        let csv = fs::read_to_string(&path).unwrap();
        for written in [&text, &csv, &stdout, &stderr] {
            assert_private(written);
        }
        let manifest = crate::pyjson::loads(&text).unwrap();
        assert!(manifest.has_exact_keys(&[
            "schema_version",
            "mode",
            "source_system",
            "entity_ref",
            "organisation",
            "report",
            "export"
        ]));
        assert_eq!(
            crate::pyjson::canonical(manifest.at("organisation")),
            r#"{"base_currency":"NZD","country_code":"AU","gst_basis":"PAYMENTS"}"#
        );
    }

    #[test]
    fn an_incomplete_or_unrecognised_organisation_is_refused_without_its_details() {
        let refused = |payload: &Json| organisation_fields(payload).unwrap_err().stderr;
        for payload in [
            "{}",
            r#"{"Organisations":[]}"#,
            r#"{"Organisations":[{},{}]}"#,
            r#"{"Organisations":{}}"#,
        ] {
            assert_eq!(
                refused(&crate::pyjson::loads(payload).unwrap()),
                "error: Xero's Organisation response does not hold exactly one organisation.\n"
            );
        }
        let complete = [
            ("BaseCurrency", r#""AUD""#),
            ("SalesTaxBasis", r#""ACCRUALS""#),
            ("CountryCode", r#""AU""#),
        ];
        for (field, _) in complete {
            for value in ["", r#"" ""#, "null"] {
                let fields: String = complete
                    .iter()
                    .filter(|(name, _)| *name != field || !value.is_empty())
                    .map(|(name, good)| {
                        format!(r#","{name}":{}"#, if *name == field { value } else { good })
                    })
                    .collect();
                assert_eq!(
                    refused(&organisation_with(&fields)),
                    format!("error: Xero's Organisation response has no {field}.\n")
                );
            }
        }
        let message = refused(&organisation_response("AUD", "QUARTERLY"));
        assert_eq!(
            message,
            "error: Xero reported SalesTaxBasis 'QUARTERLY', which is not one of its documented values.\n"
        );
        assert_private(&message);
    }

    #[test]
    fn as_at_titles_keep_the_calendar_and_years_1_to_9999() {
        for (title, date) in [
            ("As at 30 June 2026", Some("2026-06-30")),
            ("As at 1 January 0001", Some("0001-01-01")),
            ("As at 31 December 9999", Some("9999-12-31")),
            ("As at 29 February 2024", Some("2024-02-29")),
            ("As at 29 February 1900", None),
            ("As at 31 April 2026", None),
            ("As at 30", None),
            ("As at 30 June", None),
            ("As at 30 June 26", None),
            ("As at 30  June 2026", None),
            ("As at 30 June 2026 ", None),
            ("As at 1 January 0000", None),
            ("As at 0 January 2026", None),
        ] {
            assert_eq!(as_at_date(title).as_deref(), date, "{title}");
        }
    }

    #[test]
    fn quiet_export_keeps_the_manifest_and_withholds_its_name() {
        let scratch = Scratch::new();
        let path = scratch.0.join("fabricated-organisation.csv");
        let (rows, tenant) = fabricated();
        let (result, stdout, stderr) = stdio::capture(|| {
            publish(
                &rows,
                &tenant,
                "2026-06-30",
                &path,
                false,
                true,
                Some(&organisation()),
            )
        });
        result.unwrap();
        assert_eq!(
            stdout,
            format!(
                "Wrote 2 accounts to {} (filename withheld under --quiet)\n\
                 Wrote manifest beside the export (filename withheld under --quiet)\n",
                crate::pypath::text(&scratch.0)
            )
        );
        assert!(stderr.is_empty());
        assert!(path.is_file());
        assert!(publication::manifest_path(&path).is_file());
    }

    #[test]
    fn an_empty_connection_list_reports_that_no_org_is_authorised() {
        let response = Json::Array(Vec::new());
        let connections = validated_connections(&response).unwrap();
        assert_eq!(
            select_tenant(connections, None).unwrap_err(),
            Failure::message(
                "No Xero organisations authorised for this app - run xero-tb-auth again."
            )
        );
    }

    #[test]
    fn publish_reports_totals_then_quiet_rerun_removes_the_prior_sidecar() {
        let scratch = Scratch::new();
        let path = scratch.0.join("synthetic-organisation.csv");
        let (rows, tenant) = fabricated();
        let (result, stdout, stderr) = stdio::capture(|| {
            publish(
                &rows,
                &tenant,
                "2026-06-30",
                &path,
                true,
                false,
                Some(&organisation()),
            )
        });
        result.unwrap();
        assert!(stderr.is_empty());
        assert!(stdout.contains("Wrote 2 accounts to "));
        assert!(stdout.contains("movement debits = credits = 1.25; YTD = 12.50"));
        assert!(stdout.contains("Wrote manifest "));
        let bytes = fs::read(&path).unwrap();
        let sidecar = publication::manifest_path(&path);
        let manifest = crate::pyjson::loads(&fs::read_to_string(&sidecar).unwrap()).unwrap();
        assert!(manifest.at("report").at("basis").is_str("cash"));
        let digest: String = sha2::Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(manifest.at("export").at("sha256").is_str(&digest));
        let (result, stdout, stderr) =
            stdio::capture(|| publish(&rows, &tenant, "2026-06-30", &path, false, true, None));
        result.unwrap();
        assert!(stderr.is_empty());
        assert!(stdout.contains("Wrote 2 accounts to "));
        assert!(stdout.contains("filename withheld under --quiet"));
        for hidden in [
            "synthetic-organisation",
            "Synthetic Organisation",
            "1.25",
            "12.50",
            "manifest",
        ] {
            assert!(!stdout.contains(hidden));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!sidecar.exists());
        assert!(!publication::append(&sidecar, ".previous").exists());
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn invalid_totals_or_ids_leave_the_prior_pair_unchanged() {
        let scratch = Scratch::new();
        let path = scratch.0.join("prior.csv");
        let sidecar = publication::manifest_path(&path);
        fs::write(&path, b"synthetic prior CSV").unwrap();
        fs::write(&sidecar, b"synthetic prior manifest").unwrap();
        let (mut rows, tenant) = fabricated();
        rows[0]
            .iter_mut()
            .find(|(key, _)| key == "Debit")
            .unwrap()
            .1 = Json::str("2.00");
        for invalid in ["Debit", "AccountID"] {
            if invalid == "AccountID" {
                rows[0]
                    .iter_mut()
                    .find(|(key, _)| key == "AccountID")
                    .unwrap()
                    .1 = Json::str("");
            }
            let (result, out, err) = stdio::capture(|| {
                publish(
                    &rows,
                    &tenant,
                    "2026-06-30",
                    &path,
                    false,
                    false,
                    Some(&organisation()),
                )
            });
            assert!(result.is_err());
            assert!(out.is_empty());
            assert!(err.is_empty());
            assert_eq!(fs::read(&path).unwrap(), b"synthetic prior CSV");
            assert_eq!(fs::read(&sidecar).unwrap(), b"synthetic prior manifest");
            assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 2);
        }
    }

    #[test]
    fn csv_failure_restores_the_prior_pair_and_keeps_complete_recovery_only() {
        let (rows, tenant) = fabricated();
        for stage in [Stage::Write, Stage::Flush, Stage::Replace] {
            let scratch = Scratch::new();
            let path = scratch.0.join("private-synthetic-name.csv");
            let sidecar = publication::manifest_path(&path);
            fs::write(&path, b"synthetic prior CSV").unwrap();
            fs::write(&sidecar, b"synthetic prior manifest").unwrap();
            let (result, out, err) = stdio::capture(|| {
                publication::with_failure(stage, || {
                    publish(
                        &rows,
                        &tenant,
                        "2026-06-30",
                        &path,
                        false,
                        true,
                        Some(&organisation()),
                    )
                })
            });
            let failure = result.unwrap_err();
            assert!(out.is_empty());
            assert!(err.is_empty());
            assert!(!failure.stderr.contains("private-synthetic-name"));
            assert_eq!(fs::read(&path).unwrap(), b"synthetic prior CSV");
            assert_eq!(fs::read(&sidecar).unwrap(), b"synthetic prior manifest");
            assert!(!publication::append(&sidecar, ".previous").exists());
            assert_eq!(
                fs::read_dir(&scratch.0).unwrap().count(),
                if stage == Stage::Write { 2 } else { 3 }
            );
        }
    }

    #[test]
    fn manifest_failure_keeps_the_completed_new_csv_and_recovery_manifest() {
        let (rows, tenant) = fabricated();
        for stage in [Stage::Write, Stage::Flush, Stage::Replace] {
            let scratch = Scratch::new();
            let path = scratch.0.join("private-synthetic-name.csv");
            let sidecar = publication::manifest_path(&path);
            fs::write(&path, b"synthetic prior CSV").unwrap();
            fs::write(&sidecar, b"synthetic prior manifest").unwrap();
            let (result, out, err) = stdio::capture(|| {
                publication::with_failure_after(stage, 1, || {
                    publish(
                        &rows,
                        &tenant,
                        "2026-06-30",
                        &path,
                        false,
                        true,
                        Some(&organisation()),
                    )
                })
            });
            let failure = result.unwrap_err();
            assert!(out.contains("Wrote 2 accounts"));
            assert!(err.is_empty());
            assert!(failure.stderr.contains("export is complete"));
            assert!(!failure.stderr.contains("private-synthetic-name"));
            assert!(fs::read(&path).unwrap().starts_with(&[0xef, 0xbb, 0xbf]));
            assert!(!sidecar.exists());
            assert!(!publication::append(&sidecar, ".previous").exists());
            assert_eq!(
                fs::read_dir(&scratch.0).unwrap().count(),
                if stage == Stage::Write { 1 } else { 2 }
            );
        }
    }
    #[test]
    fn tenant_selection_and_filename_discriminator() {
        let connections = Json::Array(vec![
            Json::object([
                ("tenantId", Json::str("abcd1234-x")),
                ("tenantName", Json::str("Ngā Company")),
            ]),
            Json::object([
                ("tenantId", Json::str("abcd5678-y")),
                ("tenantName", Json::str("Ngā Company")),
            ]),
        ]);
        let connections = validated_connections(&connections).unwrap();
        assert!(select_tenant(connections, None).is_err());
        assert!(select_tenant(connections, Some("Company")).is_err());
        let selected = select_tenant(connections, Some("ABCD1234-X")).unwrap();
        assert_eq!(
            default_filename(selected, "2026-06-30", "accrual"),
            "ng-company-abcd1234-tb-2026-06-30-accrual.csv"
        );
    }
}
