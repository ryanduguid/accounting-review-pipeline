# v1.1.0

Released 18 December 2026.

Existing Power Query functions and VBA files keep their behaviour.

## Added

- Added `powerquery/Xero.TransactionsByTaxRate.pq` (`Xero.TransactionsByTaxRate`) to load the Australian Activity Statement `Transactions by Tax Rate` worksheet once per transaction line and check the organisation name, GST period, 7 columns, `dd/MM/yyyy` dates, numeric amounts in whole cents, gross against GST plus net and each section's 3 totals (Gross, GST and Net), whilst keeping credits, repeated lines, excluded transactions and original account text (#869).
- Added the optional `"csv_amount_format": "excel-accounting"` manifest setting for aged receivables review (`xero-aged-receivables`) so parenthesised CSV credit amounts such as `(25.00)` read as negatives in contact rows and the footer whilst preserving the original CSV file and digest; unsupported values are refused and on-screen and control amounts still require signed decimal text (#871).
- Expanded `tools/native_excel_acceptance.ps1` by 20 checks for `Xero.TransactionsByTaxRate` (from 105 to 125 real-engine cases, 98 core and 27 Payday Super) and updated `tests/native_excel_acceptance.rs`, `tests/aged_review.rs`, `README.md` and `CONTRIBUTING.md` (#869, #871).

## Changed

- Updated locked transitive dependencies in `Cargo.lock`: `autocfg` 1.5.2, `block-buffer` 0.12.2, `const-oid` 0.10.3, `cpufeatures` 0.3.2, `hashbrown` 0.17.2, `hybrid-array` 0.4.16, `indexmap` 2.15.0, `itoa` 1.0.19, `libc` 0.2.191, `memchr` 2.8.4 and `syn` 3.0.10 (#862).

## Known issues

- `CompareFormulaRanges` in `vba/modFormulaCompare.bas` still has no recorded native VBA acceptance.

# v1.0.3

Released 14 December 2026.

The Power Query and VBA files keep their behaviour.

## Changed

- Simplified the ABN Power Query check (`Fx.ABNIsValid`), the reviewer line in `modWorkpaperFormat.bas`, CSV quoted-field handling (`transactions::csv`), JSON exponent formatting (`aged::json`), decimal digit lookup (`aged::text`) and the native Excel acceptance script, with no change in results (#805).
- Documented `exceptions.csv` safety and reconciliation guardrails for Excel review in `vba/README.md` (#828).
- Updated locked dependencies: `serde`, `serde_core` and `serde_derive` from the yanked 1.0.229 to 1.0.230, `serde_json` to 1.0.157 and `sha2` to 0.11.3 (#816, #854).
- Moved the duplicated test process helper into `tests/common/fork_storm.rs` (#805).

## Known issues

- `CompareFormulaRanges` in `vba/modFormulaCompare.bas` still has no recorded native VBA acceptance.

# v1.0.2

Released 7 December 2026.

The Power Query and VBA files keep their behaviour.

## Changed

- Relicensed under `AGPL-3.0-or-later` with GNU AGPL-3.0 section 7(b) author attribution terms (`NOTICE`); earlier released versions keep their original licences (#653).
- Repinned the root `release-accounting-excel-toolkit.yml` archive release caller to `release-policy` `v0.10.0` (`e645c9a`).
- Simplified internal JSON formatting (`aged::json`), CSV record dispatch (`transactions::csv`) and the `aged`/`debtor`/`replay` binary mains (`aged::cli::exit`), enabled release binary symbol stripping (`#688`), and bumped `rust-toolchain.toml` to `1.100.1` and `regex` to `1.13.2` (#630, #654, #688, #696, #742, #749).
- Eliminated a Linux `ETXTBSY` test race and expanded Rust coverage across path, parser, decimal-tie and CLI error branches (#624, #667, #677, #689, #705, #759), with `RELEASING.md` and `PORTING.md` documentation updates (#690, #716).

## Known issues

- `CompareFormulaRanges` in `vba/modFormulaCompare.bas` still has no recorded native VBA acceptance.

# v1.0.1

The Power Query and VBA files keep their behaviour; 2 VBA comments now name the
Rust test that pins their shared number format.

## Fixed

- The aged receivables manifest check reads `generated_at` as the frozen
  Python reference does. A malformed ISO week date there used to pass; it now
  raises 'Missing or malformed generated timestamp.' and the summary is
  `REVIEW` (#521).
- On Windows, an output path reached through a dangling link is compared
  without its `\\?\` prefix, so the check that evidence is written outside
  the checkout sees the same path form on both sides (#521).

## Changed

- Relicensed from FSL-1.1-ALv2 to the Ryan Duguid Public Attribution Licence
  1.0: the FSL-1.1-ALv2 text with a public attribution condition, and
  Apache-2.0 as the future licence. Released versions keep their licence
  (#502). Source files carry copyright and SPDX licence headers (#499).
- The static guards and release-archive checks run as Rust tests on Linux and
  Windows instead of Python tests (#495). Native coverage and CLI contract tests
  are added (#521).
- README and contributor documentation corrections (#467, #470, #494, #554).

## Known issues

- `CompareFormulaRanges` in `vba/modFormulaCompare.bas` still has no recorded
  native VBA acceptance.

# v1.0.0

The Power Query and VBA files keep their behaviour; the major version marks the
removal of the Python tools' import APIs.

- Relicensed from MIT to FSL-1.1-ALv2 (Functional Source License, with
  Apache-2.0 as the future licence) (#358, #434). Released versions keep their
  licence.
- `vba/modFormulaCompare.bas` adds `CompareFormulaRanges`, which reports formulas
  removed, added or changed between 2 equally shaped ranges of at most 100,000
  cells, and new workbook links, even when displayed values match. It compares
  exact `Formula2` text, does not recalculate or write, and has no recorded
  native VBA acceptance yet (#390).
- Breaking: replace `tools/xero_aged_receivables.py`, `tools/debtor_evidence.py` and
  `tools/replay_aged_review.py` with `xero-aged-receivables`, `debtor-evidence`
  and `replay-aged-review`; their Python import APIs are removed. Build with
  `cargo build --locked --release --bins` and use the same flags and subcommands.
  Install replay beside the verifier. Preserve signed four-place amounts,
  logical records, evidence bytes, statuses and the 12 fabricated replay cases.
  Native help, usage, malformed JSON, OS and replay failure diagnostics can
  differ; literal Unicode JSON output requires encodable scalar values.
  JSON parsing limits are 1,000 nested containers and 4,300 integer digits.
  New evidence files are created exclusively; a later write failure can leave
  partial evidence.
- Keep `tools/benchmark_aged_review.py` measuring the frozen Python reference.
  Schema 1's Python allocation tracing cannot measure the Rust commands.
- Replace the Python encoding guard with `check-vba-encoding`. Its source lookup
  follows the executable's installed or standard Cargo layout. Custom target
  layouts need explicit file arguments or an installed copy. Native path, OS
  and directory-listing diagnostics can differ.
- Breaking: replace `tools/xero_account_transactions.py` with `xero-account-transactions`;
  its Python import API is removed. Preserve exact amounts, source hashes,
  logical-row mappings, inspection JSON and clearing CSV. Native help, usage,
  JSON parser and OS diagnostics can differ; invalid amounts use JSON quotation,
  and text option values require valid Unicode scalar values. See the
  [migration commands](docs/account-transactions-import.md).
- Require native Windows/Linux checks and frozen Python comparisons alongside
  the retained source-archive release gates.
- Development checks and the aged receivables benchmark need Python 3.14 or
  newer (#321).

# v0.1.8

- The aged payables and receivables queries keep genuine `Total` contacts and signed amounts, require an explicit `HasSummaryFooter` role for an ambiguous terminal row, and refuse amount-bearing rows without a contact label (#304).
- `tools/debtor_evidence.py` drafts a source-only manifest, verifies an aged receivables summary in Decimal arithmetic and prepares evidence requests; a summary `PASS` leaves each debtor decision at `REVIEW`. Replay and benchmark tools come with fabricated cases, and every output must sit outside the repository checkout (#304).
- The README's aged review commands write to the temporary directory instead of the checkout's parent (#332).
- Development checks need Python 3.11 or newer (#318).

# v0.1.7

- Xero aged payables keep their source section labels on request, so supplier and expense-claim balances reconcile separately; the default output is unchanged (#163).
- The aged payables and receivables parsers refuse a record whose width differs from the header instead of reading a malformed CSV, and the aged summary queries no longer describe their output as verified (#246).
- `Xero.TrialBalance` buffers its file like the other three queries, so header measurement and parsing read the same bytes, and its final parse refuses an extra value.
- The workpaper header macro no longer stops with run-time error 13 when cell A3 already holds an error value.
- `tools/xero_account_transactions.py` inspects exported Xero account-transaction reports offline against their documented shapes, with a fabricated sample, and keeps row observations apart from clearing-item identity (#215).
- `Fx.AUFinancialYear` documents how to let a western or central state's local calendar decide the financial year.

# v0.1.6

- Require all 6 ageing bucket headers and retain fixed-decimal currency columns.
- Reject excess decimal scale and embedded amount errors in Payday imports.
- Limit fixture exceptions to the 6 reviewed files.

# v0.1.5

The `v0.1.1`, `v0.1.3` and `v0.1.4` tags are retained as unreleased failed-preflight tags. All 3 workflows stopped before any build or publication step (v0.1.3's release.yml pinned release-policy to a SHA orphaned by a history rewrite; v0.1.4's VERSION file was not bumped alongside RELEASE_NOTES.md), so none has a release or assets, and GitHub's tag-protection rule blocks deleting or moving any of them.

Changes since `v0.1.2`:

- add contract-checked Power Query parsers for Xero Aged Receivables and Aged Payables summary exports, including the documented MYOB Business scoping
- add the Payday Super close-input contract
- pin the accounting number format across VBA modules, size the workpaper header border from the used range instead of `A5:H5`, and make `ApplyWorkpaperHeader` idempotent so a second run is a no-op
- make the release archives cross-platform reproducible (UTC timestamps, LF text) and lint workflows inside verify, with the caller rollback documented
- document platform caveats, the test coverage map, the financial-year timezone note and plain-language setup
- refresh documentation so every claim matches the repository, including striking the bucket tie-out promise the queries never implemented and retiring the retired codename.

No client data or binary workbook is included. The CSV fixtures are fabricated.
