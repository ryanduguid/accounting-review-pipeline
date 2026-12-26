# Unreleased

- `health-check` compares contact names in any script. Before, it dropped letters outside
  ASCII, so a contact named only in, for example, Chinese characters had no duplicate
  payment, duplicate contact or concentration check, and 2 names that differ only in an
  accented letter counted as 1.
- `health-check` no longer passes an export that has a header and no rows. Contacts,
  transactions and bank summary give a `MISSING_EVIDENCE` finding. A trial balance in the
  `OpeningBalance` and `ClosingBalance` layout is refused, as one in the Xero export
  layout already was.
- `bank-prep` gives `REVIEW`, without sign-off, when the opening statement and ledger
  balances differ. Before, it gave `PASS` if everything else agreed, and only listed the
  difference.
- `health-check --audit-log` prints its report when it finds missing evidence, an account
  with no class or a posting outside the period. Before, it exited 1 with no report. A
  ledger task may name such a finding, which needs the `review-ready-gate` released with
  this version.
- `exceptions --audit-log` checks the audit key, `--timestamp`, `--actor-id` and the log file
  before it changes the ledger, and refuses to change a task whose edited IDs an audit line
  cannot hold. Before, each of these exited 1 with the ledger changed and no audit line.
- `--audit-log` refuses an existing file that is not an audit log, such as the ledger or an
  input. Before, it added a line to the file.
- `signoff` refuses to approve a JSON pack that starts with a byte-order mark, such as one
  saved again from Windows PowerShell, under any file name. Before, without a `.json` name
  its blocking holds were not read.
- `inter-entity-tieout` screens each of a private company's loan accounts for Division 7A
  exposure. Before, it screened their sum, so a loan the company made in one account was
  not reported when the company owed as much in another. The exposure names each account's
  balances.
- `inter-entity-tieout` refuses a field it does not read, as `entity-register` does. Before,
  a misspelt `is_upe_balance`, or a `currency` on one account, was ignored and the tie-out
  could still pass. Remove any extra fields from existing inputs.
- `bas --bank-reconciliation` replaces a credential in the reconciliation's text and refuses
  a control or formatting character, as `bas` does for its ledger and tax-code map. Before,
  a password typed in a `reference` was copied to the workpaper.
- `query-digest` refuses a workpaper whose own status is not `PASS` but which lists no
  query. Before, a `BLOCKED` workpaper with an empty list gave a `PASS` digest.
- `overdue` refuses a register with no invoices. Before, it gave `PASS`.
- `view`, `queue` and `compare` refuse a summary with a line added above its Scope section or
  among its source digests. Before, a line such as 'Reviewed and approved for sign-off.'
  could be added there and the pack still verified.
- A timestamp such as `2026-12-07T+1:+2:+3Z` is refused by `signoff` and by every audit log,
  and a period such as `2026-+5` by `query-digest`. Before, both were accepted.
- `compare` names `contact_register_coverage` under `scope_changes` when only 1 of the runs
  had a contacts file, and `calculation_evidence_coverage` when they had evidence for
  different calculations. A finding missing from the later run is then `NOT_COMPARABLE`.
  Before, it was `NOT_RAISED`.

# v2.1.0

Dated 25 December 2026. Install together with `review-ready-gate` 1.5.0: a
`review-ready` of 1.4.2 or earlier refuses approvals made by this version.

- `signoff` refuses to approve a close or readiness pack whose `overall_status` is
  `BLOCKED`, or any JSON artefact with a `BLOCKED` row in its `exceptions` or `findings`,
  whatever status it states. Before, it read only `status`, which those packs do not have.
  An approval already recorded for such an artefact now verifies as invalid
  (`approval_valid: false`, exit `2`).
- `exceptions` approvals now also cover the task's source reference, proposed treatment,
  rationale, decision owner and `requires_review`, so `exceptions verify` reports a change
  to any of them whilst the task is `done`. It also reports an approver, approval time or
  MAC on a task that is not `done`. Approvals made by earlier versions still verify, but
  keep their narrower cover: a change to one of those 5 fields in them is not reported.
- An approval covers its own task, not the ledger. `exceptions verify` does not find a task
  that was deleted, or one whose approval was removed whole and whose state was set to
  `skipped` with no review or treatment. Keep a copy of the ledger to compare.
- `view` (also as an MCP tool), `queue`, `compare`, `drivers` and the binder now refuse a
  pack whose overall status is not the one its exceptions give. Before, only `render` did.
- The same commands and `render` refuse a pack with a control or formatting character, such
  as a line break or a terminal code, in any of its text. Only the reviewer's comment may
  hold line breaks and tabs. `review` could write such a character to a reason, from a file
  path, or to the equity section, from the schedule or the currency declarations; it now
  writes `\ufffd` in its place. If an earlier pack is refused for this, run the review
  again.
