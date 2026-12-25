# Monthly Close Controls

```
+----------------------------------------------------------------------+
|                        Monthly Close Controls                        |
+----------------------------------------------------------------------+
|           Deterministic close controls for trial balances            |
+----------------------------------+-----------------------------------+
| DR  what it gives you            | CR  what it needs                 |
+----------------------------------+-----------------------------------+
| close summary with exceptions    | current and prior TB CSV          |
| exceptions CSV for review        | an account mapping CSV            |
| PASS REVIEW BLOCKED states       | -                                 |
+----------------------------------+-----------------------------------+
```

<div align="center">

[![tests](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/ci.yml)<br>
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/License-AGPL--3.0--or--later-66023C?labelColor=000000&style=flat)](LICENSE)

</div>

The maintained source is under
[`packages/monthly-close-control-plane`](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/monthly-close-control-plane)
in the Accounting Review Pipeline. The `monthly-close-control-plane`
distribution and `close-control` command remain compatibility identifiers.

`close-control` is a standalone Rust binary. Install from this directory with
`cargo install --locked --path .`, run the verified user-local installer from a
checkout ([`install.sh`](install.sh) on Linux and macOS,
[`install.ps1`](install.ps1) on Windows, passing `--verify-attestation` or
`-VerifyAttestation` for GitHub provenance verification alongside `SHA256SUMS`
integrity; direct pinned-tag script downloads apply from the next release tag
that ships them), or download the Linux, macOS or Windows (x86_64 or arm64)
executable from its `monthly-close-control-plane/v<version>` GitHub Release and
verify it as [RELEASING.md](RELEASING.md#verify-a-release) describes.

A small, **review-first** monthly-close control pack for a validated trial-balance export. You point it at a current and a prior trial balance and it hands you an exception pack for close review:

- `close-summary.md` answers 'what needs my attention this close?': a concise, deterministic review pack with an overall status, the thresholds used, source evidence and an exception table a reviewer reads top to bottom.
- `exceptions.csv` answers 'which accounts, by how much, and why?': filterable exception detail for Excel or Power BI, one row per exception with values, differences, thresholds, and a suggested reviewer action.
- `client-queries.csv` answers 'what do I have to ask the client?': the exceptions only a client can settle, turned into a question and the evidence that would answer it, with the ones the firm resolves itself left out.
- `close-review-pack.json` answers 'what exactly did this run look at?': structured evidence, thresholds, source hashes and any supplied review acknowledgement, for archiving or downstream tooling.

The pack raises each finding as an explicit exception; [Controls](#controls) says what each control detects and what it cannot see. Output has only `PASS`, `REVIEW` and `BLOCKED` states. A reviewer, not the tool, decides whether a close is acceptable.

It is intentionally narrow:

```text
Validated trial-balance export
            |
            v
Exact control gates and variance checks
            |
            v
Explicit exception queue
            |
            v
Human review and workpaper acknowledgement
```

It accepts the canonical CSV written by [xero-trial-balance-export](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/xero-trial-balance-export) (`xero-trial-balance-export`). Each file must contain exactly one tenant and one report date; current and prior files must name the same tenant, and the prior date must be earlier. It does **not** connect to Xero, store OAuth tokens, write journals, make payments, lodge BAS, lock a period, distribute a client report or claim that a close has been approved.

## Quick demo

From 1.1.0, a downloaded `close-control` executable runs the demo
without a checkout:

```bash
close-control demo --output ~/close-control-demo
```

It writes the fabricated files from `examples/` to `inputs/` and reviews them
into `pack/`, with the settings of the source command below, so `pack/` holds
the same 4 files byte for byte. It exits `2`, as that command does. The output
must be a new or empty directory outside any version-control checkout;
anything else is refused with exit `1` and nothing written. Version 1.0.0 does
not have this command: use the source command below.

The [reviewer quick start](docs/reviewer-quick-start.md) uses fabricated files and
shows how to retain and verify a saved pack.

Published controls: [compare successive verified close packs](docs/close-comparison.md)
and [reconcile ledger equity movements](docs/equity-reconciliation.md).
[Variance drivers](docs/variance-drivers.md) rank the transactions behind each
period variance in a verified pack.
The [evidence schedules](docs/evidence-schedules.md) reconcile expenses,
migration snapshots, inter-entity balances, and prepayments and accruals from
supplied canonical records, and roll prepayment, deferred revenue and accrual
accounts forward from opening to closing, tied to the ledger at both ends.
Version 1.0.0 includes comparison, equity reconciliation, evidence schedules,
variance drivers and the balance policy. The quick start builds the native command
from source; released executables are an alternative on Linux, macOS and Windows (x86_64 and arm64).
The [classification evidence check](docs/classification-evidence.md) compares
selected postings with supplied purpose and account assertions, preserving
original discrepancies after a recode.
[Journal-entry tests](docs/journal-entry-tests.md) (`close-control jet`) list
unbalanced, post-closing, period-end, undescribed, weekend, round-sum and
seldom-used-account journals in a general-ledger listing, with a Benford
first-digit test.
[Duplicate bills and payments](docs/duplicate-documents.md)
(`close-control duplicates`) lists repeated supplier references, same-amount
bills or payments days apart, and monthly supplier bills missing from the
period in a register of bills and payments.
[Fixed-asset register tie-out](docs/fixed-asset-register.md)
(`close-control fixed-assets`) ties a fixed-asset register's cost and
accumulated depreciation, less disposals, to the trial balance account by
account.
[Account and tax-code coding review](docs/coding-review.md)
(`close-control coding`) lists period lines coded to an account or tax code
that departs from the usual coding of the same contact or account before the
period.
[Close scorecard](docs/scorecard.md) (`close-control scorecard`) summarises one
client's jet, duplicates, coding, fixed-assets and schedule results by
category, with a score of the results at `PASS` as a percentage of those
supplied.
[Assistant access over MCP](docs/mcp-server.md) (`close-control mcp`) serves the
read-only commands to an assistant for the folder you name; each release from
1.7.1 also carries it as an MCP Bundle, and a manually dispatched workflow can
publish its `server.json` to the Official MCP Registry.
[Payroll reperformance](docs/payroll-reperformance.md) (`close-control payroll`)
reperforms PAYG withholding by the ATO's Schedule 1 formulas and the super
guarantee on a register's 2026-27 pay lines, and lists differences, shortfalls
and fund receipt dates worth review.
[Statement tie-out](docs/statement-tie-out.md) (`close-control statement`)
checks that each line of a bank statement carries the running balance
forward, that each page closes where its lines end, that each page opens
where the last one closed and, when given, that the statement opens and closes
at balances stated apart from it; a statement that ties can be written as a
Xero CSV bank statement.
[Drafted BAS workpaper](docs/bas-workpaper.md) (`close-control bas`) drafts
BAS labels G1, G2, G3, G10, G11, 1A and 1B from a ledger's tax codes, and W1
and W2 from a payroll register, with every total naming the rows behind it and
every row it could not place listed. It lodges nothing.
[Pre-posting journal review](docs/prepost-review.md) (`close-control prepost`)
flags draft journals before they are posted: unbalanced, outside the period,
duplicates of posted entries or other drafts, account pairs the ledger has
never posted, and the `jet` tests, each with a risk score and a suggested fix.
It posts nothing.
[Overdue against history](docs/overdue-alert.md) (`close-control overdue`)
lists open invoices overdue against the customer's own payment history, the
median and spread of how late it has paid, rather than a fixed ageing bucket.
`close-control rules list` prints each [control](#controls)'s id, when it
runs, what it checks and the source its rule rests on: the firm's own policy
or input, this tool's contract, or the ATO page a figure comes from.

The [portable workflow recipe](docs/utility-workflows.md) joins close packs,
forecasts, WIP and grant workpapers through each repository's locked environment.
The [monthly owner review](docs/monthly-owner-review.md) adds debtor evidence,
cash decisions and a separate installed-package check to the maintained examples.

The [architecture note](docs/architecture.md) sets out the control boundary and
the review-pack pipeline. For transaction-level clearing-account matching, see the
[3-month reconciliation example](docs/clearing-reconciliation.md).
The `reconcile` command suggests matches, records reviewed allocations and
carries outstanding items forward. It uses a separate mapped transaction
schema; a trial-balance export is insufficient.

The repository contains fabricated data only. Do not commit client trial balances, workpapers, exports or credentials.

`examples/` is the assault course: every move the tool has, run against
fabricated data, with nothing at stake. Learn the flags here before pointing
it at a real ledger.

```bash
cargo install --locked --path .

close-control review \
  --current examples/current_trial_balance.csv \
  --prior examples/prior_trial_balance.csv \
  --mapping examples/account_mapping.csv \
  --subledger examples/subledger_balances.csv \
  --absolute-threshold 10000 \
  --percentage-threshold 0.10 \
  --reconciliation-tolerance 0.01 \
  --review-note examples/review_note.json \
  --output ../../../close-control-demo
```

The demo exits `2` because its deliberately fabricated exceptions need human review. It writes the 4 pack files described above.

`--output` points outside this checkout, and it has to: the command refuses an
output directory inside a version-control checkout, exiting `1` without
creating anything. A review pack names a client's accounts, balances and
unexplained movements, and inside a checkout it is one `git add -A` away from a
history that every clone copies. A `.gitignore` entry is a convention the next
commit can waive, and it does nothing about the copy sitting in the working
tree meanwhile. A checkout is any directory at or above the output holding
`.git`, `.hg`, `.svn` or `.bzr` (a `.git` file counts, so a worktree or
submodule is a checkout too), because the harm is the pack going under
version control and every one of those copies a committed pack to each clone.
A directory inside the work tree named by `GIT_WORK_TREE` counts too, since
Git can hold its metadata elsewhere and leave a tracked tree carrying no
marker to find. A work tree selected some other way, by `--work-tree` on
another process's git invocation or by `core.worktree` in a repository this
command never opens, cannot be discovered from here: the check is a backstop
for the location you chose, not a proof that a directory is untracked.
An output the command cannot examine, such as one behind a symbolic-link loop
or an unreadable parent, is refused on the same grounds rather than assumed
safe. The library applies the same refusal, so a caller that bypasses the CLI
does not bypass it. The refusal applies to writing only: `close-control view`
still opens a pack wherever it already is.

Use exit code `0` only for an all-`PASS` pack, `2` for `REVIEW` or `BLOCKED`, and `1` for a malformed file, an invalid command configuration, an `--output` path inside a version-control checkout, or an `--output` path that cannot be written.

To run the check on a schedule in CI, copy [examples/github-actions-close-check.yml](examples/github-actions-close-check.yml) into `.github/workflows/`.
It runs against a repo-stored synthetic trial balance and fails the job when the pack is `BLOCKED`.

To run this pack against the co-located gateway's same-financial-year sample CSVs (not the Varrock June/July demo pair, which crosses the 1 July reset), see [examples/close-loop.md](examples/close-loop.md). That loop is local files only; it does not connect to Xero.

## Local close workbench

`close-control workbench` is a local façade over the same validation, control
engine and 4-file writer used by `close-control review`. It is useful when
the close process starts with 2 already-created canonical exports in an
access-controlled directory outside this repository:

```bash
close-control workbench \
  --current C:/close-data/current.csv \
  --prior C:/close-data/prior.csv \
  --mapping C:/close-data/account-mapping.csv \
  --subledger C:/close-data/subledger.csv \
  --output C:/close-data/review-pack
```

It writes exactly `close-summary.md`, `exceptions.csv`, `client-queries.csv`
and `close-review-pack.json`. Open or import `exceptions.csv` in Excel or Power
Query if useful, then investigate and document conclusions through your normal
workpaper process. The command never starts Excel, creates a workbook, calls
Xero, reads OAuth credentials or tokens, calls an AI service, posts anything
or copies the supplied sources. It records review evidence only; it does not
approve or close a period.

Keep inputs and output outside the checkout: repository fixtures remain
fabricated, and the existing `.gitignore` rules deliberately prevent ordinary
exports and generated packs becoming repository content.

## Viewing an existing pack

For several packs, use the [local review queue](docs/review-queue.md). It verifies
every explicitly supplied pack before filtering by report date, recorded state
and recorded reviewer, and retains omitted-control and missing-metadata disclosures.
`--summary` counts the displayed packs by state, by control with exceptions and by
control not run, labelling each client by the name of the directory its path resolves to.

`close-control view` is the read-only half of the workbench: it loads a
generated pack, proves the 4 files still agree with each other and prints
a review sheet. It never writes, renames or deletes anything, and it cannot
change what the engine computed.

Packs `close-control review` writes record a `producer` block: the component,
its version, the source commit or `unknown`, and pack contract `2`. The Scope
section repeats it, and `view` refuses a pack whose block is malformed or
disagrees with that line. A pack without the block (contract 1) still verifies.

```bash
close-control view --pack-dir C:/close-data/review-pack
```

Before displaying anything it fails closed on: a missing artefact; JSON that is
not valid UTF-8, not valid JSON, or carries unknown, missing or duplicated
top-level members; a threshold or source digest that no longer parses as the
writer rendered it; an acknowledgement whose members are not the writer's or
whose fixed effect statement differs from the writer's text (the sheet states
that effect itself, so the JSON member is compared, never displayed); any text
or member name holding a control or formatting character, except a line break or
tab in the reviewer's comment; an overall status that is not the one the pack's
exceptions give, even when both files state it; a
`close-summary.md` whose overall status, source-evidence
digests or review-boundary statement disagree with the JSON (including a second,
conflicting status line, or a missing client-query boundary statement); and an
`exceptions.csv` or `client-queries.csv` whose header, row count or any cell
disagrees with the JSON member it projects, honouring the writer's
formula-injection guard exactly; and a `calculation_evidence` block whose
members, required list, effect text, provenance digest, figures, relied-on
flags or per-entry digest disagree with the summary's own calculation-evidence
section. The summary row carries a SHA-256 of each entry's canonical JSON, so
every member of the entry is witnessed, the printed ones and the advisory notes
and rate tables alike, and editing any of them in the JSON alone is refused
rather than displayed. Removing the block and its section together is refused
too, because `source_sha256` still names the evidence file. A data row holding more or fewer cells than
the header declares fails closed as well: a surplus cell would otherwise sit
outside every named column, unguarded against formula prefixes and compared
with nothing.

The summary's client-query section is checked against the JSON register too,
not only for its boundary sentence: the count line, every `query_id` and every
question must agree. That file is what a preparer reads and copies a question
out of, so a question edited only there is the divergence worth catching. A
duplicated `query_id` fails closed for the same reason: one identifier against
2 questions leaves a firm unable to tell which one a client answered.

A pack written before the client-query register existed still opens. Its 3
files verify and display as before, and the sheet says the pack predates the
register rather than leaving a reviewer to wonder. A pack holding half a
register, the file without the JSON member or the member without the file, was
assembled from 2 runs or edited, and is refused rather than read as an older
one. On success the sheet ends with the SHA-256 of
each artefact's exact bytes, so the displayed evidence can itself be archived.
Exit code is 0 when a pack was verified and shown, 1 when verification failed.

### Rendering an internal or client copy

`close-control render` verifies a pack exactly as `view` does, then writes 2
files into a new directory outside version control: the Markdown for one
audience and a PDF whose text is that Markdown word for word, wrapped to the
page. The internal copy is `close-summary.md` and `close-summary.pdf`; the
client copy is `client-queries.md` and `client-queries.pdf`. A word longer
than a row is broken across rows, so every character is on the page.

```bash
close-control render --pack-dir C:/close-data/review-pack --audience client --output C:/close-data/client-copy
```

- `--audience internal` keeps every section of `close-summary.md`.
- `--audience client` builds a new document from the pack's client-facing
  fields: a `# Client queries (DRAFT)` or `(FINAL)` heading, the report dates
  compared and, for each drafted query, its tenant, account, difference,
  question and evidence requested. It copies no text from the summary, so the
  status line, thresholds, controls not run, source digests, the exception
  register, the acknowledgement, query ids, control names, the preparer's notes
  on the queries and the 30 June reset caveat never reach a client copy; the
  stamp alone tells a client whether the pack passed. A pack with no
  client-query register is refused.
- Every page is stamped `FINAL` only when no exception in the pack is `REVIEW`
  or `BLOCKED` (an unmet required control is a `REVIEW` exception), and
  `DRAFT` otherwise. A pack whose overall status is not the one its
  exceptions give, such as an exception list edited to read `PASS`, is
  refused. `FINAL` records that status; it does not approve a close.
- The PDF uses the built-in Courier font with WinAnsi encoding: Latin-1 plus
  the dashes, curly quotes, euro sign, ellipsis, bullet and the other
  characters it places at 0x80 to 0x9F. Text holding any other character, or a
  soft hyphen, is refused rather than shown wrongly. It records no date or
  random identifier: the same pack always gives the same bytes.
- It refuses a copy holding any text the review's credential redaction would
  still replace, apart from the redaction's own markers and 3 kinds of
  hexadecimal the review writes: the value of each member, at any depth of
  `close-review-pack.json`, whose key ends `sha256`, which must be 64
  lowercase hexadecimal digits; the top-level `producer.commit`, which must be
  40 (`unknown` is accepted and exempts nothing); and the digests the summary
  gives each calculation-evidence entry and the equity reconciliation, which
  the check recomputes. Each is exempt only as a whole word. A pack recording
  a value in any other form under those keys is refused; a member named
  `commit` anywhere else is ordinary text. A pack cannot prove its source or
  calculation digests or its commit, so a credential that is itself 64
  lowercase hexadecimal digits recorded under a key ending `sha256`, or 40
  recorded as `producer.commit`, is exempt wherever it stands alone. A pack
  written by a version without the redaction, which verifies all the same, is
  refused this way: run the review again with this version, then render its
  pack. Marker text in such a pack is no cover for a value typed straight
  after it, but text after a space or
  other punctuation is read as separate text, as the review's own text after a
  marker is: a value there that only its key name before the marker makes a
  credential is not caught. The review quotes marker text in its input, so
  this needs a pack written before the redaction from input that already held
  marker text.

Exit code is 0 when both files were written, 1 when verification or writing
failed; a failed run leaves no output directory.

## Mapping compatibility policy

The published package accepts optional `--mapping-policy` on `review` and
`workbench`. It requires `--mapping` and accepts a local UTF-8 CSV with exactly
`Section,ReviewGroup` columns, in either order. Each row permits one source
section for one review group. A group may allow several sections. Blank fields,
duplicate pairs, an empty policy and malformed rows fail with exit code 1.

For example, `Assets,Receivables` allows accounts whose source `Section` is
`Assets` to use the supplied `ReviewGroup` of `Receivables`. Matching trims outer
whitespace and preserves case. The policy contains the firm's explicit choices;
the tool does not infer allowed pairs from account names or balances.

An incompatible mapped account, or a mapped group with no policy entry, raises
a `REVIEW` exception under `mapping_compatibility`. The exception records the
original section and group and the permitted sections. It leaves the account
and mapping unchanged. Unmapped accounts remain covered by `account_mapping`.
The policy applies to current-period accounts and is reviewed by the firm, so
these exceptions do not draft client questions.

Add `--mapping-policy examples/mapping_policy.csv` to the quick demo to use the
fabricated policy that matches `examples/account_mapping.csv`. Keep real policy
files outside the checkout. The pack's `source_sha256.mapping_policy` records
the exact bytes read by the control. Runs without this option retain their
existing behaviour.

## Balance policy

The native command accepts optional `--balance-policy` on `review` and
`workbench`. It accepts a local UTF-8 CSV with exactly
`AccountID,ExpectedBalance,ExpectMovement` columns. `ExpectedBalance` is
`debit`, `credit`, `nil` or `any`; `ExpectMovement` is `yes` or `no`. Blank
fields, other values, a repeated `AccountID`, an empty policy, a value holding
a quote character and malformed rows fail with exit code 1. Quote an
`AccountID` that contains a comma.

Each listed account is compared with the current trial balance, and each of
these raises a `REVIEW` exception under `balance_policy`:

- a `YTDDebit - YTDCredit` balance on the other side from a declared `debit` or
  `credit` (an overdrawn bank account, a debit balance in creditors);
- any balance in an account declared `nil` (suspense, clearing, rounding);
- no movement in the current period (`Debit` and `Credit` both nil) for an
  account declared `ExpectMovement` `yes`, such as accruals, payroll
  liabilities or GST. Xero leaves an account with no balance and no movement
  out of the trial balance, so an absent account counts as nil with no movement.

The policy is the firm's explicit list; the tool infers nothing from `Section`
or account names. Declare a contra account, such as accumulated depreciation,
with the side it really carries. Accounts the policy does not list are not
checked. The exceptions are the firm's to trace, so they draft no client
questions.

Add `--balance-policy examples/balance_policy.csv` to the quick demo to use the
fabricated policy; it raises one exception, for a payroll liability `210` that
has no movement. Keep real policy files outside the checkout. The pack's
`source_sha256.balance_policy` records the exact bytes read, and a run without
the option lists `balance_policy` under `controls_not_run`.

## GST reasonableness

The native command accepts optional `--gst-mapping` on `review` and
`workbench`: a local UTF-8 CSV with exactly `AccountID,GSTClass` columns that
classes each account for GST. Blank fields, a class not listed below, a
repeated `AccountID`, a mapping with no `gst` account, and a mapping that mixes
`gst` with `gst_collected` or `gst_paid` or has only one of those 2 fail with
exit code 1.
The mapping needs a settlements declaration beside it, described below.

| `GSTClass` | Use it for | Counted as |
| --- | --- | --- |
| `taxable_sales` | Taxable sales, recorded GST-exclusive | Credits less debits; 1/10 is the GST expected to be collected |
| `creditable_purchases` | Purchases, expenses and assets whose GST is claimed, recorded GST-exclusive | Debits less credits; 1/10 is the GST expected to be paid |
| `non_creditable` | Purchases whose GST cannot be claimed, such as the private-use part of a purchase, recorded with any GST they bore | Left out: no GST paid is expected |
| `gst_free` | GST-free sales or purchases, such as exports or most basic food | Left out |
| `input_taxed` | Input-taxed sales or purchases, such as interest or residential rent | Left out |
| `bas_excluded` | Movements outside GST: bank, receivables, payables, wages, superannuation, depreciation, loans and equity | Left out |
| `mixed` | An account that holds taxable and other amounts together | Stops the control when it moves |
| `gst` | Each account that records GST, whether one account holds GST collected and paid or each has its own | Credits less debits: the net GST recorded |
| `gst_collected` | Instead of `gst`: each account that records only GST collected | Credits less debits, compared with 1/10 of taxable sales and counted in the net GST |
| `gst_paid` | Instead of `gst`: each account that records only GST paid | Debits less credits, compared with 1/10 of creditable purchases and taken from the net GST |

For the current period's `Debit` and `Credit` movement, the control expects net
GST payable of 1/10 of taxable sales less 1/10 of creditable purchases, and
compares it with the net movement of the `gst` accounts, with the declared
settlements added back. A `gst` account absent from the trial balance counts as
no movement, as it does for the balance policy. Amounts are net GST payable, so
a negative amount is a net refund. When the difference is more than the
tolerance, the pack raises one `REVIEW`
exception under `gst_reasonableness` with the recorded figure as
`current_value`, the expected figure as `prior_value`, their `difference` and
the tolerance applied as `threshold`; its reason gives the sales, purchases and
GST behind both figures. The exception changes no figure, posts nothing and
blocks nothing, and the firm traces it, so it drafts no client question.

The net figure cannot see equal shortfalls on both sides: GST collected 100.00
short and GST paid 100.00 short still net to the expected amount. Where the
ledger keeps GST collected and GST paid in separate accounts, class them
`gst_collected` and `gst_paid` instead of `gst`. The control then also compares
GST collected with 1/10 of taxable sales and GST paid with 1/10 of creditable
purchases, each with a tolerance of the absolute amount plus the percentage of
that side's expected GST, and raises a separate `REVIEW` exception for each side
beyond it, with the same fields as the net one. Where one account holds both
sides, the trial balance holds only its net movement, and the net comparison is
all the control can make.

Every account that moved in the period must be classed. When one is not, or
one classed `mixed` moved, the mapping cannot tell taxable amounts from
GST-free, input-taxed or excluded ones, so the control does not compare
anything. It raises a `REVIEW` exception naming those accounts and saying the
control did not run, and the pack names `gst_reasonableness` under
`controls_not_run`, so a close in that state never reads as a pass. A run
without `--gst-mapping` leaves the control out of `controls_not_run` and is
unchanged from one made before the control existed.

A BAS payment, refund or clearing journal moves a `gst` account with no sale or
purchase behind it, and no class can separate it from other entries in the
same account. So `--gst-settlements` is required with `--gst-mapping`: a local
UTF-8 CSV with exactly `Reference,Amount` columns and one row for each
settlement posted to the `gst` accounts in the period. `Reference` names its
source, such as the BAS or the ATO account transaction, and must be unique.
`Amount` is the settlement's net debit to the `gst` accounts: a payment to the
ATO, or a journal that clears GST payable into another account, is positive,
and a refund received, or a journal that clears GST refundable, is negative. A
file holding only the header declares that there were none. The control adds
the declared total back to the `gst` movement before comparing. With the
mapping and no declaration, or a declaration that does not exist, cannot be
read or is malformed (a blank or repeated `Reference`, an `Amount` that is not
a number, or other columns), the control does not run: its `REVIEW` exception
gives the reason, and the pack names `gst_reasonableness` under
`controls_not_run`. A declaration without a mapping fails with exit code 1.

With a mapping that classes `gst_collected` and `gst_paid`, the declaration has
exactly `Reference,Amount,Side` columns, and `Side` is `collected` or `paid`:
the side whose accounts the settlement was posted to. A clearing journal that
debits GST collected 1000.00 and credits GST paid 400.00 is 2 rows, 1000.00
`collected` and -400.00 `paid`, each with its own `Reference`. A declaration
that lists settlements without `Side` for a split mapping, or with `Side` for a
`gst` mapping, or a `Side` other than those 2 stops the control in the same
way. A header alone, in either shape, declares no settlements for either
mapping.

The control relies on the declaration and cannot verify it from trial-balance
movements, which do not tell a settlement from other GST postings. A
settlement left out shows as a difference, but a declared settlement that did
not happen, or a header-only file over a real payment, can hide one. Check each
row against the BAS and the ATO account; a finding's reason restates the
movement and the declared total behind the recorded figure.

The expectation rests on these ATO pages, checked on 4 November 2026: GST is
[10% on most goods and services](https://www.ato.gov.au/businesses-and-organisations/gst-excise-and-indirect-taxes/gst/how-gst-works),
so 1/10 of a GST-exclusive price;
[GST-free sales](https://www.ato.gov.au/businesses-and-organisations/gst-excise-and-indirect-taxes/gst/when-to-charge-gst-and-when-not-to/gst-free-sales)
carry no GST, though GST on purchases used to make them can still be claimed;
[input-taxed sales](https://www.ato.gov.au/businesses-and-organisations/gst-excise-and-indirect-taxes/gst/when-to-charge-gst-and-when-not-to/input-taxed-sales),
mainly financial supplies and residential premises, carry no GST and their
inputs carry no credit;
[a GST credit](https://www.ato.gov.au/businesses-and-organisations/gst-excise-and-indirect-taxes/gst/claiming-gst-credits/when-you-can-claim-a-gst-credit)
needs a business purpose unrelated to input-taxed sales, a price that included
GST and, above $82.50, a tax invoice, and the private-use part of a purchase
carries none; and a
[partly taxable sale](https://www.ato.gov.au/businesses-and-organisations/gst-excise-and-indirect-taxes/gst/when-to-charge-gst-and-when-not-to/taxable-sales)
bears GST on its taxable part only. The mapping records the firm's treatment;
the tool infers nothing from `Section`, names or tax codes, and it computes no
BAS figure.

The default tolerance is $1.00 plus 1% of the GST expected on sales and
purchases (`--gst-absolute-tolerance 1.00`, `--gst-percentage-tolerance 0.01`).
It is a configurable review heuristic, not a rounding bound: a difference
beyond it asks for review and is not by itself an error. Its basis is cent
rounding. The ATO's
[tax invoice rules](https://www.ato.gov.au/businesses-and-organisations/gst-excise-and-indirect-taxes/gst/tax-invoices)
round GST to the nearest cent, per invoice or per taxable sale, so each one's
GST can sit up to half a cent from an exact tenth. Half a cent is 1% of the 50
cents of GST on a $5.00 GST-exclusive sale, so the percentage absorbs rounding
on lines of $5.00 or more, and the $1.00 absorbs it on up to 200 smaller ones.
More small lines can exceed it on rounding alone: 300 sales of $0.06, each
bearing $0.01 of rounded GST, record $3.00 against $1.80 expected, and the
$1.20 difference is beyond the $1.018 allowed, so the pack raises it for
review. The control does not see an error within the tolerance. Where lines
are $50.00 or more, `--gst-percentage-tolerance 0.001` gives the same rounding
cover and cuts the percentage component tenfold, but the $1.00 floor stays:
with $100.00 of GST expected on sales and purchases, the tolerance falls from
$2.00 to $1.10, not to $0.20. Both options take the same validation as the
other thresholds, and the percentage is a fraction from 0 to 1.

The comparison assumes sales and purchase accounts hold GST-exclusive amounts
with the GST in the `gst` accounts; an account holding GST-inclusive amounts
reads as GST under-recorded. The pack records the mapping's bytes as
`source_sha256.gst_mapping` and a readable declaration's as
`source_sha256.gst_settlements`, the 2 tolerances as
`thresholds.gst_absolute_tolerance` and `thresholds.gst_percentage_tolerance`,
and a `GST reasonableness review heuristic` line in the summary's scope that
says the settlements are as declared, all only when the mapping was used. Keep
real mapping and settlement files outside the checkout.

## Worked example

The [dormant-entity example](examples/dormant-entity/README.md) reviews 2
manual trial balances and a cash confirmation without a connected ledger.
It traces the $100 balances and shows how missing equity evidence keeps the
pack in review.

Running the quick-demo command above against the fabricated fixtures in `examples/` prints:

```text
close-control: REVIEW; 9 exception(s); 6 client query(ies) drafted
  json: /home/you/close-control-demo/close-review-pack.json
  summary: /home/you/close-control-demo/close-summary.md
  exceptions: /home/you/close-control-demo/exceptions.csv
  client_queries: /home/you/close-control-demo/client-queries.csv
```

The paths are absolute and have their symlinks resolved, whatever `--output`
was written as. The writer builds every destination from the directory the
checkout guard approved rather than from the argument, so what is printed is
where the pack actually went.

`close-summary.md` opens with the status, scope and source digests, then lists every exception (abridged here to 4 of the 9 rows):

```markdown
# Monthly Close Review Pack

**Overall status: REVIEW**

This pack is a review aid. It does not approve a close, post a journal, make a payment, lodge a return, or lock a period.

## Scope

- Current report date(s): 2026-07-31
- Prior report date(s): 2026-06-30
- Material variance thresholds: $10000.00 and 10.00%
- Reconciliation tolerance: $0.01
- Exceptions: 9 total; 0 blocked; 9 requiring review.

## Exceptions

| Status | Control | Tenant | Account | Difference | Reason |
| --- | --- | --- | --- | ---: | --- |
| REVIEW | account_mapping | Varrock Ventures Pty Ltd | 6000 / Operating Expenses | n/a | Current account has no supplied review-group mapping. |
| REVIEW | financial_year_reset | n/a | n/a | n/a | Current ReportDate 2026-07-31 and prior ReportDate 2026-06-30 fall in different Australian financial years (1 July to 30 June). YTD figures reset on 1 July, so this YTD-vs-YTD comparison crosses a year reset and the period_variance verdicts for profit-and-loss-style rows are not meaningful. |
| REVIEW | period_variance | Varrock Ventures Pty Ltd | 1000 / Operating Bank | 15000.00 | YTD net balance movement met or exceeded both configured materiality thresholds. |
| REVIEW | subledger_reconciliation | Varrock Ventures Pty Ltd | 2000 / Trade Creditors | -250.00 | Current trial-balance balance differs from the supplied subledger beyond tolerance. |
```

`exceptions.csv` carries the same exceptions with full numeric detail. The Operating Bank variance row (wrapped here for readability):

```csv
control,status,tenant,account_id,account_code,account_name,review_group,current_value,prior_value,difference,threshold,percentage_change,reason,reviewer_action
period_variance,REVIEW,Varrock Ventures Pty Ltd,100,1000,Operating Bank,Cash and cash equivalents,120000.00,105000.00,15000.00,10000.00,14.29%,
  YTD net balance movement met or exceeded both configured materiality thresholds.,
  "Investigate the driver, retain supporting evidence, and document the reviewer conclusion."
```

The reviewer reads this as: the Operating Bank YTD balance moved from $105,000.00 to $120,000.00, a $15,000.00 (14.29%) change that clears both the $10,000.00 absolute threshold and the 10% threshold, so a human must investigate the driver and document a conclusion.

`close-review-pack.json` records the same exception as structured evidence next to the thresholds and the source digests (abridged):

```json
{
  "exceptions": [
    {
      "account_code": "1000",
      "account_name": "Operating Bank",
      "review_group": "Cash and cash equivalents",
      "control": "period_variance",
      "current_value": "120000.00",
      "prior_value": "105000.00",
      "difference": "15000.00",
      "percentage_change": "14.29%",
      "threshold": "10000.00",
      "status": "REVIEW",
      "tenant": "Varrock Ventures Pty Ltd"
    }
  ],
  "overall_status": "REVIEW",
  "thresholds": {
    "absolute_variance": "10000.00",
    "percentage_variance": "10.00%",
    "reconciliation_tolerance": "0.01"
  }
}
```

## Controls

Every exception names the control that raised it. The first 7 controls run on
every review (with `ytd_rollforward` comparing figures when the prior file is
the previous month-end in the same Australian financial year, and naming itself under `controls_not_run`
otherwise); `reconciliation_coverage` runs only when `--require-control` names
it, and the others only when their input is supplied. A control that
ran and raised nothing has passed. One whose input was not supplied did not
run, and the pack names the optional controls it tracks under
`controls_not_run`. The pack takes the most severe status any control raised.
[`--require-control`](#requiring-a-control) turns a control that did not run
into an exception.

| Control | Detects | Cannot detect | Reviewer use |
| --- | --- | --- | --- |
| `trial_balance_integrity` | `BLOCKED` when the current or prior file's `Debit` and `Credit` totals, or its `YTDDebit` and `YTDCredit` totals, differ by any amount. | An error that leaves the totals equal, such as an amount posted to the wrong account: only totals are compared. | Correct or re-export the trial balance before relying on any other result. No client query. |
| `financial_year_reset` | `REVIEW` when the current and prior `ReportDate` fall in different Australian financial years (1 July to 30 June). | Which rows reset: without section rules it flags the whole comparison. | Set aside `period_variance` results for revenue and expense rows, or compare 2 dates in one financial year. No client query; every `period_variance` query carries a caveat. |
| `period_comparison` | `REVIEW` for an account, keyed by `Tenant` and `AccountID`, present in only one of the 2 periods. | That a missing and a new account are one account under a new `AccountID`, or why an account is absent: Xero leaves out an account with no balance and no movement. | Confirm the account was closed, reclassified or omitted intentionally, or confirm a new account's setup and mapping. Drafts a client query. |
| `period_variance` | `REVIEW` when an account's YTD net balance (`YTDDebit - YTDCredit`) moves by at least `--absolute-threshold` (default 1000) and by at least `--percentage-threshold` (default 0.10). A nil prior balance is tested on the absolute threshold alone. | A movement below either threshold, or offsetting entries that leave the YTD balance where it was: only YTD balances are compared. | Investigate the driver ([variance drivers](docs/variance-drivers.md) rank the transactions behind it), retain evidence and record a conclusion. Drafts a client query. |
| `monthly_movement` | `REVIEW` when an account present in both periods, in any `Section` except `Assets`, `Liabilities` and `Equity`, has a current monthly movement (`Debit - Credit`) that differs from the prior file's by at least `--absolute-threshold` (default 1000) and by at least `--percentage-threshold` (default 0.10). A nil prior movement is tested on the absolute threshold alone (`n/a (prior period zero)`), and an account that moved in the prior file by at least the absolute threshold and not at all this month is an exception. Each file's month runs to its own `ReportDate`, so a part month is compared as it stands. | Balance-sheet sections (`Assets`, `Liabilities`, `Equity`), a new or absent account (`period_comparison` covers those), a monthly shift below either threshold, or an account that was nil in the prior file and stayed nil this month. | Confirm that all postings for the month are complete and trace the movement to supporting documents. Drafts a client query. |
| `ytd_rollforward` | When the prior file is the previous month-end in the same Australian financial year: `REVIEW` for any account whose current `YTDDebit - YTDCredit` differs by any amount from prior `YTDDebit - YTDCredit` plus current `Debit - Credit` (zero tolerance). Otherwise: file-level `REVIEW` noting that the check did not run, with `ytd_rollforward` named under `controls_not_run`. | Offsetting backdated postings within the same account that leave net YTD unchanged, or backdated postings in a comparison it does not run on. | Check the general ledger for entries posted, changed or deleted on or before the prior report date, or compare with the previous month-end in the same financial year. Drafts a client query for account-level differences, not when the check did not run. |
| `account_metadata` | `REVIEW` when an account present in both periods has a changed `AccountCode`, `AccountName` or `Section`. | A changed `AccountID`, which `period_comparison` reports as one missing and one new account. | Confirm the chart-of-accounts change and its reporting impact were reviewed. Drafts a client query. |
| `account_mapping` | With `--mapping`: `REVIEW` for each current-period account with no row in the mapping file. A blank `ReviewGroup` is refused when the file loads. | Whether a mapped group suits the account (`mapping_compatibility` tests that), or an account in the prior period only. | Assign and review a reporting group before using a grouped pack. No client query. Named under `controls_not_run` when `--mapping` is absent. |
| `mapping_compatibility` | With `--mapping-policy`, which requires `--mapping`: `REVIEW` when a mapped current-period account's `Section` is not permitted for its `ReviewGroup`, or the group has no policy entry. | An unmapped account (`account_mapping` covers it), or a wrong group the policy permits for that section: it infers nothing from names or balances. | Compare the chart of accounts, mapping and policy, and retain evidence before changing either file; the exception reclassifies nothing. No client query. |
| `balance_policy` | With `--balance-policy`: `REVIEW` when a listed account's YTD balance sits on the other side from a declared `debit` or `credit`, an account declared `nil` carries a balance, or an account expecting movement has none this period. | An account the policy does not list; it infers nothing from `Section` or account names. | Trace the balance or the missing entries to the ledger; change the policy only if the account's expected behaviour changed. No client query. |
| `subledger_reconciliation` | With `--subledger`: `REVIEW` when a current YTD net balance differs from its `SubledgerBalance` by more than `--reconciliation-tolerance` (default 0.01), or a subledger row has no matching trial-balance account. | An account with no subledger row: only supplied rows are compared (`reconciliation_coverage` lists those). | Reconcile the difference to timing, mapping or source records and retain support. Drafts a client query for a difference, not for an unmatched row. |
| `gst_reasonableness` | With `--gst-mapping` and `--gst-settlements`: `REVIEW` when the period's net GST movement, with the declared BAS payments, refunds and clearing journals added back, differs from 1/10 of taxable sales less 1/10 of creditable purchases by more than `--gst-absolute-tolerance` (default 1.00) plus `--gst-percentage-tolerance` (default 0.01) of the GST expected on sales and purchases, a review heuristic rather than a rounding bound. With the GST accounts classed `gst_collected` and `gst_paid`, also `REVIEW` for each side whose GST differs from 1/10 of its taxable sales or creditable purchases by more than the absolute tolerance plus the percentage of that side's expected GST. `REVIEW`, with the control named under `controls_not_run`, when an account that moved has no GST class or is classed `mixed`, so the mapping cannot tell its taxable amounts from the rest, or when the settlements declaration is missing, unreadable or malformed: the control did not run. | A sale or purchase in the wrong class, such as GST charged on a GST-free sale in a taxable sales account; equal shortfalls on sales and purchases when one `gst` account holds both sides, since only the net is compared; a difference within the tolerance; and whether GST on imports, GST adjustments or the taxable part of a mixed supply is right, since the trial balance does not separate them from other GST; and whether the settlements declaration is true, since the control relies on it and cannot verify it from trial-balance movements. | Check the declared settlements against the BAS and the ATO account, then trace the rest to tax codes and postings ([GST reasonableness](#gst-reasonableness)). No client query. |
| `calculation_evidence` | With `--calculation-evidence` or `--require-calculation`: `BLOCKED` for an unreadable or self-inconsistent evidence file, including a computed figure with no manifest, or a producer finding; `REVIEW` for a missing required label, a recorded refusal or failure, a period that does not cover the report date or a figure whose evidence names no rate table ([checks](#what-is-checked-and-what-each-failure-earns)). | Whether the figure is right: this package has no calculator and never recomputes it. | Re-produce or supply the evidence, or remove a requirement deliberately; read a refusal as a result, never a nil amount. No client query. |
| `equity_reconciliation` | With `--equity-schedule`: `REVIEW` when a selected equity account's closing balance, or the selected accounts' aggregate, differs from opening plus scheduled movements by more than `--reconciliation-tolerance`; `BLOCKED` when the schedule's completeness, currency evidence, account continuity or source metadata do not hold. | An equity account the schedule does not select, or whether the declared currency is true: the declaration is a supplied assertion. It infers no profit figure from the ledger. | Reconcile the independent movement records and retained source evidence ([equity reconciliation](docs/equity-reconciliation.md)). Drafts a client query for an account-level difference. |
| `reconciliation_coverage` | With `--require-control reconciliation_coverage`: `REVIEW` for each current account with a closing balance (`YTDDebit - YTDCredit` not nil) that has no `--subledger` row and is not an equity account that `equity_reconciliation` computed, when its `Section` is `Assets`, `Liabilities` or `Equity`, or is none of those nor `Revenue` or `Expenses`, since whether such an account needs a reconciliation cannot be told. | Whether a supplied subledger balance or equity schedule is itself complete or right: any row counts as a tie, and its own control compares the figures. An account with a nil closing balance, which a reconciliation would tie to nil. | Reconcile each listed account and supply it as a subledger balance or an equity schedule, or retain why it needs none. No client query. |
| `contact_register` | With `--contacts`: `REVIEW` for each contact whose `ABN` is not 11 digits once whitespace is removed or fails the ABN check digits, for each valid ABN on more than one contact, and for each name on more than one contact once case and spacing are ignored. | Whether an ABN that passes the check digits is registered, current or the contact's own: nothing is looked up. A contact with a blank `ABN`, and duplicates whose names differ by more than case and spacing, such as `Pty Ltd` against `Pty. Limited`. | Confirm each ABN on the Australian Business Register's ABN Lookup, and merge contacts entered more than once in the ledger. No client query. |
| `required_control` | With `--require-control`: `REVIEW` for each named control that was skipped or failed. | Whether a control that ran was fed complete data: a subledger file with one row counts as run. | Supply the input the control needs, or remove the requirement deliberately. No client query. |

## Detection benchmark

`tests/benchmark.rs` seeds labelled conditions one at a time in a clean fabricated
close: a balanced July to August trial balance with a mapping, mapping policy,
balance policy, subledger, GST mapping and a declaration of no GST settlements, on which no control raises. A planted case sits inside
a control's contract, and the control must raise an exception naming the seeded
account, or the file for a file-level control. A blind-spot case comes from the
control's 'Cannot detect' cell in [Controls](#controls), and the control must stay
silent. Each case also names every other control it should raise; any other control
that raises counts as a false alarm, as does any control raised on the clean close.
'None planted' marks a control whose 'Cannot detect' cell describes what a raised
exception cannot tell the reviewer, not a condition that passes silently. The counts
measure these seeded cases only, not accuracy on real ledgers. `cargo test --test
benchmark` fails when a case raises a different set of controls, or when this table,
its header or its totals drift from the cases.

| Control | Planted cases detected | Blind-spot cases missed, as documented | False alarms |
| --- | --- | --- | --- |
| `trial_balance_integrity` | 2 of 2 | 1 of 1 | 0 |
| `financial_year_reset` | 1 of 1 | none planted | 0 |
| `period_comparison` | 2 of 2 | none planted | 0 |
| `period_variance` | 1 of 1 | 2 of 2 | 0 |
| `monthly_movement` | 3 of 3 | 2 of 2 | 0 |
| `ytd_rollforward` | 2 of 2 | 1 of 1 | 0 |
| `account_metadata` | 2 of 2 | 1 of 1 | 0 |
| `account_mapping` | 1 of 1 | 1 of 1 | 0 |
| `mapping_compatibility` | 2 of 2 | 1 of 1 | 0 |
| `balance_policy` | 2 of 2 | 1 of 1 | 0 |
| `subledger_reconciliation` | 2 of 2 | 1 of 1 | 0 |
| `gst_reasonableness` | 2 of 2 | 2 of 2 | 0 |
| Total | 22 of 22 | 13 of 13 | 0 |

The detection rate is circular, so read it as a contract check, not recall. The
same author wrote each control, its 'Cannot detect' cell and the cases seeded from
both, so a case only counts if the author already knew to plant it. A full score
shows each control does what its contract says on conditions built to that
contract; it does not estimate how many misstatements a real close would show, and
a condition nobody anticipated cannot appear in the table. Recall on real ledgers
needs cases labelled by someone other than the author and has not been measured.

`calculation_evidence` and `equity_reconciliation` need inputs this fixture does not
supply, calculation evidence files and an equity schedule with its currency evidence,
so the benchmark leaves them out. `tests/calculation_evidence.rs` covers the first,
and the frozen Python differential (`tools/differential.rs`) exercises the second.

### Multi-account normal-activity stress

A deterministic 60-account balanced close across all 5 account sections (`Assets`,
`Liabilities`, `Revenue`, `Expenses` and `Equity`) with normal movements inside
variance thresholds, reconciled subledgers, consistent GST mappings and settlements,
and satisfied balance policies produces 0 exceptions and an overall `PASS` status.
A companion fixture introduces 1 subledger balance discrepancy on a single account
and verifies exactly 1 `subledger_reconciliation` exception on that account with 0
other exceptions. These tests in `tests/benchmark.rs` are separate from the
single-condition detection benchmark above and are not included in its reported
counts.

## Multi-line normal-activity benchmark

`tests/benchmark_multiline.rs` runs the stock close controls and ASA 240 / Benford
journal-entry checks against a pre-registered, frozen 32-account, 64-journal
(172-line) fabricated Australian SME month-end close (`2026-06-30` against
`2026-05-31`, under `tests/fixtures/benchmark-multiline/`, SHA-256 locked) without
tuning any threshold or tolerance. Every current-period trial-balance row ties to
the prior trial balance plus the frozen general-ledger journals, all subledgers
reconcile, sided GST settlements are declared and all populated contact ABNs pass check-digit
validation. Every alert raised on this clean operating month counts as a false alarm:

| Close control (stock thresholds) | Normal-activity false alarms |
| --- | ---: |
| `trial_balance_integrity` | 0 |
| `financial_year_reset` | 0 |
| `period_comparison` | 0 |
| `period_variance` | 6 |
| `monthly_movement` | 3 |
| `ytd_rollforward` | 0 |
| `account_metadata` | 0 |
| `account_mapping` | 0 |
| `mapping_compatibility` | 0 |
| `balance_policy` | 0 |
| `subledger_reconciliation` | 0 |
| `gst_reasonableness` | 1 |
| `reconciliation_coverage` | 0 |
| `contact_register` | 0 |
| Total | 10 |

| Journal-entry check (64 journals, 172 lines) | Normal-activity flags |
| --- | ---: |
| `unbalanced_journal` | 0 |
| `post_closing` | 0 |
| `period_end` | 3 |
| `no_description` | 0 |
| `weekend` | 1 |
| `round_amount` | 1 |
| `seldom_used_account` | 11 |
| Total ASA 240 flags | 16 |
| `benford` first-digit MAD | 0.052396 (nonconformity) |

The normal-activity alerts show where stock defaults generate review work on routine
Australian SME ledgers: 6 `period_variance` exceptions come from normal working-capital
and June trading movements above both `$1,000` and `10%`, 3 `monthly_movement`
exceptions come from routine June revenue and materials fluctuations above both
`$1,000` and `10%`, and the single
`gst_reasonableness` exception comes from a legitimate uninvoiced month-end electricity
accrual (`$512.80` ex GST) posted to a `creditable_purchases` account before a tax
invoice is held. On the journal listing, the 16 ASA 240 flags reflect 3 standard 30 June
adjusting entries, 1 Saturday emergency call-out invoice, 1 round `$4,000.00` monthly
lease and 11 once-a-month accounts, whilst repeated payroll and GST figures push
single-month Benford MAD above `0.015`. A companion test in the same suite plants a
`$325.00` creditors subledger gap, a `$180.00` GST settlement misstatement and an
unbalanced journal onto a copy of the frozen close and verifies each raises above this
baseline without changing any threshold. Reproduce and print both tables with:

```bash
cargo test --locked --manifest-path packages/monthly-close-control-plane/Cargo.toml --test benchmark_multiline -- --nocapture
```

## Client queries

An exception says what a control found. A query says what somebody has to ask,
and of whom. They are not the same list, so `client-queries.csv` is the second
one: the exceptions a client can settle, each turned into a question and the
evidence that would answer it.

| Column | Meaning |
|---|---|
| `query_id` | Derived from the control and the account, so the same open question keeps its identifier next month rather than being renumbered by an unrelated exception appearing earlier in the pack. |
| `control` | The control that raised the underlying exception. |
| `tenant`, `account_id`, `account_code`, `account_name`, `review_group` | The account the question is about, matching `exceptions.csv`. |
| `difference` | The amount at issue, rendered with the same exact-decimal arithmetic as everywhere else. |
| `question` | What to ask, as a question rather than a finding. |
| `evidence_requested` | What would answer it. |

Three controls never produce a query, because nobody should send them to a
client: `trial_balance_integrity` is an export the firm re-runs,
`financial_year_reset` is a comparison the firm chose and `account_mapping` is
the firm's own reporting file. A `subledger_reconciliation` exception raised
because a subledger balance has no matching trial-balance account, and a
file-level `ytd_rollforward` exception raised because the prior file is
not the previous month-end in the same financial year, are held back for the same
reason. `monthly_movement` drafts a query for each flagged
account (with distinct wording when this month's net movement is nil), and
`ytd_rollforward` drafts a query for each account-level roll-forward difference.
A control this package gains later asks nothing until somebody decides it should.

When the pack also carries `financial_year_reset`, every `period_variance`
query says so in its evidence column. Year-to-date figures for
profit-and-loss accounts restart at nil on 1 July, so a comparison across the
reset can show a movement that is an artefact of the 2 dates. The engine will
not guess which rows reset without section rules it does not have, and neither
does the register: it flags the rows that could be affected rather than asking
a client to explain arithmetic the firm chose. `monthly_movement` queries do not
carry that caveat because single-month `Debit` and `Credit` columns do not reset
on 1 July.

The file carries no answer or status column, deliberately. A pack is evidence
of one run and `close-control view` proves its files still agree, so an answer
written back into the file would invalidate the pack that raised the question.
Copy the queries into the firm's own tracker and leave the pack as written.

Nothing is sent. These are draft questions for a preparer to read and edit
before they reach a client, through the firm's channel and under the firm's
own review. Answering every query does not close the period, and an empty
register is not evidence that nothing needs asking.

## Canonical trial-balance contract

The initial input is the 10-column, normalised trial-balance schema from `xero-trial-balance-export`:

```text
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
```

`Tenant` plus `AccountID` is the control key. `AccountCode` and `AccountName` are display attributes, not stable identifiers. The loader rejects unknown/missing columns, duplicate control keys, malformed ISO dates, empty identifiers and malformed monetary values.

The current-period `Debit`/`Credit` pair represents monthly movement (used by `monthly_movement` and `ytd_rollforward`). `YTDDebit`/`YTDCredit` represents the cumulative year-to-date position (used by `period_variance` and `ytd_rollforward`; because `period_variance` tests cumulative YTD balances, its percentage sensitivity naturally falls as the year accumulates, whilst `monthly_movement` tests single-month movements directly). All values are read as exact decimals.

## Optional mapping and reconciliation inputs

An account mapping is a 2-column CSV:

```text
AccountID,ReviewGroup
```

Any current TB account that is missing from a supplied mapping remains in the pack as a `REVIEW` exception. The mapping is a review label; it does not transform source numbers.

An optional subledger CSV must have:

```text
Tenant,AccountID,SubledgerBalance
```

`SubledgerBalance` must use the same signed convention as `YTDDebit - YTDCredit`: debit balances positive; credit balances negative. Each supplied subledger row is compared only with the matching current TB account. A missing GL account, or a difference beyond `--reconciliation-tolerance`, requires review.

An optional contacts export, a 3-column CSV, runs `contact_register`:

```text
ContactID,Name,ABN
```

`ContactID` and `Name` must not be blank, and a `ContactID` may appear once.
`ABN` may be blank, and then it is not checked; whitespace in it is ignored. The
check reads only this file: it does not look an ABN up. A contacts file with no
rows is named under `controls_not_run`; without `--contacts` the control is not
named there, so a pack without the option is unchanged.

Each of these controls runs only when its input is supplied, and so does the
calculation-evidence control. The pack therefore names the ones that did not run:
the summary's scope block carries a `Controls not run` line, and
`close-review-pack.json` carries the same names under `controls_not_run`. A
`PASS` or `REVIEW` covers the controls that ran and says nothing about the rest,
which is the difference between a mapping that found no exception and a mapping
nobody supplied.

## Requiring a control

A `PASS` covers the controls that ran. A script that reads only the exit code
cannot see the rest, so `--require-control NAME`, on `review` and `workbench`,
names a control this close needs. Repeat it for more than one.

```bash
close-control review   --current examples/current_trial_balance.csv   --prior examples/prior_trial_balance.csv   --require-control subledger_reconciliation   --require-control gst_reasonableness   --output ../../../close-control-required-demo
```

Each named control ends in one of 3 states, and the pack records which:

| State | Meaning | Effect |
| --- | --- | --- |
| `ran` | The control read its input. Anything it found is in its own exceptions. | None. A control that ran and raised still holds the pack at `REVIEW` or `BLOCKED` through those exceptions. |
| `skipped` | Its input was not supplied. | `REVIEW` exception, exit 2. |
| `failed` | Its input was supplied but the control could not finish on it. | `REVIEW` exception, exit 2. |

The rule for each control:

| Control | Counts as `ran` when | `skipped` when | `failed` when |
| --- | --- | --- | --- |
| The 6 that always finish on every review | Always | Never | Never |
| `ytd_rollforward` | The prior file is the previous month-end in the same Australian financial year | Never | Dates cross 1 July, fall in the same month, skip months or use a non-month-end prior date |
| `account_mapping` | `--mapping` held at least one row | It was not supplied | The file held no rows |
| `mapping_compatibility` | `--mapping-policy` was supplied | It was not | Never |
| `balance_policy` | `--balance-policy` was supplied | It was not | Never |
| `subledger_reconciliation` | `--subledger` held at least one row | It was not supplied | The file held no rows |
| `gst_reasonableness` | `--gst-mapping` was supplied and the control finished | No mapping was supplied | The control could not finish, as without `--gst-settlements` |
| `calculation_evidence` | Evidence was supplied and every file was read | No evidence file was supplied, even with `--require-calculation` | A supplied file could not be read |
| `equity_reconciliation` | `--equity-schedule` was supplied | It was not | Never |
| `reconciliation_coverage` | Always: naming it runs it | Never | Never |
| `contact_register` | `--contacts` held at least one row | It was not supplied | The file held no rows |

A `skipped` or `failed` control raises a `required_control` exception naming it, so
the pack cannot reach `PASS`, and the command exits 2, never 0. No new status exists,
and a review note does not clear the exception. An input a command cannot read at
all stops the review before any pack is written, with exit 1. A `complete` equity
schedule with no movements counts as `ran`, because it declares that none happened.

`NAME` is a control ID from [Controls](#controls), other than `required_control`.
`subledger_reconciliation` is listed as `subledger` under `controls_not_run`;
only the control ID is accepted here. Any other name is exit 1 with no pack,
because a mistyped requirement would otherwise require nothing.

The command prints each named control's state. The pack records them under
`required_controls` as `name` and `state` pairs, sorted and without repeats, and on
a `Required controls` line in the summary. `view` refuses a pack whose states
disagree with its `required_control` exceptions, that names a control twice or
names none it should, or that says `PASS` with a control unmet. A build older than
this option refuses a flagged pack, because `required_controls` is a member it does
not know. `close-control compare` reports a
changed requirement or state under `scope_changes`. A run without the flag prints
and writes none of this, so its output is unchanged.

## Calculation evidence, optional

A close sometimes depends on a figure a calculator produced: a payroll levy, a
minimum yearly repayment, a category taxable value. This tool does not make
that call. Something else does, writes an evidence file, and you hand the file
to the close.

```bash
close-control review   --current examples/current_trial_balance.csv   --prior examples/prior_trial_balance.csv   --calculation-evidence examples/calculation-evidence-coal-lsl-levy.json   --require-calculation coal-lsl-levy   --output ../../../close-control-calculation-demo
```

An evidence file declares `"schema": "calculation-evidence/1"`. Files written
under the schema's previous id are still read, and recorded with the id they
state, until 1.4.0; any other id is refused.

The control is off unless you use one of those 2 flags, and a pack produced
without them carries exactly the fields it always did: the
`calculation_evidence` key appears only when the control ran.

`--require-calculation` is the important half. It names a calculation this
close needs. If no evidence file carries that label, the pack raises an
exception rather than passing quietly, because a close that silently omits a
figure it was configured to carry is the failure worth preventing.

**Nothing here touches a network.** The file is read from disk, and this
package has no HTTP client, no credentials and no calculator. The evidence file
is treated as untrusted input: it is size-bounded, its money must be decimal
strings, its text is rejected if it carries a control character, a zero-width or
directional mark, an embedding, override or isolate, and everything rendered
into the pack is escaped like any other untrusted cell. A label is a slug, so
it cannot carry any of that either.

When present, `synthetic_input` and `validation.accepted` must be JSON booleans;
strings, numbers, nulls and containers make the evidence unreadable. A
`COMPUTED` record with `validation.accepted=false` is a blocking inconsistency.
Older records that omit either flag keep their existing treatment, including
`false` for an omitted synthetic flag. A refusal with `accepted=false` retains
its existing treatment; that flag alone does not block it.

### What is checked, and what each failure earns

| Check | Status |
| --- | --- |
| The file is unreadable, or its `calculation_sha256` does not match its own calculation block | `BLOCKED` |
| The calculation block's `schema` is missing or differs from the record's `schema` | `BLOCKED` |
| The producer recorded a validation finding, or a computed figure carries no manifest, advisory or figure | `BLOCKED` |
| A `--require-calculation` label has no evidence file | `REVIEW` |
| The evidence records a refusal, an outage or a contract failure rather than a figure | `REVIEW` |
| The evidence period does not cover the current report date, or cannot be read as a period | `REVIEW` |
| A computed figure names no rate table | `REVIEW` |

No new status exists and none of these can become `PASS`. An acknowledgement
does not clear them, the same way it clears nothing else.

A refusal recorded in an evidence file stays a refusal. It never becomes a nil
amount: `examples/calculation-evidence-refused.json` is a fabricated example of
one, and the pack reports that no figure was produced.

### What the pack records

`close-review-pack.json` gains a `calculation_evidence` block listing what was
required and what was supplied: each file's label, provider, calculator,
period, status, engine, its own digest and the digest of the bytes read, the
rate tables it names, its advisory notes, its normalised figures and whether
the pack may rely on it. `usable` is true only where the file hangs together,
carries a figure and covers this close's period, so it cannot say yes whilst an
exception in the same pack says otherwise. `close-summary.md` gains a
`## Calculation evidence` section stating the required list and, per
calculation, the same label, status, period, figures and relied-on flag plus a
digest of the whole JSON entry, which is what lets `view` prove the JSON was
not edited after the pack was written. The review sheet `view` renders shows
the section it verified. A pack built without the control carries
neither the block nor the section and is byte-identical to one produced before
the control existed. The file's SHA-256 also joins `source_sha256` under
`calculation_evidence:<label>`, so the pack records the bytes rather than a
path a later reader cannot check.

## Human acknowledgement

If a reviewer wants the pack to record that it was read, supply a separate JSON file:

```json
{
  "reviewer_initials": "RD",
  "reviewed_on": "2026-08-08",
  "comment": "Reviewed demo exceptions; no client close was approved by this example."
}
```

`reviewed_on` must not be earlier than the current `ReportDate`. A note dated before the period it claims to review is rejected as a malformed input: the run stops with exit `1` and writes no pack.

An acknowledgement is evidence of a human action only. It **never** changes `REVIEW` or `BLOCKED` to `PASS`, and it never asserts that a period has been closed.

## Design and integrity

A close can be technically balanced and still need review. This tool keeps the evidence visible:

- Exact `Decimal` arithmetic for money controls, never binary floating point. Totals are summed under a fixed 28-digit context with rounding trapped, so a file whose amounts would round a control total is refused as malformed input rather than compared inexactly.
- Schema, duplicate-key, date and numeric gates fail closed.
- Each control in [Controls](#controls) reports what it finds as an explicit exception and changes no source figure.
- A YTD variance (`period_variance`) or a monthly movement (`monthly_movement`) is raised only when it clears both the absolute and the percentage threshold, with one carve-out: an account whose prior figure is nil has no percentage change to compute, so the absolute threshold decides alone. Those exceptions name the absolute threshold only and render `percentage_change` as `n/a (prior period zero)`, rather than reporting that a percentage test passed that never ran. The sentinel is used instead of a blank cell because a blank reads as 'no change', whilst no consumer can read `n/a (prior period zero)` as a zero percentage. `percentage_change` is unsigned, so when the prior and current figures are both non-zero with opposite signs the reason also says the balance or movement changed sign: a 20,000 credit becoming a 30,000 debit reads as 250%.
- Output has only `PASS`, `REVIEW` and `BLOCKED` states. A reviewer, not the tool, decides whether a close is acceptable.
- A credential typed or pasted into an export's text, such as a bank-feed token in a description or a portal password in an account name, is replaced before it reaches an output when it takes one of the forms below; the forms under 'Not recognised' reach every output as written. Every CSV text field, every string in a schedule file, query-response text, a review note's initials and comment, calculation evidence's calculator, period, provider and engine names, rate-table URIs, advisory notes and validation findings, an equity schedule's movement descriptions and evidence references, the equity reconciliation's currency evidence (`--equity-currency-evidence`), every string in a BAS bank reconciliation (`bas --bank-reconciliation`), and an amount or a duplicated JSON member name echoed in a refusal, pass through one function that replaces a credential-shaped value with a numbered marker, `[REDACTED credential 1]` onwards. Packs, listings, error messages and MCP responses therefore show the marker, and a review pack counts the replacements in `redacted_credentials` and a scope line of `close-summary.md`; a value read twice counts twice. A string holding a lone surrogate such as `\ud83d` (half of an emoji cut short), which has no UTF-8 form, passes through it with the surrogate escaped, so a credential beside one is still replaced.
  - Key names. The text is matched with its `%XX` escapes decoded, again up to 3 times, so `%26password%3D` and `password%253D` count. A key name is a secret's when, ignoring case, `_` and `-` and a plural `s`, it ends in `password`, `passwd`, `pwd`, `passphrase`, `passcode`, `secret`, `token`, `apikey`, `accesskey`, `secretkey`, `privatekey`, `accountkey`, `credential`, `auth`, `authorization`, `signature` or `sig` (`PGPASSWORD`, `DBPassword`, `secretAccessKey`, `x-api-key`), or its last 3 words do with the single spaces between them removed (`API key`, `Xero API key`, `Pass word`), or it holds one as a whole part between `_`, `-` and camel-case changes (`auth_code`, `secret_question_answer`), or its last part is `pw`, `pin` or `pass` (`ATO portal PW`, `card PIN`). A name followed by `=` or `:` counts, also with a backslash-escaped quote between them (`{\"password\": \"…\"}`, JSON held in a JSON string); so does a name followed by a space, `is`, `was` or a dash, when the next word holds both letters and digits (`password is Wombat77plum`, `pw Wombat77plum`) or, after `PIN` or `passcode`, digits alone (`PIN 4821`). After `pass`, even with `=` or `:`, only a value holding both letters and digits is replaced, so `pass: 4821` and 'Pass: through' stay. Prose such as 'Token deposits held', 'Password reset fees', 'PIN pad rental' or 'Authorised by: J Smith' is kept. The value after it is replaced whole to its closing quote or, unquoted, to the line's end or a `;`, `,`, `&` or space that ends the text or starts another `name=` pair (or `name:` pair after a `;`, `,` or `&`); an `Authorization` header's value is replaced with its scheme, whatever the scheme (`Basic`, `Bearer`, `Token`, `Digest`). A value quoted with backslash-escaped quotes ends at its escaped closing quote. A value continued on the next line, after `=` or `:` and then `\`, a YAML block scalar's `|` or `>` (with `-`, `+` or an indent digit), or `Authorization: Bearer` or `Basic` at a line's end, is the next line's text, replaced to that line's end. Spaces here are any Unicode space (no-break, thin, narrow no-break and ideographic spaces included) and a dash is any of `-`, U+2010 to U+2015, the minus sign U+2212, U+FE63 and U+FF0D.
  - Other shapes: a word after `Bearer`; the password in a URL such as `scheme://user:password@host`, also with its slashes escaped as `\/`; the body of a PEM private-key block, across lines; an AWS access key id; a JWT; a token with a common provider prefix; 32 or more hexadecimal digits that mix digits and letters, in one run or in hyphen-separated groups that are not a GUID; and 32 or more letters and digits that switch case or between letter and digit about every 4 characters (every 3 for letters alone), tested after percent-decoding. A word is tested piece by piece between `/`, `=` and `.`, so a link or a file path keeps its readable parts; a base64 word with a `/` is also tested whole.
  - Identifiers. In a CSV column whose name ends in `ID` (`AccountID`, `TransactionID`, `ContactID` and the like), a JSON member whose name ends in `_id` (`transaction_id`, `current_account_id`, `item_id`) and a tenant, a GUID, perhaps in braces, or a run of hexadecimal digits, alone or after a prefix of up to 8 letters and `_`, `-`, `.` or `:`, is an accounting identifier and is kept as written; any other credential-shaped identifier is replaced. A hexadecimal secret in such a column is kept too, as the ledger fills these columns; a trial balance with an unexpected column such as `SessionID` or `ApiKeyID` is refused. A prefix that is a secret's key name, `key` or `bearer` makes no identifier, so `password:cafe1234` is replaced. Each distinct value keeps its own number throughout a run, so 2 different redacted identifiers never merge, and `reconcile` matches on a marker as it would on the identifier. Marker numbers restart in each run, so a marker is never matched across runs: `drivers` and `compare` refuse a pack whose finding keys on a redacted tenant or `account_id`, and an identifier or tenant cell or member that holds marker text, such as an opening item carried from a run that redacted its TransactionID, is refused with its row and column. Marker text in any other input is shown as `[quoted REDACTED credential 1]`, so it never equals a marker.
  - Kept as written: invoice numbers, BSBs, ABNs, tax file numbers, account numbers, GUIDs (with a prefix or suffix of up to 16 characters, or inside a link, too), URLs without a password, references with 3 or more hyphens whose parts are at most 16 characters or all digits, file paths and hyphenated prose.
  - Replaced although not secret: an unhyphenated 32-digit GUID outside an `ID` column, a hyphen-free run of 32 or more letters and digits that changes class that often, even camel-case prose with numbers, and whatever follows a secret's key name, such as `Token: INV-000123`, `auth_code=1234`, `Boarding pass: QF401`, 'EFTPOS auth A12B34' or 'password: changed on request by the client', which is replaced by design.
  - Not recognised: a short or low-variety secret without a key name, including a `Bearer` word under 16 characters outside an `Authorization` header; a key name without one of the words above (`key=`, `Subscription-Key:`); a key name joined to its value (`PasswordWombat77plum`), on the line before it without `=` or `:` (or with a line or paragraph separator, U+2028 or U+2029, between them), or separated from it by anything other than `=`, `:`, spaces, `is`, `was` or a dash (`<password>value</password>`, a full-width colon); a dash with no space before it (`password—Hunter22abc`, `password— Hunter22abc`, `PIN-4821`) or 2 dashes in a row; words or brackets between a key name and its `:` (`PIN no: 4821`, `Secret Key (Stripe): value`); after a space, `is`, `was` or a dash, a value of letters alone (`password is hunter`) or of digits alone other than after `PIN` or `passcode`; digits alone after `pass`; a zero-width or other format character in a key name (a CSV cell holding one is refused); a value under 4 characters, or a quoted value whose first quoted part is that short (`password='it''s hunter22'`); the second and later lines of a quoted value that spans lines, of a value continued with `\` and of a YAML block scalar; a YAML block mark followed by a comment or after an anchor or tag (`password: | # note`, `password: &a |`, `password: !!str |`), `^` or a backtick as the continuation mark, a `\` after an `Authorization` scheme (`Authorization: Bearer \`), and quotes escaped twice; a token on the line after an `Authorization` scheme other than `Bearer` or `Basic`; a backslash-escaped value past an escaped quote inside it (`\\\"`); a URL that is itself percent-encoded (`scheme%3A%2F%2Fuser%3Apassword%40host`); a URL password holding `/` or `#`, and `user:password@host` without a scheme; a secret split by spaces, a zero-width character, a lone surrogate or a comma, or across fields or rows; one written with non-ASCII look-alike characters; a token with 3 or more hyphens whose parts are each at most 16 characters; a random token that a `.`, or a `/` or `=` in a word that is not plain base64, cuts into pieces under 32 characters, such as a JWT followed by a `/`; and fewer than 32 hexadecimal digits, or hexadecimal digits that are all letters or all digits.
  - Read as written, without the redactor: calculation evidence's `schema`, `label`, `status`, `calculation_sha256` and normalised value names; an equity schedule's tenant, movement ids and account ids; and file paths and command-line values the operator or an MCP client supplies, such as `--equity-currency`. Keep credentials out of exports in the first place.
- Source SHA-256 digests travel with the generated review pack so its source files can be identified later. Each digest is calculated from the same immutable byte snapshot the loader parses, so a file replaced during a run cannot be misidentified as the source of the calculations.
- Spreadsheet-facing source text whose first non-whitespace character is `=`, `+`, `-` or `@` is neutralised with a leading apostrophe. This includes identifier- and number-shaped text such as `+unsafe`, `@123` and `-1000`; the guard does not try to decide which formula-looking values a particular spreadsheet may evaluate. Every exception table cell rendered into `close-summary.md` is flattened onto one line, and its backslashes are escaped before its pipes so that neither a pipe nor a backslash shielding one can add a cell and shift the columns a reviewer reads. A reviewer-note comment keeps its line breaks: a multi-line comment renders as an indented blockquote under the acknowledgement item, with each line escaped the same way and a leading `#` escaped so quoted text cannot forge a document heading.
- `exceptions.csv` is written with a UTF-8 byte-order mark, matching the canonical input files, so a spreadsheet reads non-ASCII entity and account names correctly.
- The 4 pack files are staged beside their destinations and moved into place only once all 4 have been written. If a move fails, for example when a reviewer holds `exceptions.csv` open, the exporter attempts to restore the previous pack. If a restoration fails, the error names the destination and the path to the retained file. A failed run never deletes a pack file it did not write. Run one export at a time into a given `--output` directory.
- Amounts are rendered with at least 2 decimal places and never fewer than the value carries. A percentage is rendered with at least 2 places and always enough to show its leading significant digit, so neither a tolerance finer than one cent nor a threshold finer than a hundredth of a per cent is flattened to `0.00`.

### What formula neutralisation covers, exactly

The escaping in `exceptions.csv` applies to the 5 source-controlled text fields: `tenant`, `account_id`, `account_code`, `account_name` and `review_group`. `client-queries.csv` guards the same 5 plus `question` and `evidence_requested`: those 2 are project text rather than client text, but a template reworded to start with a dash would otherwise become a formula the day somebody edits one. For those fields:

Neutralised (prefixed with an apostrophe so a spreadsheet reads them as text):

- Any value whose first non-whitespace character is `=`, `+`, `-` or `@`. For example, `=SUM(A1)` becomes `'=SUM(A1)`, `@123` becomes `'@123`, and a leading tab cannot bypass the check.
- Identifier- and number-shaped source text receives the same treatment. Account codes such as `-1000` remain visually recognisable in a spreadsheet but are explicitly stored as text.

Passed through unchanged:

- Values that do not start with a formula trigger after leading whitespace.
- Values already prefixed with an apostrophe; the guard does not add a second one.
- Numeric fields rendered by the tool (`current_value`, `difference`, thresholds and percentages) do not pass through this text guard and retain their ordinary numeric representation.

### What an exception approval covers

`close-control exceptions --action verify` checks each approval against its own
task, not the ledger as a whole. It reports a `done` task changed after its
approval, and a task that is not `done` but still holds an approver, approval
time or MAC. It does not find a task that was deleted, or one whose approval was
removed whole and whose state was set to `skipped` with no review or treatment.
Keep a copy of the ledger to compare. `review-ready gate --exception-ledger` has
the same limits.

## Data and operational boundaries

- Use a separate, access-controlled working directory for client source files and outputs.
- Keep this checkout limited to fabricated fixtures. Its `.gitignore` blocks CSVs outside `examples/` and `schemas/`, names `close-review-pack.json` and `close-summary.md`, and names `exceptions.csv` and `client-queries.csv` inside those 2 re-included directories, so all 4 generated pack files are covered. That stays as a second line: it catches a pack copied in by hand, which no guard on the writer can see.
- Produce the source CSV through a read-only export workflow. Live Xero OAuth, token storage and client authorisation are deliberately outside this tool.
- The tool is a configurable review aid that requires professional judgement.

## Development

```bash
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo build --locked --release --bin close-control
```

The test suite covers schema gates, exact balancing, variance and metadata exceptions, mapping and subledger checks, deterministic pack generation, acknowledgement parsing and the command-line exit contract.

Continuous integration runs Rust checks, frozen Python 3.15 differential cases
and native binary smokes on Linux and Windows, plus a RustSec dependency audit.
CodeQL analyses the Rust source. See [CONTRIBUTING.md](CONTRIBUTING.md) for
verification and data handling, and [RELEASE_NOTES.md](RELEASE_NOTES.md) for
the breaking API removal and compatibility limits.

## Related

The next layers remain separate components. This project stays a local review-pack generator; it does not grow a Xero client or a tax-advice engine.

- [Workpaper Review Gate](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/review-ready-gate) - the upstream pack-readiness gate. It answers whether a BAS, month-end or year-end folder is allowed onto the review desk. This tool still answers a later question: what material exceptions exist on these trial balances. Run the gate first.
- [Xero Ledger Review Gate](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/elizabeth-anne-alexander) - a fixed-policy, synthetic-data review boundary for AI-assisted trial-balance analysis. No OAuth, no mutation tools.
- [Tax Radar AU](https://github.com/ryanduguid/PaulGoodman/blob/main/RADAR.md) - a provenance-first monitor that turns source-version metadata into a technical-review queue, now maintained inside the Australian tax legislation corpus.

[examples/close-loop.md](examples/close-loop.md) runs close-control and the co-located gateway on local files: `close-control` reviews the gateway's May/June sample CSVs, then the gateway evaluates its own bundled context.

## Licence

Ryan Duguid's code is licensed under [AGPL-3.0-or-later](LICENSE) with [section 7(b) attribution terms](NOTICE). Keep the copyright notices in [NOTICE](NOTICE) when you redistribute or adapt it.

Versions released before this change keep the licences they were released with, including any future grants under those terms.

<sub>Not tax, financial, audit or legal advice. Boundary statement: [DISCLAIMER.md](DISCLAIMER.md).</sub>
