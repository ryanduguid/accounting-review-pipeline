// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The trial balance's exporter manifest: which file, currency and GST basis it is.

use super::Loaded;
use crate::{
    Result,
    loader::{SourceSnapshot, load_tb_manifest},
    models::*,
    pytext,
};
use std::path::Path;

#[cfg(test)]
mod tests;

/// The exporter's `<out>.manifest.json` beside `trial_balance.csv`. It is no profile
/// slot, so a pack without one lists no extra control as not run.
pub(super) const FILENAME: &str = "trial_balance.csv.manifest.json";
const SLOT: &str = "trial_balance_manifest";

/// Reads the manifest when the pack carries one: without it the gate cannot see
/// which currency or GST basis the trial balance is in.
pub(super) fn load(
    pack_dir: &Path,
    loaded: &mut Loaded,
    evidence: &mut Vec<SourceEvidence>,
) -> Result<()> {
    let path = pack_dir.join(FILENAME);
    if !path.exists() {
        return Ok(());
    }
    let source = SourceSnapshot::capture(&path, "trial_balance_manifest file")?;
    evidence.push(SourceEvidence {
        slot: SLOT.into(),
        filename: FILENAME.into(),
        sha256: source.sha256.clone(),
    });
    loaded.trial_balance_manifest = Some(load_tb_manifest(&source)?);
    Ok(())
}

/// Xero's `SalesTaxBasis` values, which the exporter records as `gst_basis`.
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

/// A supplied exporter manifest must describe this trial balance, in AUD, with a GST basis.
pub(super) fn apply(loaded: &Loaded, evidence: &[SourceEvidence], findings: &mut Vec<Finding>) {
    let Some(manifest) = &loaded.trial_balance_manifest else {
        return;
    };
    if evidence
        .iter()
        .any(|e| e.slot == "trial_balance" && e.sha256 != manifest.sha256)
    {
        findings.push(Finding::new(
            "TB_MANIFEST_MISMATCH",
            "BLOCKED",
            SLOT,
            "The trial balance manifest records a SHA-256 that is not trial_balance.csv's, so it describes another file.",
            "Return the pack. Supply the manifest the exporter wrote beside this trial balance.",
        ));
        return;
    }
    let basis = manifest.gst_basis.as_deref();
    match manifest.base_currency.as_deref() {
        Some(currency) if basis.is_some_and(|b| GST_BASES.contains(&b)) => {
            if currency != "AUD" {
                findings.push(Finding::new(
                    "TB_CURRENCY",
                    "BLOCKED",
                    SLOT,
                    format!("The trial balance's base currency is {}, not AUD.", pytext::repr(currency)),
                    "Return the pack. Australian review needs the ledger of an AUD organisation.",
                ));
            }
        }
        _ => findings.push(Finding::new(
            "TB_MANIFEST_STALE",
            "NOT_READY",
            SLOT,
            "The trial balance manifest records no base currency or no recognised GST basis, as a manifest written before the exporter read Xero's organisation settings does.",
            "Re-run xero-tb-auth to grant accounting.settings.read, re-export the trial balance and supply its new manifest.",
        )),
    }
}
