// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic hash-ranked reviewer sampling over current trial-balance accounts.
//! Sampling never filters or suppresses engine control exceptions.

use crate::{Result, models::TrialBalanceRow, pytext};
use sha2::{Digest, Sha256};

pub const ALGORITHM: &str = "monthly-close-control-plane/review-sample/v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleRequest {
    pub requested: usize,
    pub seed: String,
}

impl SampleRequest {
    pub fn new(requested: usize, seed: String) -> Result<Self> {
        let request = Self { requested, seed };
        validate_request(&request)?;
        Ok(request)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampledAccount {
    pub tenant: String,
    pub account_id: String,
    pub account_code: String,
    pub account_name: String,
    pub section: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSample {
    pub algorithm: String,
    pub seed: String,
    pub requested: usize,
    pub population: usize,
    pub selected: usize,
    pub selected_accounts: Vec<SampledAccount>,
}

pub fn validate_request(request: &SampleRequest) -> Result<()> {
    if request.requested == 0 || i64::try_from(request.requested).is_err() {
        return Err("sample size must be a positive integer up to 9223372036854775807.".into());
    }
    validate_seed(&request.seed)
}

pub fn validate_seed(seed: &str) -> Result<()> {
    if pytext::strip(seed).is_empty() {
        return Err("sample seed must not be empty or whitespace-only.".into());
    }
    if pytext::control_or_format(seed, false) {
        return Err("sample seed contains a control or formatting character.".into());
    }
    Ok(())
}

/// Domain-separated, length-prefixed SHA-256 digest over `(ALGORITHM, seed, tenant, account_id)`.
pub fn rank_digest(seed: &str, tenant: &str, account_id: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in [
        ALGORITHM.as_bytes(),
        seed.as_bytes(),
        tenant.as_bytes(),
        account_id.as_bytes(),
    ] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// Select `min(requested, population)` accounts in deterministic ranking order.
pub fn select(rows: &[TrialBalanceRow], request: &SampleRequest) -> Result<ReviewSample> {
    validate_request(request)?;
    Ok(select_validated(rows, request))
}

pub(crate) fn select_validated(rows: &[TrialBalanceRow], request: &SampleRequest) -> ReviewSample {
    let population = rows.len();
    let selected = request.requested.min(population);
    let mut ranked: Vec<_> = rows
        .iter()
        .map(|row| {
            let digest = rank_digest(&request.seed, &row.tenant, &row.account_id);
            (digest, row)
        })
        .collect();
    ranked.sort_by(|(da, a), (db, b)| {
        (da, &a.tenant, &a.account_id).cmp(&(db, &b.tenant, &b.account_id))
    });
    let selected_accounts = ranked
        .into_iter()
        .take(selected)
        .map(|(_, row)| SampledAccount {
            tenant: row.tenant.clone(),
            account_id: row.account_id.clone(),
            account_code: row.account_code.clone(),
            account_name: row.account_name.clone(),
            section: row.section.clone(),
        })
        .collect();
    ReviewSample {
        algorithm: ALGORITHM.into(),
        seed: request.seed.clone(),
        requested: request.requested,
        population,
        selected,
        selected_accounts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decimal::Decimal, isodate::Date, models::TrialBalanceRow};

    fn row(tenant: &str, id: &str, code: &str) -> TrialBalanceRow {
        let zero = Decimal::zero();
        TrialBalanceRow {
            report_date: Date::new(2026, 8, 31).unwrap(),
            tenant: tenant.into(),
            section: "Assets".into(),
            account_id: id.into(),
            account_name: format!("Account {id}"),
            account_code: code.into(),
            debit: zero.clone(),
            credit: zero.clone(),
            ytd_debit: zero.clone(),
            ytd_credit: zero,
        }
    }

    #[test]
    fn request_validation_rejects_invalid_inputs_and_preserves_seed_bytes() {
        assert!(SampleRequest::new(0, "wave18".into()).is_err());
        #[cfg(target_pointer_width = "64")]
        assert!(SampleRequest::new((i64::MAX as usize) + 1, "wave18".into()).is_err());
        assert!(SampleRequest::new(1, String::new()).is_err());
        assert!(SampleRequest::new(1, "   \u{00a0} ".into()).is_err());
        assert!(SampleRequest::new(1, "wave\n18".into()).is_err());
        assert!(SampleRequest::new(1, "wave\u{200b}18".into()).is_err());
        let preserved = SampleRequest::new(2, " wave18 ".into()).unwrap();
        assert_eq!(preserved.seed, " wave18 ");
        assert_ne!(
            rank_digest("wave18", "T", "A1"),
            rank_digest(" wave18 ", "T", "A1")
        );
    }

    #[test]
    fn selection_is_deterministic_clamped_and_independent_of_account_code() {
        assert_eq!(
            crate::hex(&rank_digest("wave18", "T", "A2")),
            "2434c91e5fe0ab775741223c1f27d5d22547e8b64477aae2feb899f41a7f31fa"
        );
        let rows = vec![
            row("T", "A1", "1000"),
            row("T", "A2", "2000"),
            row("T", "A3", "3000"),
        ];
        let mut reversed = rows.clone();
        reversed.reverse();
        let renamed_codes = vec![
            row("T", "A1", "9001"),
            row("T", "A2", "9002"),
            row("T", "A3", "9003"),
        ];
        let req = SampleRequest::new(2, "wave18".into()).unwrap();
        let first = select(&rows, &req).unwrap();
        let from_reversed = select(&reversed, &req).unwrap();
        let second = select(&renamed_codes, &req).unwrap();
        assert_eq!(first, from_reversed);
        assert_eq!(first.algorithm, ALGORITHM);
        assert_eq!(first.requested, 2);
        assert_eq!(first.population, 3);
        assert_eq!(first.selected, 2);
        assert_eq!(
            first
                .selected_accounts
                .iter()
                .map(|a| a.account_id.as_str())
                .collect::<Vec<_>>(),
            vec!["A2", "A1"]
        );
        assert_eq!(
            first
                .selected_accounts
                .iter()
                .map(|a| (&a.tenant, &a.account_id))
                .collect::<Vec<_>>(),
            second
                .selected_accounts
                .iter()
                .map(|a| (&a.tenant, &a.account_id))
                .collect::<Vec<_>>()
        );
        let clamped = select(&rows, &SampleRequest::new(10, "wave18".into()).unwrap()).unwrap();
        assert_eq!(clamped.requested, 10);
        assert_eq!(clamped.population, 3);
        assert_eq!(clamped.selected, 3);
        assert_eq!(clamped.selected_accounts.len(), 3);
    }
}
