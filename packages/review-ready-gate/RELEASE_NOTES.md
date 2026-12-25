# Unreleased

- `gate --exception-ledger` accepts a task that names a missing evidence, account coverage or
  out-of-period finding from `close-control health-check`.
- A `prior_findings.csv` with a header and no rows is listed under 'Controls not run', as the
  README says. Before, the summary said that every control ran. The status is unchanged.
- `compare` gives `NOT_COMPARABLE` for every finding absent from a later run that has a
  missing or empty file. Before, it gave `NOT_RAISED`, as if the file had been checked.
- A pack made with `--exception-ledger` lists the ledger's SHA-256 in its source evidence as
  `exception_ledger`, without the file's own name. `compare` gives `NOT_COMPARABLE` for a ledger finding when the later pack lists no
  ledger, which includes every pack made before this version.
- A ledger finding that was `OPEN` in `prior_findings.csv` is marked `repeat`, as others are.
- A finding on a ledger task whose ID is not an opaque identifier gives the task's position in
  the ledger, and a state the ledger does not define is not quoted. Before, both were copied
  to the pack.
- `--audit-log` refuses an existing file that is not an audit log, such as the ledger. Before,
  it added a line to the file.

# v1.5.0

Dated 25 December 2026. Install together with `monthly-close-control-plane` 2.1.0:
`review-ready` 1.4.2 and earlier refuses approvals made by `close-control` 2.1.0.

- `gate --exception-ledger` verifies approvals that also cover the task's source reference,
  proposed treatment, rationale, decision owner and `requires_review`, and blocks the pack
  if any of them changed whilst the task is `done`. It also blocks the pack if a task that
  is not `done` holds an approver, approval time or MAC. Approvals made by earlier versions
  of `close-control` still verify, but keep their narrower cover: a change to one of those 5
  fields in them is not found.
- An approval covers its own task, not the ledger. The gate does not find a task that was
  deleted, or one whose approval was removed whole and whose state was set to `skipped`
  with no review or treatment. Keep a copy of the ledger to compare.
- `view`, `queue` and `compare` refuse a pack with a control or formatting character, such
  as a line break or a terminal code, in any of its text. Only the reviewer's comment may
  hold line breaks and tabs. `gate` could copy such a character from an exception ledger
  into a reason; it now writes `\ufffd` in its place. If an earlier pack is refused for
  this, run the gate again.
- `gate --audit-log` records the exception ledger's `entity_id`, or the new `--entity-id`
  when there is no ledger. Before, every line named the same placeholder entity. Without
  either, the gate refuses to run.
- The audit key must be at least 16 bytes. The key and the entity are checked before the
  pack is written.
- `gate` accepts `--audit-key-env`, which the v1.2.0 notes listed but the command refused.

# v1.4.2

`review-ready` behaves as in 1.4.1: the Rust source is unchanged.

## Added

- This is the project's final PyPI release. `pip install review-ready-gate==1.4.2`
  installs this release's executable, unchanged, on Linux, macOS and Windows
  (x86_64 and arm64). It replaces the Python 0.3.0 package, whose
  `reviewready` module is gone. Later versions are on GitHub releases.
- Coming from 0.3.0, a pack that was `READY` needs more before it can be again.
  In the `bas`, `month_end` and `year_end` profiles, list every bank account's
  trial balance `AccountID` under `bank_accounts` in the self-review, and give
  `bank_rec.csv` a reconciled row for each that agrees with the trial balance. A
  `bas` self-review must also declare `reporting_method` (`simpler` or `full`)
  and `submission_stage` (`draft`), and the trial balance must hold every account
  in `gst_control_gl.csv` with a balance that agrees with that file.
- The manifest now allows a crates.io upload. This release does not make one.

## Changed

