# Workpaper Review Gate

Workpaper Review Gate checks whether an Australian accounting workpaper pack is
ready for manager review. Version 1.5.0 provides the `review-ready` Rust binary.

From this component directory, install with Rust stable and run the fabricated demo:

```bash
cargo install --path . --locked
review-ready gate --profile bas --pack examples/bas-ready --output ../../../review-ready-demo/bas-ready
```

The demo exits `0` for `READY`. A human still decides whether the pack may proceed.
Python imports and the Python runtime were removed in this major version.
Released executables for Linux, macOS and Windows (x86_64 and arm64) ship on
`review-ready-gate/v<version>` GitHub Releases; verify one as
[RELEASING.md](RELEASING.md#verify-a-release) describes before running it.

```
+----------------------------------------------------------------------+
|                        Workpaper Review Gate                         |
+----------------------------------------------------------------------+
|     Stop incomplete workpapers reaching manager review               |
+----------------------------------+-----------------------------------+
| DR  what it gives you            | CR  what it needs                 |
+----------------------------------+-----------------------------------+
| READY / NOT_READY / BLOCKED      | a pack directory of artefacts     |
| cover sheet for the reviewer     | a self-review JSON from the prep  |
| repeat-finding flags             | -                                 |
+----------------------------------+-----------------------------------+
```

<div align="center">

[![tests](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/ci.yml)<br>
[![Rust stable](https://img.shields.io/badge/rust-stable-66023C?logo=rust&labelColor=000000&style=flat&logoColor=E5E4E2)](https://www.rust-lang.org/)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/License-AGPL--3.0--or--later-66023C?labelColor=000000&style=flat)](LICENSE)

</div>

[Browser evaluation](https://duguid.com.au/evaluate/manager-review-gate/) · [Reproduce locally](evaluation/manager_review_gate/README.md) · [Quick demo](#quick-demo) · [Release notes](RELEASE_NOTES.md)

The maintained source is under
[`packages/review-ready-gate`](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/review-ready-gate)
in the Accounting Review Pipeline. The `review-ready` command retains the 5
commands, flags, readiness statuses and payload formats of the Python baseline.

A local, **review-first readiness gate** for Australian public-practice packs. You point it at a folder of workpapers from a junior, an offshore team or an AI agent. It tells you whether that folder is allowed to enter manager review. It is a local review aid, not an approval system.

## Fabricated proof

| Pack | Result | What the gate reports |
| --- | --- | --- |
| `examples/bas-ready` | `READY` | No configured findings. A human still decides whether the pack may proceed. |
| `examples/bas-not-ready` | `NOT_READY` | Missing GST control export, incomplete self-review and a blocking open item. |

Open the [manager-facing browser evaluation](https://duguid.com.au/evaluate/manager-review-gate/) or reproduce the v0.1.5 manager-review result from the fabricated BAS fixtures with the [versioned evaluation pack](evaluation/manager_review_gate/README.md).

It is the missing upstream step in this stack:

```text
Incomplete pack
      |
      v
review-ready-gate      <-- maintained monorepo package
      |
      |  READY
      v
Manager review (judgement, risk, client impact)
      |
      v
Monthly Close Controls / payday-super-checker / other engines
```

[Monthly Close Controls](https://github.com/ryanduguid/accounting-review-pipeline) answers 'what material exceptions exist on these trial balances?'. This tool answers a prior question: **'is the pack even allowed onto the review desk?'** A file can have material variances and still be READY, because the preparer states that they are explained; the gate does not test that statement. A file with a missing GST control export is NOT_READY even if the numbers look tidy.

It does **not** connect to Xero, store OAuth tokens, write journals, lodge BAS, lock a period, call an LLM or claim that a file is correct. A `READY` result means no configured gate tripped on the files that were present; a human still decides.

## Why this exists

Preparation got cheaper. Review did not. Software, offshore capacity and AI all increase the number of files that hit the review desk. The scarce resource in a firm is the manager who can actually sign.

Missing tie-outs, open questions in email, an unbalanced trial balance and unresolved findings from last period send a pack back for more preparation. This gate checks for those gaps before the pack reaches the manager.

## Quick demo

The repository contains fabricated data only. Do not commit client workpapers.

For optional supporting documents, the [synthetic document intake example](examples/document-intake/README.md)
preserves original bytes, proposed fields and human corrections. It adds document checks to an
existing pack without replacing its trial balance or changing the readiness output schema.

The [missing evidence evaluation](evaluation/missing_evidence/README.md) shows what the gate
does when a month-end source is absent, empty, for the wrong period or edited after the gate
ran, including a balanced pack that is `NOT_READY` without its bank reconciliation.

[`examples/`](examples/README.md) is the assault course: every move the tool has, run against
fabricated data, with nothing at stake. Learn the flags here before pointing
it at a real pack.

Run the install and ready-demo command at the top of this README; it exits `0` and writes 3 files:

- `readiness-summary.md`: cover sheet a manager reads top to bottom
- `findings.csv`: one row per finding, for Excel or Power BI
- `readiness-pack.json`: structured evidence, source hashes and any supplied acknowledgement

The output also reserves `.reviewready` for writer admission and publication state.
Keep it with the pack when copying a directory. The 3 returned payload paths and
their contents retain their existing format. Use a private output directory with
cooperating writers; protection against hostile pathname replacement is outside
this protocol.

```bash
review-ready gate \
  --profile bas \
  --pack examples/bas-not-ready \
  --output ../../../review-ready-demo/bas-not-ready
```

The not-ready demo exits `2`. The GST control export is missing, the preparer has not certified the pack, a blocking open item is still OPEN and the same missing artefact was OPEN on the prior pack, so it is flagged as a repeat.

```bash
review-ready view --pack-dir ../../../review-ready-demo/bas-ready
```

`--output` points outside this checkout, and it has to: the command refuses an
output directory inside a version-control checkout, exiting `1` without
creating anything. A readiness pack names a client's file, its workpaper
references and every finding standing between it and manager review, and
inside a checkout it is one `git add -A` away from a history that every clone
copies. A `.gitignore` entry is a convention the next commit can waive, and it
does nothing about the copy sitting in the working tree meanwhile. A checkout
is any directory at or above the output holding `.git`, `.hg`, `.svn` or
`.bzr`, because the harm is the pack going under version control and every one
of those copies a committed pack to each clone. A directory inside the work
tree named by `GIT_WORK_TREE` counts too, since Git can hold its metadata
elsewhere and leave a tracked tree carrying no marker to find. A work tree
selected some other way, by `--work-tree` on another process's git invocation
or by `core.worktree` in a repository this command never opens, cannot be
discovered from here: the check is a backstop for the location you chose, not
a proof that a directory is untracked. An output the command cannot examine,
such as one behind a symbolic-link loop or an unreadable parent, is refused on
the same grounds rather than assumed safe. The refusal applies to
writing only: `review-ready view` still opens a pack wherever it already is.

Use exit code `0` only for `READY`, `2` for `NOT_READY` or `BLOCKED`, and `1` for a malformed file, an invalid command, an `--output` path inside a version-control checkout, or an `--output` path that cannot be written.

To run the gate on a schedule in CI, copy [examples/github-actions-readiness-check.yml](examples/github-actions-readiness-check.yml) into `.github/workflows/`.
It runs against a repo-stored synthetic pack, fails the job when the pack is `BLOCKED` and reports `NOT_READY` for a human. A `READY` result is still not an approval.

## What gets gated

| Profile | Required artefacts | Extra controls |
| --- | --- | --- |
| `bas` | trial balance, activity statement, GST control GL, open items, self-review | 1A less 1B ties to GST control movement; the GST control accounts roll forward to the TB; no GST posting dated after `period_end`, or before `period_start` where the self-review declares one |
| `ias` | trial balance, activity statement, open items, self-review | the [activity-statement checks](#payg-withholding-and-other-labels); with `paygw_control_gl.csv`, withholding ties to PAYG withholding control movement and those accounts roll forward to the TB |
| `month_end` | current TB, prior TB, bank rec, open items, self-review | bank rec statement against its GL balance, and that GL balance against the current TB; prior date earlier; same tenant |
| `year_end` | current TB, prior TB, tie-out matrix, open items, self-review | no `UNSUPPORTED` statement lines; with `fs_mapping.csv`, each `TIED` line computed from the current TB |

Optional in every profile: `prior_findings.csv`. An OPEN prior finding that is still present is marked `repeat`. Optional in `year_end`: `fs_mapping.csv`, the [computed statement tie-out](#computed-statement-tie-out). Optional in `bas` and `year_end`: `bank_rec.csv`, which runs the bank reconciliation described next; a declared bank account still needs a reconciliation row in the file (`BANK_REC_UNVERIFIED`), and `--require-control bank_rec` rejects a missing file via `REQUIRED_CONTROL_SKIPPED`. Optional in `bas` and `ias`: `paygw_control_gl.csv`, the [PAYG withholding tie-out](#payg-withholding-and-other-labels); use `--require-control paygw_control_gl` when its absence must prevent `READY`. An `ias` pack is an instalment activity statement, so it needs no 1A, 1B or GST control file.

The bank reconciliation is tied twice for each account. Its `StatementBalance`
must agree with its `GLBalance`, and that `GLBalance` must agree with the current
trial balance's `YTDDebit - YTDCredit` for the same `AccountID`, each within
`--tieout-tolerance`. `StatementBalance` and `GLBalance` therefore use that signed
convention: debit balances positive, credit balances negative, so an overdrawn
account is negative. A reconciliation prepared against an earlier ledger state,
or for an account the trial balance does not hold, is a `BANK_REC_BREAK`.

`bank_rec.csv` may add `AsAtDate` and `Status` columns. `Status` is `RECONCILED`,
`DIFFERENCE`, `UNVERIFIED` or blank; an `UNVERIFIED` row may leave both balances
blank and is not tied. The trial balance does not mark which accounts are bank
accounts, so a `bas`, `month_end` or `year_end` self-review lists them as
`bank_accounts` (trial-balance `AccountID`s). Each listed account, and each
account the file lists, needs a row that is neither `UNVERIFIED` nor `DIFFERENCE`
and, where `AsAtDate` is given, is dated `period_end`.
Otherwise it is `BANK_REC_UNVERIFIED`: `BLOCKED` in `year_end`, `NOT_READY` in the
other profiles. A listed account with no `bank_rec.csv` at all has no row, so a
`bas`, `month_end` or `year_end` pack that declares a bank account and supplies
no reconciliation is `BANK_REC_UNVERIFIED`. Every `bas`, `month_end` and `year_end`
self-review must list at least one bank account under `bank_accounts`: without
`bank_accounts`, or with an empty list, it fails `BANK_REC_UNVERIFIED`. An entity
without a bank account is outside those profiles, and they have no applicability
waiver. A `month_end` pack also
requires `bank_rec.csv` (`MISSING_ARTEFACT`); `bas` and `year_end` list
`bank_rec` under 'Controls not run' when the file is absent. The finding asks the
client for the period-end statement only when the self-review's
`bank_evidence_searched` names the sources already searched.

The GST control file is checked against the period the self-review declares. A
posting dated after `period_end` is a `PERIOD_ORDER` finding, and so is one dated
before `period_start` when a `bas` self-review declares it. One limit remains:
`period_start` is optional, so that packs prepared without it still load, and
without it a file from an earlier quarter passes the date check. The pack does
not record whether it was declared: check the self-review file that the pack's
`self_review` sha256 identifies.

A supplied activity statement alone does not establish whether the entity uses
Simpler BAS or Full BAS, or whether the file is a pre-lodgement draft or a
lodged copy. A `bas` self-review therefore declares `reporting_method`
(`simpler` or `full`) and `submission_stage` (`draft` or `lodged`); non-`bas`
profiles refuse both keys. Missing declarations emit `BAS_METADATA_MISSING`
(`NOT_READY`) separately from conflicts: a `simpler` declaration with Full-BAS-only
labels (`G2`, `G3`, `G10`, `G11`) or a `full` declaration missing `G1`, `G10` or
`G11` emits `BAS_REPORTING_METHOD_CONFLICT`, and a `lodged` copy emits
`BAS_SUBMISSION_STAGE_CONFLICT`.

A `READY` status means no configured control tripped, and only the controls that
ran can trip. Every optional slot with no usable input is therefore listed under
'Controls not run' in the pack JSON and the summary, and counted in the summary's
scope block. An otherwise compliant pack can still reach `READY` without
`prior_findings.csv`, with the repeat-finding control not run, which is a
different claim from `READY` with every control run. An optional file that exists
but holds no bytes is a finding
as well, because an empty file is not evidence; its digest is still recorded, so a
reviewer can see which bytes the finding is about.

`--require-control NAME` names a control this pack needs, so a script reading the
exit code cannot take `READY` for coverage it did not get. Repeat it for more than
one. `NAME` is a slot name, the name 'Controls not run' uses: `prior_findings` is
the one every profile can skip. A control counts as having run when its file was
in the pack, loaded and held at least one row. Each named control ends in one of 3
states:

| State | Meaning | Effect |
| --- | --- | --- |
| `ran` | The file loaded. Anything wrong with it is in its own findings. | None. |
| `skipped` | No file was supplied, or the `--profile` has no such slot. | `NOT_READY` finding, `REQUIRED_CONTROL_SKIPPED`, exit `2`. |
| `failed` | The file is empty, or holds a header and no rows. | `NOT_READY` finding, `REQUIRED_CONTROL_FAILED`, exit `2`. |

A file that cannot be loaded stops the gate before any pack is written, with exit
`1`. The gate's 3 statuses are unchanged, and an unmet requirement can never give
`READY` or exit `0`. A name that is no profile's slot is exit `1` with no pack,
because a mistyped requirement would otherwise require nothing. A header-only
`open_items.csv` or `prior_findings.csv` still gives `READY` when its control is not
required, with `prior_findings` under 'Controls not run'; requiring the control is what
asks for rows. The command prints each
state. The pack records them under `required_controls` as `name` and `state` pairs,
sorted and without repeats, and in the summary's scope block. `view` refuses a pack
whose states disagree with its findings, or that names a control twice or names none
it should. A build older than this option refuses a flagged pack, because
`required_controls` is a member it does not know. `compare` reports a change under
`scope_changes`. A run without the flag prints and writes none of this.

Filenames inside the pack directory are fixed. Header-only CSV schemas live under `schemas/`, together with the JSON Schema for `self_review.json`.

### Self-review

`self_review.json` is part of the pack, not a courtesy. Exact keys, exact assertion names, JSON booleans only:

```json
{
  "preparer_initials": "AB",
  "prepared_on": "2026-04-10",
  "engagement_type": "bas",
  "period_end": "2026-03-31",
  "bank_accounts": ["100"],
  "reporting_method": "simpler",
  "submission_stage": "draft",
  "assertions": {
    "pack_complete": true,
    "tie_outs_done": true,
    "open_items_listed": true,
    "variances_explained": true,
    "self_reviewed": true
  }
}
```

`engagement_type` must match `--profile`. `prepared_on` must not be earlier than `period_end`. Any assertion that is not `true` is `NOT_READY`. The assertions are necessary, not sufficient: a preparer who ticks `pack_complete` whilst the GST control file is missing still gets `MISSING_ARTEFACT`. The gate does not test `variances_explained`: `READY` rests on the preparer's statement, so a later close review can still return `REVIEW` on the same trial balance. The JSON Schema is [schemas/self_review.json](schemas/self_review.json).

A `bas` or `ias` self-review may also declare the first day of its period, such as `"period_start": "2026-01-01"`. A GST or PAYG withholding control posting dated before it is then `NOT_READY` with `PERIOD_ORDER`, which is what stops an earlier quarter's file. It must be an ISO date not later than `period_end`. The other profiles read no period start and refuse the key.

A self-review may also hold these additional keys:

- `items`: optional questions answered against the figures. Each is `{"name": ..., "answer": true or false, "covers": [...]}`, where `covers` lists activity-statement labels or trial-balance `AccountCode`s or `AccountID`s, with an optional `requires_artefact` naming a pack file. A `false` answer with a non-zero figure on a covered code, a `true` answer with none, or a `true` answer whose artefact is missing or empty is `NOT_READY` with `SELF_REVIEW_CONTRADICTION`.
- `schedules`: optional list holding any of `fixed_assets`, `depreciation`, `loans`, `inventory` and `prepayments`. Each needs its file in the pack (`fixed_asset_register.csv`, `depreciation_schedule.csv`, `loan_schedule.csv`, `stock_valuation.csv`, `prepayments_schedule.csv`), or it is `MISSING_ARTEFACT` or `EMPTY_ARTEFACT`.
- `bank_accounts` (required for `bas`, `month_end` and `year_end`) and `bank_evidence_searched` (optional): see the bank reconciliation above. An `ias` self-review refuses both.
- `reporting_method` (`simpler` or `full`) and `submission_stage` (`draft` or `lodged`): required on `bas` packs (refused on `ias`, `month_end` and `year_end`). Missing declarations raise `BAS_METADATA_MISSING`, labels conflicting with the declared method raise `BAS_REPORTING_METHOD_CONFLICT`, and `lodged` raises `BAS_SUBMISSION_STAGE_CONFLICT`.

Every regular file at the top of the pack directory must be cited by a profile slot, a tie-out `SourceFile`, an item's `requires_artefact`, a schedule or the review note; any other file is `UNREFERENCED_EVIDENCE`. A schedule named twice is checked once, and a symlink to a file is inspected as the file. Subdirectories, such as document bundles, are not inspected, and `requires_artefact` names a top-level file. A `.pdf` without a `%PDF-` header or a `%%EOF` trailer, or a `.xlsx` without a workbook and at least one worksheet, is `DAMAGED_ARTEFACT`. These findings are `NOT_READY` and carry evidence entries (`file`, `sha256`, `locator`) in the pack JSON, an `Evidence` column in the summary (file, locator and digest) and an `evidence_file` column in `findings.csv`, and `view` refuses a pack whose 3 files disagree on them. Each `file` is relative to the reviewed pack directory. Names with spaces, parentheses and brackets, such as `Bank statement (June).pdf`, are accepted. The gate, `requires_artefact`, `view`, `queue` and `compare` share one rule: they refuse a backslash, `<` or `>`, a control or formatting character, leading or trailing whitespace (`requires_artefact` is trimmed first), an absolute path, a URI scheme or drive prefix (any colon in a top-level name), and an empty, `.` or `..` segment. An unreferenced, `.pdf` or `.xlsx` pack file whose name breaks that rule stops the review with an error naming it.

### Open items

```text
ItemID,Severity,Owner,DueDate,Status,Description,Resolution
```

`Severity` is `BLOCKING`, `EXPLAIN` or `TRIVIAL`. `Status` is `OPEN` or `CLEARED`. A `BLOCKING` item that is still `OPEN` with no resolution blocks the gate. A `CLEARED` item with no resolution text also fails: cleared means someone wrote down what happened.

### Trial balance

The 10-column canonical CSV from [xero-trial-balance-export](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/xero-trial-balance-export):

```text
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
```

One tenant, one report date, unique `Tenant`+`AccountID`. Movement debit must equal movement credit, and YTD debit must equal YTD credit, or the pack is `BLOCKED`.

The pack may also carry the exporter's manifest for that file, `trial_balance.csv.manifest.json` (the exporter writes `<out>.manifest.json`, so export to `trial_balance.csv` or rename both). The 10 columns state no currency or GST basis; the manifest does, and the gate then checks it:

- its `export.sha256` must be the trial balance's SHA-256, or the pack is `BLOCKED` with `TB_MANIFEST_MISMATCH`
- `organisation.base_currency` other than `AUD` is `BLOCKED` with `TB_CURRENCY`
- a manifest without `organisation.base_currency`, or without a `gst_basis` among Xero's `SalesTaxBasis` values, is `NOT_READY` with `TB_MANIFEST_STALE`. A manifest written before the exporter read Xero's organisation settings has neither: re-run `xero-tb-auth` to grant `accounting.settings.read`, then re-export
- a file that is not JSON, or not an `xero-source-manifest.v1` from `xero-trial-balance-export` with an `export.sha256`, is malformed input (exit `1`)

Without the manifest the gate cannot see the currency, so a pack without one is checked as before and lists no extra control as not run.

### BAS tie-out

If both the activity statement and the GST control GL are present:

- labels `1A` and `1B` are required
- `1A - 1B` is compared with GST-control `sum(Credit) - sum(Debit)`
- a difference beyond `--tieout-tolerance` (default `$0.01`) is `NOT_READY`
- when `1A` and `1B` are both whole dollars, as the ATO requires on a lodged statement, any difference under `$1` also ties: the ATO drops the cents from each label, so the statement can sit up to 99 cents either side of the control movement. A statement whose labels carry cents gets no allowance

If the GST control file is present, its accounts also roll forward to the trial
balance:

- every `AccountID` in the GST control file must be in the trial balance
- those accounts' closing balance in the trial balance, `YTDCredit - YTDDebit`, is compared with the balance they carry in plus the file's `sum(Credit) - sum(Debit)` for the period; a difference beyond `--tieout-tolerance` is `NOT_READY`, with no 99-cent allowance, since all the figures are ledger amounts
- the balance carried in is the activity statement's optional `GST_OPENING` label: what the accounts carry in from before the period and still hold at `period_end`, which is the period-start balance less any settlement of it posted during the period, since the GST control file holds only the period's GST. It is signed like the closing balance, so a payable is positive and a refund owed is negative. Declare, for example, an earlier BAS still unpaid under a payment plan, or the cents left behind when whole-dollar 1A and 1B were paid. An earlier BAS paid during the period is not carried in: declare nothing for it. A malformed or repeated `GST_OPENING` is refused like any other activity-statement amount
- without `GST_OPENING` the balance carried in is taken as nil, and a break says so. With every earlier period's GST settled through the control accounts, they close at the period's movement
- the gate does not verify `GST_OPENING`, and a `READY` pack does not show it: the pack records only the activity statement's sha256. The reviewer checks the declared figure against the earlier BAS or the ATO account

A GST break names the likeliest cause it can see: a posting in the file that the
statement or trial balance lacks, or holds on the other side (half the
difference), or a difference in whole cents divisible by 9, which transposed
digits produce. A posting is named only when its direction explains the
difference, not merely its size. The hint is a starting point, not a diagnosis.

This is a cash-style control-account tie-out on the files you supply. It is not a lodgement, not a cash-versus-accruals bridge, and not a substitute for the `bas-preparation` skill.

### PAYG withholding and other labels

In `bas` and `ias`, whatever the pack supplies, the activity statement's own figures are checked against the ATO's instructions for the labels (read on 24 November 2026: [PAYG withholding](https://www.ato.gov.au/businesses-and-organisations/preparing-lodging-and-paying/business-activity-statements-bas/pay-as-you-go-payg-withholding), [wine equalisation tax](https://www.ato.gov.au/businesses-and-organisations/preparing-lodging-and-paying/business-activity-statements-bas/wine-equalisation-tax-wet), [fuel tax credits](https://www.ato.gov.au/businesses-and-organisations/preparing-lodging-and-paying/business-activity-statements-bas/fuel-tax-credits/how-to-complete-your-activity-statement-labels)). Each break is `NOT_READY` with `TIEOUT_BREAK`:

- `W1` to `W5`, `4`, `1C`, `1D`, `7C` and `7D` are never negative
- `W5`, where reported, is `W2 + W4 + W3`, a missing label counting as nil
- `4`, where reported with `W5`, equals `W5`
- `W2` is not more than `W1`, where `W1` is reported, since it is withheld from the payments shown there; a payer reporting through Single Touch Payroll leaves `W1` out
- under the PAYG instalment rate option, where `T1`, `T2` or `T3` is reported, `5A` is `T1` times the rate as a percentage, the varied rate at `T3` replacing `T2`, with the cents dropped as the ATO's worked example drops them (`20100` at `1.7` is `341.70`, reported as `341`); a statement missing `T1`, a rate or `5A` cannot be tied, and says so. `T7` or `T9` marks the instalment amount option, where `5A` is copied from the ATO's amount and is not tied ([PAYG instalments – how to complete your activity statement](https://www.ato.gov.au/forms-and-instructions/payg-instalments-how-to-complete-your-activity-statement), read on 30 November 2026)

With `paygw_control_gl.csv`, in the GST control file's columns (`Date,AccountID,AccountName,Debit,Credit,Description`) and holding the period's withholding postings to the PAYG withholding liability accounts:

- the withholding the statement reports, `W5`, or `W2 + W4 + W3` without it, is compared with the file's `sum(Credit) - sum(Debit)`; a difference beyond `--tieout-tolerance` is `NOT_READY`
- when those labels are whole dollars, as on a lodged statement, a statement lower than the ledger by under `$1` for each of `W2`, `W4` and `W3` it reports also ties, or under `$3` for `W5` reported alone: the ATO rounds each label's cents down. A statement higher than the ledger gets no allowance
- a statement with none of `W2`, `W3`, `W4` or `W5` cannot be tied, and says so. A large withholder reports `W1` only and leaves the file out
- the file's accounts must be in the trial balance, must not also be in the GST control file, and roll forward to the trial balance as the GST control accounts do, with the activity statement's optional `PAYGW_OPENING` declaring the balance carried in from before the period, signed and checked like `GST_OPENING`
- a posting dated after `period_end`, or before a declared `period_start`, is `NOT_READY` with `PERIOD_ORDER`

`W1` is reported, not tied: the gate reads no payroll register.

### Computed statement tie-out

The tie-out matrix records a `Status` the preparer asserts. With `fs_mapping.csv`
beside it, the gate also computes each `TIED` line's `StatementAmount` from the
current trial balance:

```text
StatementLine,AccountID,NormalBalance
```

- each row places one trial-balance `AccountID` on one `StatementLine` of the matrix. A line may take several accounts, and an account may sit on more than one line, such as a subtotal
- a `DEBIT` line is the sum of its accounts' `YTDDebit - YTDCredit`, and a `CREDIT` line the sum of `YTDCredit - YTDDebit`, so trade creditors with a credit balance show positive on a `CREDIT` line and a loss shows negative on a `CREDIT` profit line. Every row for one line must give the same `NormalBalance`
- a computed amount that differs from `StatementAmount` by more than `--tieout-tolerance` is `TIEOUT_BREAK`. There is no rounding allowance of its own: a statement presented in whole dollars needs a run tolerance that covers its rounding
- a `TIED` line no row maps is `TIEOUT_UNSUPPORTED`. A row naming an account the trial balance does not hold or a line the matrix does not have, and a trial-balance account with a balance that no row maps, are `TIEOUT_BREAK`
- `EXCEPTION` and `UNSUPPORTED` lines keep their own findings and are not computed

Without the file the computed tie-out is listed under 'Controls not run', and a
`READY` year-end pack rests on the statuses the preparer asserted. Name it with
`--require-control fs_mapping` to make the computed tie-out a condition of
`READY`. The figures come from the matrix: the gate reads no PDF or signed
statement.

## Human acknowledgement

Optional `--review-note` JSON:

```json
{
  "reviewer_initials": "RD",
  "reviewed_on": "2026-04-12",
  "comment": "Reviewed fabricated demo findings only; no client file was approved by this example."
}
```

`reviewed_on` must not be earlier than `period_end`. An acknowledgement is evidence of a human action only. It **never** changes `NOT_READY` or `BLOCKED` to `READY`.

## Viewing an existing pack

`review-ready view` is the read-only half of the gate: it loads a generated pack, proves the 3 files still agree with each other and prints the cover sheet. It never writes, renames or deletes anything, and it cannot change what the engine computed.

```bash
review-ready view --pack-dir ../../../review-ready-demo/bas-ready
```

Before displaying anything it fails closed on: a missing artefact; JSON that is not valid UTF-8, not valid JSON, or carries unknown, missing or duplicated top-level members; a threshold or nested source digest that no longer parses as the writer rendered it; any text or member name holding a control or formatting character, except a line break or tab in the reviewer's comment; a `readiness-summary.md` whose overall status, source-evidence digests or review-boundary statement disagree with the JSON (including a second, conflicting status line); and a `findings.csv` whose header, row count or any cell disagrees with the JSON findings, honouring the writer's formula-injection guard exactly. On success the sheet ends with the SHA-256 of each artefact's exact bytes, so the displayed evidence can itself be archived. Exit code is 0 when a pack was verified and shown, 1 when verification failed.

Packs `review-ready gate` writes record a `producer` block: the component, its version, the source commit or `unknown`, and pack contract `2`. The Scope section repeats it, and `view` refuses a pack whose block is malformed or disagrees with that line. A pack without the block (contract 1) still verifies.

Payload entries must be regular files with a single hard link. The viewer rejects
links, directories and special files before reading them. For a pack carrying
`.reviewready`, it also refuses unresolved publication and a revision change whilst
reading. Legacy packs without that directory retain schema and cross-file checks;
they have no publication revision witness.

The CLI observes its default SIGTERM at safe checkpoints between bounded writer
operations. Before commit, recovery restores previous payload bytes and absence
where possible. It does not preserve filesystem metadata. After commit, an error
identifies the pack as published. A retry can finish ordinary cleanup, but a
cleanup-state error requires review. A missing referenced transaction also refuses
the next writer, including failure after transaction removal but before clearing
its state reference.

If publication is unresolved or recovery evidence is retained, stop writers and
preserve the complete output directory, including `.reviewready`. Do not delete
control files or retry into that directory without investigating the error. To
regenerate from the same inputs whilst retaining evidence, choose a new output
directory. Process death is detected when its state remains unresolved; physical
power-loss durability is unverified.

## Listing many packs

`review-ready queue` verifies every pack you name, with the same checks as `view`, then lists them in one table: each pack's profile, period end, status, finding count, finding codes and the controls that did not run. It writes nothing.

```bash
review-ready queue --pack-dir outputs/varrock --pack-dir outputs/falador --pack-dir outputs/cedar-and-pine --summary
```

Repeat `--pack-dir` for each pack; the queue reads only those and does not look in neighbouring directories. `--status NOT_READY` shows only packs with that status. `--summary` adds counts across the displayed packs: how many are `READY`, `NOT_READY` and `BLOCKED` and which clients they are, how many packs and findings carry each finding code, and which clients did not run each control. A pack written before control coverage was recorded shows `not recorded` and is named in a note rather than counted.

A pack records no client name, so the queue labels each one by the name of the directory its path resolves to; a symbolic link shows its target's name. Name each output directory after its client; a misnamed directory shows under the wrong label. The full path and the SHA-256 of each verified file follow the table.

Every pack is verified before any filter runs. One pack that fails verification fails the whole command with exit `1` and prints no table, even when `--status` would have hidden it. Exit `0` means every pack verified and the list printed, whatever their statuses; it is not a readiness verdict.

## Comparing 2 runs of a pack

A pack sent back to the preparer is gated again. `review-ready compare` verifies both runs with the same checks as `view`, then prints JSON showing what moved between them: the overall status, each source file's digest, and each group of findings by code and slot. It writes nothing.

```bash
review-ready compare --previous-pack-dir outputs/bas-first-run --current-pack-dir outputs/bas-second-run
```

Each finding group is `NEW`, `RECURRING`, `CHANGED`, `NOT_RAISED` or `NOT_COMPARABLE`. `NOT_RAISED` means absent from the later run, not resolved. A changed tolerance or control coverage is listed under `scope_changes`, and a finding absent after a tolerance change, from a slot the later run did not check, from a later run with a missing or empty file, or from a later pack that states no control coverage, is `NOT_COMPARABLE`. So is a finding on the exception ledger when the later pack lists no `exception_ledger` source. Tolerances compare by value, so `0.01` and `0.010` are the same setting. Exit `0` means both packs verified and the comparison printed; it is not a readiness verdict. A pack that fails verification, or 2 packs for different engagement types or periods, exit `1`. Packs carry no wall-clock time, so the reviewer records who made each change and why.

The comparison records changes to the supplied documents as `document_coverage`
under `scope_changes`. It matches original files by their hashes and retains
duplicate counts. Reordering documents, correcting intake metadata or recording a
human review preserves that coverage. A finding absent after its document is
removed becomes `NOT_COMPARABLE`; duplicate copies match in their original order.
Findings still group by code and slot, so reordering can move a finding between
groups. The source rows show the changed file hashes in each slot.
Each recorded document slot must identify exactly one original file. Missing or
duplicate original-file evidence prevents comparison and exits `1`.
Document filenames establish the slots even when evidence labels change. A
numbered document label that contradicts its filename also prevents comparison.

## Design

- Decimal arithmetic preserves money values and uses a 28-digit, half-even context for control calculations. The gate refuses trial-balance totals or BAS tie-out amounts that would round.
- Schema, duplicate-key, date and numeric gates fail closed: a malformed file is exit `1` and writes no pack.
- Missing or empty required artefacts are findings, not crashes, so the cover sheet can tell the preparer what to send back.
- Source SHA-256 digests travel with the pack. Each digest is taken from the same immutable byte snapshot the loader parsed.
- Spreadsheet-facing finding text whose first non-whitespace character is `=`, `+`, `-` or `@` is prefixed with an apostrophe.
- The 3 payloads are staged before replacement under exclusive writer admission. The supported viewer refuses an unresolved publication; failed restoration retains its backups for review.
- No wall-clock timestamps in the pack.

## Data boundary

- Use a separate, access-controlled working directory for client source files and outputs.
- A generated pack cannot be written into a version-control checkout. The writer walks up from the resolved `--output` directory and refuses if any level holds `.git`, `.hg`, `.svn` or `.bzr`, before it creates anything; a `.git` file counts as well as a directory. A level it cannot examine is refused.
- Keep this checkout limited to fabricated fixtures. Its `.gitignore` blocks CSVs outside `examples/`, `schemas/` and `evaluation/missing_evidence/packs/`, and blocks all 3 generated pack files by name. That stays as a second line: it catches a pack copied in by hand, which no guard on the writer can see.

## Related

- [Monthly Close Controls](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/monthly-close-control-plane) - exception pack once a trial balance is allowed onto the review desk
- [Xero Ledger Review Gate](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/elizabeth-anne-alexander) - zero-network variance boundary for AI-assisted TB review
- [australian-accounting-skills](https://github.com/ryanduguid/australian-accounting-skills) - `workpaper-tie-out` and `bas-preparation` workflows this gate enforces mechanically
- [DrDebits](https://github.com/ryanduguid/DrDebits) - APES 110 / TPB guardrails for any LLM sitting *after* a READY pack

## Development

Use Rust stable and the committed Cargo lockfile:

```bash
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo build --locked --release
```

The test suite covers schema gates, fabricated packs for all 4 engagement profiles, empty and incomplete artefacts, GST, GST roll-forward, PAYG withholding, bank-rec and computed statement breaks, unsupported tie-outs, acknowledgement parsing, deterministic pack generation, fail-closed pack viewing and the command-line exit contract.

CI runs Cargo format, lint and tests on Linux and Windows, builds the release
binary and exercises it from an empty directory. The feature-gated differential
tool compares fabricated cases with Python source frozen at commit
`8061079d0b4206d064c54751aa047af8588fa265`; Python is needed only for that oracle.
CodeQL analyses the Rust implementation.
See [CONTRIBUTING.md](CONTRIBUTING.md) for verification and data handling.

### Deliberate major-version differences

- Help, usage and JSON syntax diagnostics have native wording. Exit codes retain their command meaning.
- `review-ready --version` prints the native package version for producer identity checks.
- JSON nesting is bounded at 1,000 containers. Decimal rendering refuses an output above its 1 GiB resource ceiling.
- SIGTERM recovery is supported on Unix. Windows process termination and SIGINT can stop the process abruptly; retained publication state prevents a mixed pack from being accepted. Preserve the complete directory and investigate before retrying.
- Publication control state is decoded as UTF-8, including an optional BOM. Its writer emits UTF-8; alternate UTF-16 or UTF-32 control files are refused.
- A `bas` pack's GST control accounts must be in the trial balance and roll forward to it, and a GST break carries a difference hint. The baseline tied only 1A less 1B to the control file. This control is covered by native Rust tests (`src/engine.rs` and `tests/native_cli.rs`), not the Python differential.
- A `bas` self-review may declare `period_start`, and a GST control posting dated before it is a finding. The baseline refuses the key. The differential's self-reviews do not declare it, so it compares them unchanged.
- Every `bas`, `month_end` and `year_end` example self-review lists `bank_accounts`, which the baseline refuses, and a pack without `bank_accounts` fails `BANK_REC_UNVERIFIED` here, so the differential compares no pack evaluation (`review_pack` or runtime `gate` CLI), only pack viewing and comparison (`view` and `compare`), loaders, parsers and help/refusal CLI cases. A `year_end` pack also lists `bank_rec` and `fs_mapping` under 'Controls not run' when their files are absent, runs the bank reconciliation when `bank_rec.csv` is present, and computes `TIED` lines from the trial balance when `fs_mapping.csv` is present.
- The self-review keys `items`, `schedules`, `bank_accounts`, `bank_evidence_searched`, `reporting_method` and `submission_stage`, the `bank_rec.csv` columns `AsAtDate` and `Status`, and the findings `SELF_REVIEW_CONTRADICTION`, `BANK_REC_UNVERIFIED`, `BAS_METADATA_MISSING`, `BAS_REPORTING_METHOD_CONFLICT`, `BAS_SUBMISSION_STAGE_CONFLICT`, `UNREFERENCED_EVIDENCE` and `DAMAGED_ARTEFACT` are native only. The baseline refuses the keys and columns. A finding with evidence adds an `evidence` member to the pack JSON, an `Evidence` column to the summary and an `evidence_file` column to `findings.csv`; a pack whose findings carry none keeps the baseline's shape. The differential's loader cases use none of these; saved packs from `bas` examples include `bank_rec` in `source_sha256`, which `view` and `compare` accept unchanged.
- The `ias` profile is native only. The probe takes `ias` out of the command line's list of profile choices and out of the lists of profiles in refusals before comparing their text, and no case reviews an `ias` pack.
- A `bas` pack lists `bank_rec` and `paygw_control_gl` under 'Controls not run' when their files are absent, and runs the bank reconciliation and the PAYG withholding tie-out when they are present. The baseline has no such slots.
- `queue` is new: the baseline has no command that lists several packs.
- A bank reconciliation's `GLBalance` is tied to the trial balance, and an account the trial balance does not hold is a finding. The baseline compared it only with `StatementBalance`. Native Rust tests (`src/engine.rs` and `src/engine/controls/tests.rs`) cover these tie-outs, since the differential compares no pack evaluation.

## Licence

Ryan Duguid's code is licensed under [AGPL-3.0-or-later](LICENSE) with [section 7(b) attribution terms](NOTICE). Keep the copyright notices in [NOTICE](NOTICE) when you redistribute or adapt it.

Versions released before this change keep the licences they were released with, including any future grants under those terms.

<sub>Not tax, financial, audit or legal advice. Boundary statement: [DISCLAIMER.md](DISCLAIMER.md).</sub>