- When `exceptions` refuses a change, the audit log names the principal if the actor token
  was valid. `unauthenticated` now means that it was not. A refusal is also logged when the
  keyring cannot be read, if there is an audit key, and when `init` fails. A refusal that
  could not be written to the audit log now says so.

# v2.0.0

`payment-check` refuses a baseline made for 1.9.0 or earlier, holds payments that rely
on its callbacks, and reports its saved workpapers as `BLOCKED`. No other command changes.

## Security

- The `payment-check` workpapers of earlier versions held plain SHA-256 digests of bank
  details. Someone who was given one could recover a supplier's BSB and account number
  by testing every possible number. The digests of the bank details, the ABA file and the
  callback file now use HMAC-SHA256 with a secret, `digest_key`, held in the baseline
  (#938). Treat a workpaper from an earlier version as if it shows the account numbers.
- Digits in callback notes are masked in the output.
- PyPI stays at 1.9.0 without this fix. Install 2.0.0 from GitHub Releases.

## Changed

- A baseline needs a `digest_key` of 64 lowercase hex characters from a random source,
  such as `openssl rand -hex 32`. Keep the baseline private.
- `payment-check --verify-artifact` refuses a workpaper with a field it does not know.
- The Markdown workpaper labels its digests `HMAC-SHA256`, and the digest notice and hold
  reasons are reworded.
- In the library, `compute_bank_detail_sha256` and `compute_destination_tuple_sha256` take
  the `digest_key` as their first argument.
- `install.sh` and `install.ps1` default to `2.0.0`.

## To update your files

1. Add the `digest_key` to the baseline.
2. Replace each supplier's `bank_detail_sha256` with its `bsb` and `account_number`.
3. Run the check. Copy `destination_tuple_sha256`, `aba_sha256` (as `batch_sha256`) and
   `baseline_sha256` from its output into each callback.
4. Run the check again with the updated callbacks and save a new workpaper.

# v1.9.0

## Added

- `monthly_movement` review control: compares each account's current monthly movement (`Debit - Credit`) with the prior file's, in every `Section` except `Assets`, `Liabilities` and `Equity`, using the configured absolute and percentage variance thresholds, testing nil prior movements on the absolute threshold alone (`n/a (prior period zero)`) and raising `REVIEW` with a drafted client query when the movement rises, falls, changes sign or stops by at least those thresholds.
- `ytd_rollforward` review control: checks, when the prior file is the previous month-end in the same Australian financial year, that every account's prior `YTDDebit - YTDCredit` plus current `Debit - Credit` equals its current `YTDDebit - YTDCredit` to the cent, drafting a client query for each account-level difference; when the prior file is not that month-end, raises a file-level `REVIEW` exception and names `ytd_rollforward` under `controls_not_run` (with `--require-control ytd_rollforward` reporting `failed`).
- This is the project's final PyPI release. `pip install monthly-close-control-plane==1.9.0`
  installs this release's executable, unchanged, on Linux, macOS and Windows (x86_64 and
  arm64). Later versions are on GitHub Releases and crates.io.
- Seeded benchmark cases in `tests/benchmark.rs` and multi-line baseline rows in `tests/benchmark_multiline.rs` covering `monthly_movement` and `ytd_rollforward`.

## Changed

- `close-control rules list` and the MCP `rules` tool now list `monthly_movement` and `ytd_rollforward` in control order.
- `install.sh` and `install.ps1` default to `1.9.0`.
- `close-control mcp` refuses an argument the tool does not declare and names it.

# v1.8.1

`close-control` behaves as in 1.8.0: the Rust source is unchanged.

## Added

- `pip install monthly-close-control-plane==1.8.1`
  installs this release's executable, unchanged, on Linux, macOS and Windows
  (x86_64 and arm64). It replaces the Python 0.2.0 package, whose
  `closecontrol` module is gone.
- The manifest now allows a crates.io upload. This release does not make one.

## Changed