- Refreshed the package locks and licence notices, including `libc` 0.2.192
  (#924).

# v1.4.1

## Fixed

- Child path resolution failure in `review-ready` now returns an error instead
  of panicking (#915).
- `report::md_cell` now escapes Markdown link delimiters (`[`, `]`, `(`, `)`)
  and `&`, and `evidence_markdown` escapes `file`, `locator` and `sha256`
  individually before formatting the link template (#916).

# v1.4.0

## Added

- BAS `reporting_method` (`simpler` or `full`) and `submission_stage` (`draft`
  or `lodged`) self-review metadata validation for `bas` packs, emitting
  `BAS_METADATA_MISSING`, `BAS_REPORTING_METHOD_CONFLICT` and
  `BAS_SUBMISSION_STAGE_CONFLICT` (`NOT_READY`) findings alongside updated
  schema, examples and tests (#904).

## Fixed

- Credential redaction no longer splits an earlier `[REDACTED credential N]`
  marker at its internal space during the keyed pass whilst preserving
  redaction of percent-encoded text imitating a marker (#909).

# v1.3.2

## Added

- Third-party licence notices in each release archive, beside `review-ready`:
  `THIRD-PARTY-LICENSES.txt` (the licence texts and copyright notices of the
  Rust crates the executables are built from, followed by musl's
  `COPYRIGHT`), `Rust-COPYRIGHT-library.html` (the Rust standard library's
  copyright notices), `Unicode-LICENSE.txt` (for the Unicode Character
  Database 17.0.0 data behind the character tables) and `Python-LICENSE.txt`
  (CPython's licence, for the code ported from or adapting CPython). Each
  archive holds 8 files instead of 4. The source archives keep these files
  under `data/`.

## Fixed

- `NOTICE` now names the code ported from or adapting CPython 3.15, the
  Unicode data behind the character tables, and the third-party crates, Rust
  standard library and musl libc 1.2.5 that the executables include, with the
  licence file that covers each.

## Changed

- Readiness JSON is parsed in place and its field ordering is reused; number,
  error and report formats are unchanged (#863).
- Refreshed compatible Cargo dependencies, including `sha2` 0.11.3 and
  `windows-sys` 0.101 (#835, #854, #862).
- The release caller pins `ryanduguid/release-policy` `v0.15.1` (`3c9de7be`)
  (#874).

# v1.3.1

`v1.3.0` was not published after GitHub's `windows-latest` runner image removed
`unzip` during `cargo-auditable` installation. `v1.3.1` pins
`ryanduguid/release-policy` `v0.12.1` (`c86cd151`) and ships all `v1.3.0`
changes.

# v1.3.0

## Added

- Pattern-based one-way credential redaction across `review-ready-gate` outputs,
  persisted reports and error diagnostics (`ReadinessPack::redacted_credentials`),
  reducing the risk of accidental exposure of recognised token and key formats
  whilst preserving original `SourceSnapshot` bytes and SHA-256 digests (#831).

# v1.2.1

## Fixed

- Enabled `Json::get_mut`, `Json::as_array_mut` and `pyjson::canonical` under
  `#[cfg(any(test, feature = "probe"))]` so default-feature `cargo test --locked`
  builds cleanly during release packaging (the `v1.2.0` tag failed before
  publication; all `v1.2.0` changes ship in `v1.2.1`).

# v1.2.0

## Added

- `review-ready gate --exception-ledger` and `--keyring`: validates principal-bound
  exception ledgers with domain-separated HMAC-SHA256 `approval_mac` verification,
  segregation-of-duties checks, strict 16..64 hex opaque identifiers and fail-closed
  blocking on unresolved, unsigned or tampered tasks (#810).
- `review-ready gate --audit-log` (`.jsonl` or `.csv`) with `--audit-key-file` /
  `--audit-key-env`: emits strictly PII-free keyed HMAC-SHA256 audit log entries
  after pack publication (#810).
- Added contradiction, bank-account coverage (`bank_accounts`), pack hygiene and
  PAYG instalment `5A = T1 * rate` tie-out checks across `bas` and `month_end`
  profiles, and refused non-AUD or non-accrual Xero trial balance exports.

## Changed

- Updated the pinned Rust toolchain to 1.100.1, ported release-binary smoke tests
  to Rust (#777) and trimmed redundant internal code (#805).

# v1.1.0

## Added

- `--profile ias` checks an instalment activity statement pack (trial balance,
  activity statement, open items and self-review) without requiring GST labels
  `1A`/`1B` or `gst_control_gl.csv`. Both `bas` and `ias` profiles check the
  activity statement's arithmetic (`W1` to `W5`, `4`, `1C`, `1D`, `7C`, `7D`),
  and accept optional `paygw_control_gl.csv` tie-outs with opening-balance
  roll-forward (#703).

## Changed

- Release binaries now ship for 6 native targets: Linux (`x86_64` and `aarch64`
  static musl), macOS (`x86_64` and `aarch64`) and Windows (`x86_64` and
  `aarch64`) (#711).
- Hardened decimal parsing, recovery evidence preservation, publication guards
  and path handling across the readiness engine, and simplified binary
  entry points (#660, #662, #672, #696).

# v1.0.1

## Fixed

- A build that does not set `ACCOUNTING_REVIEW_SOURCE_COMMIT` now records a
  valid `GITHUB_SHA` as the `producer` commit, so packs from a GitHub Actions
  build, the release build included, name its commit instead of `unknown`. The
  1.0.0 executables record `unknown` (#530).

## Changed

- Tests only: readiness input, document refusal, publication, probe, path,
  decimal and differential start-up contracts gain regression tests (#544,
  #546, #547, #551, #558). The command's behaviour is otherwise unchanged.
- Documentation: the release guide and the 1.0.0 notes' licence name are
  corrected (#532, #553).

## Known issues

- The `bas` profile has no instalment activity statement variant. A pack whose
  activity statement has no labels 1A and 1B, as an IAS has none, is
  `NOT_READY` with `TIEOUT_BREAK`.

# v1.0.0

- Relicensed from Apache-2.0 to the Ryan Duguid Public Attribution Licence 1.0
  (the FSL-1.1-ALv2 text with a public attribution condition, and Apache-2.0 as
  the future licence). Released versions keep their licence.
- Replace the Python runtime and import API with the `review-ready` Rust binary.
  Preserve the five commands, readiness statuses, exit codes, pack schemas,
  decimal controls, document evidence and publication recovery protocol.
- `gate` takes a repeatable `--require-control NAME`. A named control that was
  skipped or failed raises a `NOT_READY` finding, `REQUIRED_CONTROL_SKIPPED` or
  `REQUIRED_CONTROL_FAILED`. An unknown name is exit 1. The option makes `--r` and
  `--re` ambiguous: they used to abbreviate `--review-note`, so write `--rev` or
  longer. A build older than this option refuses a flagged pack in `view`. Packs
  record each name and state in a new `required_controls` key, which
  appears only when the flag is used; runs without it keep their bytes.
- Add `queue`: verify several packs named by repeated `--pack-dir` and list
  each one's status, finding codes and controls not run. `--status` filters the
  list after every pack verifies, and `--summary` counts the displayed packs by
  status, finding code and control not run. The client label is the pack
  directory's name. Exit `0` whatever the statuses; `1` if any pack fails.
- Add `--version` for native executable identity checks. Power BI records the
  native version and executable hash alongside the Python close-control identity.
- Use native help, usage and JSON syntax diagnostics. Limit JSON nesting to
  1,000 containers and decimal rendering to a 1 GiB resource ceiling.
- Decode publication control files as UTF-8. Unix SIGTERM is managed at writer
  checkpoints; SIGINT and Windows process termination can leave unresolved state
  that requires review before retrying.
- Record a `producer` block (component, version, source commit or `unknown`,
  pack contract `2`) in packs the command writes, repeated in the summary's
  Scope section and cross-checked by `view`. Set
  `ACCOUNTING_REVIEW_SOURCE_COMMIT` at build time to record the commit. Packs
  without the block still verify; a `view` from before it refuses packs that
  carry it. The library and the Python differential probe write none.
- Breaking: the `month_end` profile requires `bank_rec.csv`. A balanced pack
  without its bank reconciliation used to reach `READY`, with the control listed
  only under 'Controls not run'; it is now `NOT_READY` with `MISSING_ARTEFACT`.
- Breaking: each bank reconciliation `GLBalance` must agree with the current
  trial balance's `YTDDebit - YTDCredit` for its `AccountID`, within
  `--tieout-tolerance`. A reconciliation that agreed only with itself used to
  reach `READY`; it, and an account the trial balance does not hold, is now
  `NOT_READY` with `BANK_REC_BREAK`. Balances are debit-positive, so an
  overdrawn account's balances are negative.
- `year_end` takes an optional `fs_mapping.csv` (`StatementLine,AccountID,NormalBalance`)
  that computes each `TIED` line's `StatementAmount` from the trial balance,
  within `--tieout-tolerance`. A disagreeing line, a mapping to an account or line
  the pack does not have, and a trial-balance account with a balance on no line
  are `TIEOUT_BREAK`; a `TIED` line with no mapped account is
  `TIEOUT_UNSUPPORTED`. Without the file, `fs_mapping` is listed under
  'Controls not run' and `--require-control fs_mapping` makes it a condition.
- `bas` takes an optional `bank_rec.csv` and runs the bank reconciliation on
  it as `month_end` does: a statement balance that disagrees with its
  `GLBalance`, or a `GLBalance` that disagrees with the trial balance, is
  `NOT_READY` with `BANK_REC_BREAK`. Without the file the status is unchanged
  and `bank_rec` is listed under 'Controls not run': a BAS pack's JSON, its
  summary and the printed list show one more control not run than before.
  `--require-control bank_rec` makes it a condition.
- Breaking: in the `bas` profile, the GST control accounts must be in the
  trial balance, and their closing `YTDCredit - YTDDebit` must equal the GST
  control file's movement plus the balance they carry in, within
  `--tieout-tolerance`. The activity statement's optional `GST_OPENING` label
  declares the balance carried in from before the period and still held at
  `period_end`, such as an unpaid earlier BAS or the cents whole-dollar labels
  leave, but not an earlier BAS paid during the period; without it the balance
  carried in is taken as nil, and a break says so. A break, and the existing
  1A less 1B break, names a posting whose direction and size, or twice its
  size, explain the difference, or a difference divisible by 9 cents. The
  `bas-ready` and `bas-blocked` examples' trial balances now hold GST account
  820.
- A `bas` self-review may declare `period_start`, an ISO date not later than
  `period_end`. A GST control posting dated before it is `NOT_READY` with
  `PERIOD_ORDER`, as one dated after `period_end` already is, so an earlier
  quarter's GST control file no longer passes the date check. The key is
  optional and the other profiles refuse it; a self-review without it loads
  and is checked as before.
- The `review-ready` executable ships on this GitHub Release for Linux x86_64
  (musl) and Windows x86_64, with source archives, SBOMs and signed
  provenance. Nothing is published to PyPI or crates.io.

# v0.3.0

- Breaking: requires Python 3.14 or later. 0.2.0 remains the last release for Python 3.11 to 3.13 ([#321](https://github.com/ryanduguid/accounting-review-pipeline/pull/321)).
- Licence: Apache-2.0 replaces MIT, with a `NOTICE` file whose attribution anyone redistributing the package or a derivative must keep. Versions already released stay under MIT ([#358](https://github.com/ryanduguid/accounting-review-pipeline/pull/358)).
- The BAS tie-out accepts labels 1A and 1B reported in whole dollars: when both are integral, a difference under $1 from the cents-level GST control movement no longer breaks the tie-out, and a failing finding names the allowance ([#341](https://github.com/ryanduguid/accounting-review-pipeline/pull/341)). Real activity statements used to return `NOT_READY` almost every time.
- `review-ready gate` publishes its three pack files through a `.reviewready` control directory inside `--output`, so an interrupted or concurrent write can no longer leave a mixed pack that the viewer accepts. `verify_pack` refuses a pack whose revision changes while it is read ([#340](https://github.com/ryanduguid/accounting-review-pipeline/pull/340)).
- An oversized CSV header or field is reported as a `SchemaError` with the source path and exit 1, and no pack JSON is written ([#353](https://github.com/ryanduguid/accounting-review-pipeline/pull/353)).

# v0.2.0

- Breaking: requires Python 3.11 or later. CPython 3.10 reached end of life on 1 October 2026; 0.1.10 remains the last release that installs on Python 3.10 ([#318](https://github.com/ryanduguid/accounting-review-pipeline/pull/318)).
- The self-review and review acknowledgement loaders refuse a JSON member stated twice at any depth, so a conflicting second value can no longer replace the first ([#307](https://github.com/ryanduguid/accounting-review-pipeline/pull/307), [#309](https://github.com/ryanduguid/accounting-review-pipeline/pull/309)).
- `load_self_review` and the viewer report JSON nested too deeply to parse, or holding an over-long integer, as `SchemaError` instead of a traceback; `review-ready gate` used to end in a `RecursionError` traceback on 100,000 nested arrays ([#309](https://github.com/ryanduguid/accounting-review-pipeline/pull/309)).

# v0.1.10

- `review-ready compare` tracks document coverage between readiness runs. Removing an unreviewed supporting document used to leave the earlier finding labelled `NOT_RAISED` with no change in scope; that finding is now `NOT_COMPARABLE`, and the comparison reports the change as `document_coverage` under `scope_changes`. Document slots come from filenames and need exactly one original file each; changed evidence labels are accepted. Readiness statuses, pack verification and finding groups are unchanged.
- The internal `TieOutRow.statement_amount` field, which was parsed and never read, is gone; the package exports only `ReadinessPack` and `review_pack`. The loader still validates that column.

# v0.1.9

- Flag GST control postings dated after the self-review's `period_end` as
  `NOT_READY` (`PERIOD_ORDER`, slot `gst_control_gl`). The BAS tie-out summed
  every GST row, so a GST file and activity statement from the next quarter tied
  and read `READY` for the declared quarter. Only the upper bound is checked;
  a lower bound needs a period start the self-review does not carry yet.
- State two limits in the README: a bank reconciliation is checked against the
  GL balance it records itself, not the pack's trial balance, and the GST
  control file only for postings after `period_end`.
- Add `review-ready compare`, which verifies two runs of one pack and reports
  status, source digest and finding-group changes as `NEW`, `RECURRING`,
  `CHANGED`, `NOT_RAISED` or `NOT_COMPARABLE`.
- Link DrDebits at its renamed repository, `llm-tax-guardrails`.

# v0.1.8

- Add local synthetic document intake with a separate human transcription
  review and optional evidence controls. The original, extraction and review
  bytes are bound to the saved pack and the verified view. A missing pack input
  still reports `NOT_READY`; a genuine context mismatch blocks. Existing
  invocations and schemas are unchanged, and there is no new runtime
  dependency.
- Accept only the extended ISO date the loader requires in the readiness pack.
- Add a missing-evidence evaluation: fabricated month-end packs that each
  remove or empty one artefact, plus an edited-artefact case.

# v0.1.7

- Bind the trial balance to the declared period and check the acknowledgement effect the pack records, not the one the preparer asserts.
- Hold pack items to the writer's exact member set.
- Sum trial-balance totals exactly or refuse the file, and set the decimal context at every gate entry point.
- Close the viewer, parser, Power BI and documentation findings from the September fact check.
- Require the component's own checks to pass before a release is published.

# v0.1.6

- Return NOT_READY for exception tie-outs and report unreadable inputs as input errors.
- Verify the complete canonical summary and derive viewer status from its findings.
- Prevent a preparer from acknowledging their own pack.

# v0.1.5

The `review-ready-gate/v0.1.4` tag was pushed on 7 September 2026 and its
release workflow failed at startup: the shared policy commit it called,
`787db459`, had been left unreachable by a later release-policy history
rewrite, so no job ran and no release or PyPI upload was created. A pushed tag
is never moved, so the same tree ships as `v0.1.5` with every root release
caller repointed to `fcf25e5`, the on-`main` commit whose tree is identical to
the dead pin.

Discovery copy leads with the public name, Workpaper Review Gate, and the
sibling links point at the components' maintained homes inside the Accounting
Review Pipeline. The release workflow calls the shared Python release policy at
a commit reachable from that repository's `main`, and the component's CI now
runs the shared gates:
its own lockfile check, ruff, mypy, pytest with branch coverage on Python 3.10,
3.12 and 3.13, pip-audit over the locked environment and an installed-wheel
smoke, with the check tools pinned in the `dev` extra. The published schema
identity, runtime behaviour and fabricated fixtures are unchanged from v0.1.3.

# v0.1.3

First maintained release from `packages/review-ready-gate` in the Accounting
Review Pipeline. Project, citation and evaluation links now point to the
canonical monorepo, and the namespaced release publishes through the shared
attested Python policy. The published schema identity, runtime behaviour and
fabricated fixtures are unchanged from v0.1.2.

# v0.1.2

Correct source-distribution evidence packaging and immutable documentation
metadata. Product runtime behaviour and fabricated fixtures are unchanged.

Local CLI that gates BAS, month-end, and year-end workpaper packs before they
reach manager review. Fabricated fixtures only. Not advice.
