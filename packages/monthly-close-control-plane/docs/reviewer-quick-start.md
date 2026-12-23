# Reviewer quick start

This guide runs native Monthly Close Controls 1.0.0 or later on fabricated trial balances.
Build it from an Accounting Review Pipeline checkout, or use the released
executable for Linux x86_64 or Windows x86_64 after verifying it as
[RELEASING.md](../RELEASING.md#verify-a-release) describes. The reviewer decides
whether a close is acceptable.

## What you need

- A released `close-control` executable on PATH, verified as RELEASING.md
  describes, or Rust and an Accounting Review Pipeline checkout containing the
  native port. From `packages/monthly-close-control-plane`, run
  `cargo install --locked --path . --bin close-control` and ensure Cargo's
  binary directory is on PATH. Production needs no Python interpreter.
- An empty folder that is not inside a Git, Mercurial, Subversion or Bazaar
  checkout. The command refuses to write a review pack inside one, because a
  pack names accounts and balances.

## 1. Download the fabricated inputs

The four files come from the commit that published 0.1.5. They describe a
fictional company, Varrock Ventures Pty Ltd, at 30 June and 31 July 2026.

PowerShell:

```powershell
$base = "https://raw.githubusercontent.com/ryanduguid/accounting-review-pipeline/95030019c1d61aca21502956eadfb6f3678681a3/packages/monthly-close-control-plane/examples"
foreach ($f in "current_trial_balance.csv", "prior_trial_balance.csv", "account_mapping.csv", "subledger_balances.csv") { Invoke-WebRequest "$base/$f" -OutFile $f }
```

bash:

```bash
base=https://raw.githubusercontent.com/ryanduguid/accounting-review-pipeline/95030019c1d61aca21502956eadfb6f3678681a3/packages/monthly-close-control-plane/examples
for f in current_trial_balance.csv prior_trial_balance.csv account_mapping.csv subledger_balances.csv; do curl -fsSLO "$base/$f"; done
```

## 2. Run the review

```bash
close-control review --current current_trial_balance.csv --prior prior_trial_balance.csv --mapping account_mapping.csv --subledger subledger_balances.csv --absolute-threshold 10000 --percentage-threshold 0.10 --reconciliation-tolerance 0.01 --output close-pack
```

It prints `close-control: REVIEW; 9 exception(s); 6 client query(ies) drafted`
and exits 2. Exit 2 means the pack needs review; it does not mean the command
failed. Exit 0 is kept for a pack with no exceptions and exit 1 for bad input.

## 3. Read the result

`close-pack` now holds four files:

| File | Open it to answer |
| --- | --- |
| `close-summary.md` | What needs my attention this close? |
| `exceptions.csv` | Which accounts, by how much and why? Import into Excel with explicit text types (see below). |
| `client-queries.csv` | What would I ask the client? Drafts only; nothing is sent. |
| `close-review-pack.json` | Exactly which files, thresholds and hashes did this run use? |

The 9 exceptions are 1 unmapped account, a comparison that crosses the
1 July financial-year reset, the year-to-date roll-forward check not running
across that financial-year reset, 5 movements above both thresholds and a
$250.00 difference between Trade Creditors and the supplied subledger.
Nine exceptions are not 9 errors. The
[manager case study](manager-case-study.md) works through what a reviewer
would do with each one.

## 4. Decide the next action

The pack does not decide anything. For each exception, the reviewer explains
it, returns it to the preparer or asks the client. Record that decision in
the firm's own workpaper, not in the pack.

## Opening `exceptions.csv` in Excel

Do not open `exceptions.csv` or other exported CSV registers by double-clicking them in Excel:

- **Avoid identifier coercion.** Double-clicking triggers Excel CSV type inference, which strips leading zeroes from account, ABN, BSB and invoice identifiers, converts long numeric strings to scientific notation and coerces date-like codes. Load the file through Power Query (`Data -> From Text/CSV`), disable automatic type detection (or remove the auto-generated `Changed Type` step before setting types) and assign explicit `Text` column types to all identifier columns; converting an already coerced column back to `Text` cannot restore lost leading zeroes or precision. Do not match text identifiers with `SUMIFS`, `COUNTIFS` or `AVERAGEIFS`, because those functions coerce numeric-looking text criteria (for example, `'0100'` matching `100`): use `SUMPRODUCT(--(range=key))` to count matches, `SUMPRODUCT(--(range=key), values)` to sum matches, `AVERAGE(FILTER(values, (range=key)*ISNUMBER(values)))` (with explicit handling where no numeric matches exist) to average matches, and `XLOOKUP` only for unique-key lookups (since it returns the first match); wrap comparisons in `EXACT(range, key)` where case matters.
- **Guard against formula injection whilst keeping evidence intact.** Untrusted CSV fields starting with `=`, `+`, `-` or `@` can execute as formulas in Excel, and leading tabs or carriage returns are injection-risk characters; ordinary CSV quoting alone does not prevent formula injection. Never edit or sanitise the pack's `exceptions.csv` in place, because any edit breaks `close-control view` and hash verification; preserve the raw unmodified CSV in the pack for audit evidence and generate a separate spreadsheet-safe sanitised copy before opening in Excel, operating on parsed CSV fields whilst preserving legitimate negative monetary amounts and identifier semantics.
- **Reconcile independently before sign-off.** Do not rely on AI-drafted summary narratives or unverified Excel coercions. Reconcile exception counts and dollar totals in Excel against the deterministic `close-control` CLI output or source register before signing off.

## Keep the pack with the job

Store the four files together, unedited, as one folder in the job's document
store: a practice management system, document manager or file share. This is
a file handoff, not an integration with any practice management product.

To check a stored pack later, run:

```bash
close-control view --pack-dir close-pack
```

It prints the review sheet and exits 0 when the four files still agree. If
any file was edited after the run, it exits 1 with `verification failed` and
names the disagreement. The check compares the four files with each other; it
does not re-read the trial balances. To confirm the inputs themselves, compare
each input file's SHA-256 (`Get-FileHash` in PowerShell, `sha256sum` in bash)
with the source evidence listed in `close-summary.md`.

## Tell us what happened

If you try this, the most useful feedback is how long setup took, any
exception you think is wrong or missing, and whether you would run it on a
second close. Open an
[issue](https://github.com/ryanduguid/accounting-review-pipeline/issues).
Never attach client data.