- Refreshed the package locks and licence notices, including `libc` 0.2.192
  (#924).

# v1.8.0

## Added

- Exposed all 8 remaining purely read-only `close-control` commands over the
  local MCP server (`health-check`, `schedule-tieout`, `bank-prep`,
  `clearing-tieout`, `inter-entity-tieout`, `entity-register`, `payment-check`
  and `query-digest`), bringing the server and `.mcpb` bundle to 24 read-only
  tools with `beneath::Root` directory confinement (#920).
- Added a frozen, SHA-256-locked 32-account, 64-journal fabricated SME
  month-end benchmark under `tests/fixtures/benchmark-multiline/` that reports
  untuned baseline false-alarm counts (7 close-control alerts and 16 ASA 240
  journal flags, Benford MAD 0.052396) alongside planted-error regressions
  (#919).

# v1.7.2

## Fixed

- Payday Super estimates now apply the published ATO January to March 2027
  general interest charge rate of 11.93% under TAA 1953 s 8AAD and label later
  estimates as projections (#900).
- Calculation-block validation now compares the calculation block's schema
  against the record consistently (#903).
- Credential redaction no longer splits an earlier `[REDACTED credential N]`
  marker at its internal space during the keyed pass whilst preserving
  redaction of percent-encoded text imitating a marker (#909).

# v1.7.1

## Added

- Third-party licence notices in each release archive, beside
  `close-control`: `THIRD-PARTY-LICENSES.txt` (the licence texts and
  copyright notices of the Rust crates the executables are built from,
  followed by musl's `COPYRIGHT`), `Rust-COPYRIGHT-library.html` (the Rust
  standard library's copyright notices), `Unicode-LICENSE.txt` (for the
  Unicode Character Database 17.0.0 data behind the character tables) and
  `Python-LICENSE.txt` (CPython's licence, for the code ported from or
  adapting CPython). Each archive holds 8 files instead of 4. The source
  archives keep these files under `data/` (#894).
- `monthly-close-control-plane.mcpb`, the first MCP Bundle release asset: the
  read-only `close-control mcp` server with its manifest, `close-control` for
  x86_64 Linux and x86_64 Windows, `LICENSE`, `NOTICE` and the 4 licence files
  above. Download it from the `monthly-close-control-plane/v1.7.1` tag, never
  `latest`, check it against `SHA256SUMS`, verify its provenance as
  `RELEASING.md` describes and open it in a client that installs MCP Bundles,
  which asks for the folder the tools may read. On macOS or arm64, configure
  the release executable instead ([Install the MCP Bundle](docs/mcp-server.md#install-the-mcp-bundle)).
  `SHA256SUMS` lists the bundle and the release's provenance attestation
  covers it, but its executables are built by separate jobs of the release
  workflow from the tagged commit, not by the audited build that makes the
  release archives, and it has no SBOM (#896).

## Fixed

- `NOTICE` now names the code ported from or adapting CPython 3.15, the
  Unicode data behind the character tables, and the third-party crates, Rust
  standard library and musl libc 1.2.5 that the executables include, with the
  licence file that covers each (#894).

## Changed

- `install.sh` and `install.ps1` install 1.7.1 by default and accept the 4
  licence files in an archive. They still install only `close-control` and
  refuse any other unexpected member (#894). An installer from 1.7.0 refuses
  the 1.7.1 archives: given `--version 1.7.1` or `-Version 1.7.1`, it stops
  with `Unexpected archive member rejected`. Use the installer from the
  `monthly-close-control-plane/v1.7.1` tag.
- The release caller pins `ryanduguid/release-policy` at `1345c166`, which
  verifies the `v0.17.0` downloads that attaching the MCP Bundle needs. A
  manual dispatch of the caller is a dry run that creates no tag or release
  (#896).

The Rust source, `Cargo.toml` and `Cargo.lock` are unchanged from 1.7.0 apart
from the version, so no command changes behaviour.

# v1.7.0

## Added

- `close-control bas --source-ledger <CSV>`: checks in-period workpaper rows
  against an independent ledger in the same format, matched by `LineID`, and
  reports changed, missing and extra rows as `BAS_SOURCE_DIFFERENCE` findings
  without altering the draft. A source ledger for another tenant is refused.
  The option is optional and the `mcp` tool does not pass it (#867).
- `install.sh` and `install.ps1`: user-local installers that download a pinned
  release archive and `SHA256SUMS` (never `latest`), verify the archive digest
  before inspecting and extracting `close-control`, and optionally verify
  GitHub build provenance attestations with `--verify-attestation` or
  `-VerifyAttestation` (#859). This is the first release tag that contains
  them, so they can be downloaded from the pinned tag.

## Changed

- `pdf-writer` 0.16.0 and refreshed compatible Cargo dependencies (#854, #861,
  #862).
- The release caller pins `ryanduguid/release-policy` `v0.15.1` (`3c9de7be`)
  (#874).
- The Monthly Close utility example runs in Rust, split into focused support
  modules; the Python utility scripts are retired (#865, #878). The Linux
  timeout test treats a reaped process as stopped (#857).

# v1.6.1

`v1.6.0` was not published after GitHub's `windows-latest` runner image removed
`unzip` during `cargo-auditable` installation. `v1.6.1` pins
`ryanduguid/release-policy` `v0.12.1` (`c86cd151`) and ships all `v1.6.0`
changes.

# v1.6.0

## Added

- `close-control health-check`: added deterministic close-control checks for
  inverse normal balances (`--account-classes <CSV>`, emitting
  `INVERSE_NORMAL_BALANCE`, `NON_ZERO_SUSPENSE_CLEARING` and
  `UNMAPPED_ACCOUNT_COVERAGE`) and out-of-period postings (`--period-end` and
  optional `--period-start`, emitting `OUT_OF_PERIOD_POSTING` across 1-7,
  8-30 and 31+ day buckets plus `MISSING_EVIDENCE` when `--transactions` is
  absent), whilst preserving strictly PII-free opaque references and fail-closed
  blank/duplicate account-code validation (#832).
- Deterministic review sampling (`--sample` and `--seed`) and 60-account
  stress benchmarks (#829).

# v1.5.1

`v1.5.0` was not published after macOS release testing caught `/var`
system-symlink ancestor handling in `close-control query-digest`. All `v1.5.0`
changes ship in `v1.5.1`.

## Added

- `close-control signoff`: append-only hash-linked local JSONL practitioner
  sign-off journal (`--action record|verify`) binding every event to the
  referenced workpaper or artefact SHA-256 and chaining canonical hashes
  (`prev_hash` to `event_hash`) under an exclusive OS-kernel file lock (#819).
  Enforces validated state transitions (`draft`, `reviewed`, `approved`,
  `rejected`, `withdrawn`, `superseded`), blocks `approved` on unresolved
  `HOLD_*` or `BLOCKED` workpapers, detects stale artefacts when bytes change
  after review or approval (`stale: true`, `approval_valid: false`, exit `2`)
  and supports `--expected-head-hash` tail-rollback checkpoints whilst remaining
  human-CLI-only (excluded from `mcp`).
- `close-control entity-register`: offline client-group entity-register
  reconciliation across 2 or more source exports with ATO 11-digit mod-89 ABN
  and ASIC 9-digit mod-10 ACN check-digit validation, private-company
  ABN-derived ACN matching and fail-closed defence-in-depth TFN/PII screening
  (#822). Emits 7 deterministic classifications (`matched`, `missing_in_source`,
  `abn_acn_mismatch`, `invalid_abn_acn_checksum`, `gst_bas_config_drift`,
  `entity_type_or_group_drift`, `duplicate_entity_key`) and explicit GST/BAS
  assessment states (`reconciled`, `drift`, `partially_assessed`,
  `not_assessed`) so unassessed sources are never reported as reconciled.
- `close-control payment-check`: 120-byte fixed-width Australian Direct Entry
  (ABA) validator and supplier bank-detail change gate (`HOLD_BANK_DETAIL_CHANGE`,
  `BLOCKED`, exit `2`) against `--baseline` (#823). Verifies out-of-band
  `--callbacks` via `destination_tuple_sha256` and `batch_sha256` bindings,
  freshness (`--as-of` and expiry) and non-revocation (downgrading verified
  holds to `CALLBACK_VERIFIED`, `REVIEW`, exit `2`), checks supplier identity
  (`SUPPLIER_IDENTITY_MISMATCH` holds and mutable-title warnings) and flags
  duplicate payments (`DUPLICATE_PAYMENT`, `DUPLICATE_SUPPLIER_AMOUNT`). Masks
  raw BSB and account numbers across JSON, Markdown, stdout and stderr; adds
  `--verify-artifact` live re-evaluation against current inputs and callback
  freshness. Correction, 23 December 2026: masking does not hide the account
  number. The output's bank-detail digests are unsalted, so anyone who knows
  the BSB can recover it. Treat the output as bank details and do not share it.
- `close-control query-digest`: draft-only, entity-grouped practitioner query
  digest aggregating open queries and exceptions across one or more monthly-close
  workpaper JSONs or a structured query-bundle JSON (#824). Enforces root-level
  and item-level `entity_id`, `tenant_id` and `period` isolation with
  deterministic severity ordering, canonical `evidence_sha256` JSON, escaped
  Australian-English Markdown output and fail-closed defence-in-depth TFN/PII
  screening.

## Changed

- `close-control bas`: added optional `--bank-reconciliation` evaluation and the
  `HOLD_UNRECONCILED_BANK` readiness control (`REVIEW`, exit `2`) across 6
  non-netting states, separating verified zero unreconciled items from missing
  or incomplete evidence and documented timing differences (#818). Surfaces
  non-netted `absolute_exposure`, `row_ids` and `affected_bank_accounts` whilst
  retaining drafted G1..1B and W1..W2 labels with `ready_for_lodgment: false`.
- `close-control inter-entity-tieout`: added multi-account loan mappings per
  entity side (`accounts`, `account_codes` and per-movement `account_code`
  provenance) whilst preserving compatibility with legacy single-account
  `account_code` inputs (#820). Aggregates signed balances and movements in
  checked `i64` cents with order-independent `i128` accumulation, preserves
  per-account rollforward variances so offsetting sub-accounts cannot conceal
  breaks and enforces optional `tenant_id`, `entity_id`, `counterparty_id` and
  `trustee_capacity` boundaries.

## Fixed

- `close-control query-digest`: allowed macOS system directory symlinks (`/var`,
  `/tmp` and `/etc` pointing to `private/var`, `private/tmp`, `private/etc`,
  `/private/var`, `/private/tmp` or `/private/etc` and resolving to a directory)
  as strict ancestors in `check_no_symlink_ancestors`, whilst continuing to
  reject symlinks at the target path itself and all other symlink ancestors.

# v1.4.0

## Added

- `close-control clearing-tieout`: deterministic quarterly and year-end
  clearing-account tie-out across GST control, PAYG withholding payable,
  superannuation payable, wages payable and ATO integrated client account in
  exact `i64` cents (#813, #815). Separates `arithmetic_status` (`TIED` or
  `UNRECONCILED`) from overall sign-off `status` (`PASS` or `REVIEW`) and
  `requires_manager_signoff`, validates caller-supplied `evidence_ref` syntax
  (explicitly distinguishing syntax validation from underlying evidence
  authenticity and relevance), forces `REVIEW` and exit code `2` on caller-coded
  `rounding` plugs or unevidenced reconciling items, and labels
  `stp_ytd_paygw_cents` as `evidence_only`
  (`not_numerically_cross_checked_and_not_payment_proof`).
- `close-control inter-entity-tieout`: deterministic reciprocal inter-entity
  loan reconciliation in exact `i64` cents with chronological `i128`
  running-balance Division 7A screening, *Commissioner of Taxation v Bendel*
  `[2026] HCA 18` unpaid present entitlement (UPE) qualification, dual-company
  exposure evaluation, reporting-period cutoff enforcement and
  `period_start_date` evidence output (#814).

# v1.3.0

## Added

- `close-control health-check`: deterministic read-only Xero CSV health check
  across Contacts, Account Transactions, Trial Balance and Bank Summary exports,
  emitting risk-ranked findings (High / Medium / Low, no composite score) with
  keyed HMAC-SHA256 opaque references and checked `i128` arithmetic (#810).
- `close-control exceptions`: principal-bound exception ledger with non-CLI
  token loading (`--actor-token-env` / `--actor-token-file`), domain-separated
  HMAC-SHA256 `approval_mac` sign-off, OS-kernel exclusive file locking, atomic
  CAS persistence, role-authorised transitions, segregation of duties and keyed
  PII-free audit logging (`.jsonl` or `.csv`) enforcing an ASCII lowercase and
  uppercase-acronym policy (#810).
- `close-control schedule-tieout` and `close-control bank-prep`: distinct
  roll-forward tie-outs for `fixed_assets`, `lease_rollforward`,
  `prepaid_expenses`, `accruals` and `deferred_revenue` with exact integer cents
  and arbitrary-precision JSON integers, plus deterministic 2-pass bank-to-ledger
  reconciliation preparation (#810).
- Added BAS workpaper drafting, draft journal review (#717), customer overdue
  invoice alerts, stated-balance checks and Xero CSV output in `statement`,
  credential-shaped input redaction, MCP coverage for all read-only commands and
  schedule kinds (#729, #733), `variance_explanation` sentences in `drivers`
  (#792) and internal or client-copy rendering of verified packs.

## Changed and fixed

- Streamed reconciliation inputs, refused variance differences outside the
  decimal range, exempted only `producer.commit` in render checks, replayed the
  committed fuzz corpus from Rust (#768), ported release-binary smoke tests to
  Rust (#777), updated the pinned Rust toolchain to 1.100.1 and trimmed redundant
  internal code (#805).

# v1.2.0

## Added

- `close-control jet`: journal-entry tests and a Benford first-digit test
  over a general-ledger listing.
- `close-control schedule`: prepayment and accrual schedule reconciliation
  (#698).
- `close-control duplicates`: possible duplicate bills and payments and missing
  monthly supplier bills (#699).
- `close-control fixed-assets`: fixed-asset register cost and accumulated
  depreciation tie-out to the trial balance.
- `close-control coding`: account and tax-code coding review against a contact's
  or account's prior coding.
- `close-control payroll`: 2026-27 PAYG Schedule 1 withholding and super
  guarantee reperformance.
- `close-control statement`: bank statement running-balance tie-out across
  lines and pages (#709).
- `close-control scorecard`: per-client category summary and score across
  saved close results.
- `close-control mcp`: read-only MCP stdio server and bundle manifest for the
  file-reading commands.
- Library modules for a residual taxonomy, a sealed audit binder and flux
  checks ([close extensions](docs/close-extensions.md)). No command or close
  review pack runs them yet.

## Changed and fixed

- Fixed statement refusal error prefixes, aligned payroll `past_calendar_days`
  and missing-receipt descriptions, and added scorecard BOM-hash and CLI
  validation coverage (#710).
- Release binaries now ship for 6 native targets: Linux (`x86_64` and `aarch64`
  static musl), macOS (`x86_64` and `aarch64`) and Windows (`x86_64` and
  `aarch64`) (#711).

# v1.1.0

## Added

- `queue --summary` adds a roll-up of the displayed packs: how many are
  `PASS`, `REVIEW` and `BLOCKED` and which pack directories they are, how many
  packs and exceptions each control raised, and which controls did not run where.
  The client label is the pack directory's name. Without the flag the queue keeps
  its bytes. `--s` remains an abbreviation for `--status` (#529).
- `--require-control reconciliation_coverage` runs a new control,
  `reconciliation_coverage`, which raises `REVIEW` for each balance-sheet
  account (`Section` `Assets`, `Liabilities` or `Equity`) with a closing
  balance that no `--subledger` row or computed equity reconciliation ties out,
  and for each account with a balance and no tie whose `Section` is none of
  those nor `Revenue` or `Expenses`. The pack adds no member: the accounts are
  its exceptions. Without the requirement nothing changes (#536).
- `review` and `workbench` take `--contacts`, a `ContactID,Name,ABN` CSV, and
  run a new control, `contact_register`: `REVIEW` for an ABN that is not 11
  digits or fails the ABN check digits, for one valid ABN on several contacts,
  and for one name on several contacts once case and spacing are ignored. A
  blank ABN is not checked, and nothing is looked up. Without the option the
  output is unchanged (#536).
- `close-control demo --output DIR` writes the fabricated example inputs, which
  are built into the executable, to `DIR/inputs` and reviews them into
  `DIR/pack`, so a downloaded executable shows a sample pack without a
  checkout. The pack is the one the `just demo` source command writes, byte for
  byte, and the command exits `2` like it. `DIR` must be new or empty and
  outside any version-control checkout; otherwise it exits `1` and writes
  nothing (#536).
- The `close-review` skill installs as a Claude Code plugin with
  `/plugin marketplace add ryanduguid/accounting-review-pipeline` and then
  `/plugin install close-review@accounting-review-pipeline`. The plugin does not
  install `close-control`; download and verify the executable from this release
  (#533).

## Changed

- `gst_reasonableness` accepts GST accounts classed `gst_collected` and
  `gst_paid`, and then also compares each side with 1/10 of its taxable sales or
  creditable purchases, so equal shortfalls on both sides, which offset in the
  net figure, are raised for review. Its settlements declaration then takes a
  `Side` column. Mappings that class GST accounts `gst` behave as before (#536).
- Tests only: path resolution, text and decimal boundaries, probe stream
  framing and pack integrity gain regression tests (#544, #551, #552, #556).
- Documentation: the reviewer quick start and the 1.0.0 notes' licence name are
  corrected (#532, #553).

## Fixed

- A build that does not set `ACCOUNTING_REVIEW_SOURCE_COMMIT` now records a
  valid `GITHUB_SHA` as the `producer` commit, so packs from a GitHub Actions
  build, the release build included, name its commit instead of `unknown`. The
  1.0.0 executables record `unknown` (#530).
- A JSON input to `classify`, `compare`, `reconcile`, `schedule` or `view`, or
  a `--equity-schedule` file, that ends straight after a complete `\uXXXX`
  escape in an unclosed string, such as `"\u00e9`, is reported as an
  unterminated string, as CPython reports it, instead of as an invalid escape.
  It is refused either way (#543).

## Known issues

- `reconcile` reads every transaction row into memory before it applies its
  100,000-item limit, so a file over the limit is refused only after it has
  been read in full.
- `src/tables.rs` names `tools/gen_unicode_tables.rs` as its generator, which
  this component does not include. The file is a byte-for-byte copy of
  Workpaper Review Gate's generated table, and no test checks that the 2
  copies stay equal.
- macOS builds and Aikido scans remain unverified for this release.

# v1.0.0

- Relicensed from Apache-2.0 to the Ryan Duguid Public Attribution Licence 1.0
  (the FSL-1.1-ALv2 text with a public attribution condition, and Apache-2.0 as
  the future licence). Released versions keep their licence.
- Breaking: replace the Python runtime and `closecontrol` import API with the
  native Rust `close-control` command. Download the Linux x86_64 (musl) or
  Windows x86_64 executable from this GitHub Release, or install from this
  directory with `cargo install --locked --path . --bin close-control`. Python
  callers must invoke the command and read its files. Nothing is published to
  PyPI or crates.io.
- Retain review/workbench, view, queue, reconcile, drivers, compare, classify
  and schedule, their status/exit contracts and platform-specific output bytes.
  `close-control --version` now reports `close-control 1.0.0`.
- `reconcile` names outstanding items carried over more than one period in
  `review.html` and in a new `carried_over` key in `reconciliation.json`, which
  appears only when there is such an item. Runs without one keep their bytes.
- `review` and `workbench` take a repeatable `--require-control NAME`. A named
  control that was skipped or failed raises a `REVIEW` exception from the new
  `required_control` control, so the pack cannot reach `PASS`. An unknown name is
  exit 1. The option makes `--req`, `--requ`, `--requi`, `--requir`, `--require`,
  `--require-` and `--require-c` ambiguous: they used to abbreviate
  `--require-calculation`, so write `--require-ca` or longer. A build older than
  this option refuses a flagged pack in `view`. Packs record each name and state in
  a new `required_controls` key, which appears
  only when the flag is used; runs without it keep their bytes. `--require` no
  longer abbreviates `--require-calculation`, as it now matches 2 options.
- Preserve the original decimal contexts, input validation, source hashes,
  spreadsheet guards, four-file rollback and read-only pack verification.
- Match Python's shortest floating-point spelling when hashing calculation
  evidence, including exact decimal ties whose adjacent spelling round-trips.
- Deliberate divergence: `drivers` refuses non-finite variance differences in
  coherently hand-edited packs. The Python implementation could emit non-finite
  amounts for those packs; generated review packs contain finite values.
- Parser and failure diagnostics are checked against frozen CPython 3.15 over
  the migration corpus. That corpus does not establish every possible argparse,
  operating-system error or Python test behaviour. Rust uses a fixed JSON
  nesting limit of 1,000; Python's recursion limit depends on its runtime stack.
  Help uses fixed captured text and does not adapt its width or colour to the
  terminal. Interactive terminal presentation remains unverified.
- Port the clearing and equity demos to optional Rust tools. Retain the
  cross-repository Python utility driver pending its separate migration; it
  invokes the native close command and records its Cargo lock and version.
- Record a `producer` block (component, version, source commit or `unknown`,
  pack contract `2`) in packs the command writes, repeated in the summary's
  Scope section and cross-checked by `view`. Set
  `ACCOUNTING_REVIEW_SOURCE_COMMIT` at build time to record the commit. Packs
  without the block still verify; a `view` from before it refuses packs that
  carry it. The library and the Python differential probe write none.
- New optional `gst_reasonableness` control: with `--gst-mapping` and
  `--gst-settlements`, a REVIEW finding when the period's net GST movement,
  with the declared BAS payments, refunds and clearing journals added back,
  differs from 1/10 of taxable sales less 1/10 of creditable purchases by more
  than `--gst-absolute-tolerance` (default 1.00) plus
  `--gst-percentage-tolerance` (default 0.01) of the GST expected, a review
  heuristic rather than a rounding bound. An account with movement and no
  class, or classed `mixed`, stops the control with its reason and names it
  under `controls_not_run`, as does a missing, unreadable or malformed
  settlements declaration; the control relies on the declaration and cannot
  verify it. Packs without the options are unchanged; the differential probe
  drops the 4 new options from the help it compares with the frozen baseline,
  and a test checks them in the raw help.
- macOS builds and Aikido scans remain unverified for this release.

# v0.2.0

- Breaking: requires Python 3.11 or later. CPython 3.10 reached end of life on 1 October 2026; 0.1.8 remains the last release that installs on Python 3.10 ([#318](https://github.com/ryanduguid/accounting-review-pipeline/pull/318)).
- New `close-control classify` compares a selection of postings, before and after any recode, with supplied purpose and expected-account assertions. A posting whose original account disagrees with its evidence is `REVIEW` (exit 2) with `CODING_DIFFERENCE`, and the original discrepancy stays visible after a recode. It reports evidence only and changes no close finding ([#319](https://github.com/ryanduguid/accounting-review-pipeline/pull/319)).
- Calculation evidence and review acknowledgements refuse a JSON member stated twice at any depth, `COMPUTED` evidence needs at least one advisory note with text, and a period with an impossible month or non-ASCII digits takes the unreadable-period `REVIEW` path ([#307](https://github.com/ryanduguid/accounting-review-pipeline/pull/307)).
- Opening items refuse duplicate members, and opening items, equity schedules, comparison responses and the viewer report JSON nested too deeply to parse, or holding an over-long integer, as an input error instead of a traceback ([#309](https://github.com/ryanduguid/accounting-review-pipeline/pull/309)).
- The installed-wheel smoke test runs `review`, `view`, `drivers`, the balance policy and the tamper refusal outside the checkout, and the monthly owner review guide documents its dated workflow ([#304](https://github.com/ryanduguid/accounting-review-pipeline/pull/304)).

# v0.1.8

- Breaking: the `openaccountants-au` console script is removed, with its `closecontrol/pipeline_cli.py` stub. It only printed that it was quarantined and exited 2; use `close-control` for the close pack and `ato-benchmark-compare` for range tests.
- Calculation evidence with a malformed boolean flag, or a `COMPUTED` result its producer marked `validation.accepted=false`, now blocks reliance through the existing unreadable-evidence and validation paths. The loader used to read `synthetic_input="false"` as true. Present flags must be JSON booleans; omitted legacy flags and genuine refusals are treated as before.
- A `period_variance` exception says when an account's YTD net balance changed sign. `percentage_change` is unsigned, so a 20,000 credit that became a 30,000 debit read as 250% with nothing to show the move across zero.
- `workbench` is now an alias of `review`; its arguments and banner are unchanged.
- The utility workflows example (`examples/utility_workflows.py`) runs each project under Python 3.12 rather than 3.11.

# v0.1.7

- Refuse a `--percentage-threshold` above 1, from the command line and from
  `review_close`, with "use a fraction: 0.10 means 10%". A whole number such as
  10 was read as 1000%, so an account had to move by ten times its prior
  balance before the variance gate fired, and the close returned `PASS`.
- Record in `docs/close-comparison.md` that close comparison misses a small
  recurring mis-coding: a 12-month fabricated ledger with one recurring 150
  mis-coding names no affected account at the default thresholds.

# v0.1.6

- Add an opt-in `--balance-policy` file to `close-control review`. It flags a
  balance on the wrong side, a balance left in an account expected to be nil
  (such as suspense or clearing) and an account expected to move every month
  that did not. The firm declares each account's expected side and movement;
  nothing is inferred from `Section` or account names. Findings are `REVIEW`
  exceptions under the `balance_policy` control, and the policy file's digest
  is recorded.
- Add `close-control drivers`, which lists the largest transactions behind each
  `period_variance` exception from a verified pack and a transactions CSV,
  with the unexplained remainder. It uses no model and writes to a separate
  output directory; the pack and the `review` command are unchanged.
- Hold back a computed figure that names no rate table instead of publishing it
  as relied on, as a wrong-period figure already was, and refuse every Cc, Cf
  and Cs character in calculation evidence, the set the loader refuses.
- Keep clearing-reconciliation decision groups and notes intact when a
  generated CSV is reused.
- Require extended-format ISO dates (`YYYY-MM-DD`) in loaded files, so a pack
  gates identically on every supported Python version.
- Read the utility workflow handoff files as UTF-8.
- Document a reviewer quick start that runs the published release without a
  clone.

# v0.1.5

- Compare the acknowledgement effect against the writer's fixed sentence, so a
  rewritten or blank statement is refused rather than returned as agreed.
- Hold pack items to the writer's exact member set.
- Sum the four integrity totals with `Inexact` trapped. A file whose amounts
  would round is refused as malformed input with exit 1 instead of compared
  inexactly, so a $1.0000000000000000000000000001 debit no longer reads as
  balanced against a $1.00 credit.
- Read optional calculation evidence from disk and decide whether the close may
  rely on it. The package still performs no calculation, holds no credentials
  and contacts nothing; the evidence tests run with sockets blocked.
- Check supplied account mappings against explicit section and reporting-group
  pairs, retaining the review status and the original values.
- Record the controls not run for mapping, for subledger when rows are
  supplied, and for calculation evidence.
- Add close comparison, equity movements and evidence schedules, with a
  repository-owned driver for the close, forecast and provenance workflows.
- Rebuild the viewer's Scope, Exceptions and Human acknowledgement sections
  from the JSON, and settle a reconciliation suggestion's group label once so
  `reconciliation.json`, `review.html` and `suggestions.csv` name the same
  group.

# v0.1.4

- Include the disclaimer and documented examples in the source distribution.
- Preserve BLOCKED fixture results and reject unreviewed local workflow actions.
- Validate exact release triggers through the strict YAML loader.

# v0.1.3

First namespaced release from the maintained
`packages/monthly-close-control-plane` source in the Accounting Review
Pipeline. Project and component links now identify the canonical monorepo,
release guidance uses the protected component tag, and the fabricated local
close loop resolves the co-located Elizabeth Anne Alexander package. The
control engine, status and exit-code contracts, and fabricated fixtures are
unchanged from v0.1.2.

# v0.1.2

Changes since `v0.1.0`:

- bind close-pack provenance to the exact source bytes and report the physical CSV line for rejected records
- accept canonical code-less accounts while retaining the account-identity controls
- refuse unsafe source/output path collisions and keep surrogate characters out of published packs
- accept a UTF-8 BOM in review-note JSON
- neutralise every spreadsheet formula prefix (`=`, `+`, `-`, `@`) in CSV output cells
- add the local close workbench command and a read-only pack viewer that verifies status, source digests, boundary statement and exception reconciliation agree across the 3 artefacts before rendering anything, printing the SHA-256 of each displayed file; verification failures exit 1 without displaying
- quarantine the legacy `openaccountants-au` entry point: it prints a redirect on stderr and exits 2, and `llms.txt` documents it as quarantined rather than working
- adopt the shared release-policy workflow and publish the attested distribution to PyPI via trusted publishing
- add editorconfig, CODEOWNERS, mailmap, job timeouts, Dependabot pacing, `llms.txt`, project URLs and a DISCLAIMER, with documentation corrected so every claim matches the repository.

## Unreleased: Phase B viewer

The read-only viewer described above ships in this release. Its standard-library-only import surface remains enforced by tests that parse its AST.

## Review-first policy

Exceptions remain visible for a human reviewer. An acknowledgement records that review occurred; it does not approve a close or change a result to `PASS`. The package posts no journals, makes no payments, lodges no returns and locks no period.
