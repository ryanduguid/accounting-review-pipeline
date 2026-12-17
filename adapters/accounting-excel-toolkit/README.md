# Accounting Excel Toolkit

```
+----------------------------------------------------------------------+
|                       Accounting Excel Toolkit                       |
+----------------------------------------------------------------------+
|       Power Query and VBA utilities for Australian ledger work       |
+----------------------------------+-----------------------------------+
| DR  what it gives you            | CR  what it needs                 |
+----------------------------------+-----------------------------------+
| Xero TB parser (Power Query)     | a Xero trial balance CSV          |
| ABN checksum validation          | Excel for Power Query or VBA      |
| workpaper formatting VBA         | -                                 |
+----------------------------------+-----------------------------------+
```

<div align="center">

[![Verify](https://img.shields.io/github/actions/workflow/status/ryanduguid/accounting-review-pipeline/standard-library-components.yml?branch=main&label=Verify&labelColor=000000&style=flat)](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/standard-library-components.yml)<br>
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/License-AGPL--3.0--or--later-66023C?labelColor=000000&style=flat&color=66023C)](LICENSE)

</div>

Source-archive adapter `accounting-excel-toolkit` (Power Query and VBA); no Python distribution.

The `accounting-excel-toolkit/v1.1.0` tag carries an immutable release with `.zip` and `.tar.gz` source archives, an SPDX SBOM and `SHA256SUMS`. Tagged releases call `ryanduguid/release-policy` `release-archive.yml` pinned by full commit SHA. Download the archive and copy the `.pq` and `.bas` files out of `powerquery/` and `vba/` by the steps below, or take them from a checkout.

Maintain this adapter at [Accounting Review Pipeline](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/adapters/accounting-excel-toolkit). Run the commands below from `adapters/accounting-excel-toolkit/`. Use the root [Xero trial-balance contract](../../contracts/xero-trial-balance-v1/) for the canonical API CSV header, fixtures and expected results; the interactive-export parser fixtures under `samples/` cover a separate format.

Power Query (M) functions and VBA modules for accountants working with Australian ledger exports: a Xero trial balance parser, Xero aged receivables and payables parsers, an AU financial-year helper, ABN validation, workpaper formatting, keyed reconciliations.

Every function here solves a problem the Australian ledger-export formats create. Written independently, from scratch, in my own time and on my own equipment.

## Formula changes between revisions

Import `vba/modFormulaCompare.bas` in a disposable workbook, then call
`CompareFormulaRanges(beforeRange, afterRange)` with explicitly selected,
equally shaped ranges of at most 100,000 cells. It returns a `Collection` of
arrays containing location, finding, before formula and after formula or link.
It flags formulas removed, added or changed even when displayed values match.
New Excel workbook links are reported at workbook level, including links outside
the selected cells; this is not a claim that a particular cell uses that link.

The diagnostic compares exact `Formula2` text, not mathematical equivalence,
relative-reference equivalence or cached values. It reads existing link metadata
without opening links and does not recalculate, write, post or approve anything.
Retain source revisions, range coverage and checks not performed with the findings.
The existing `CompareKeyedRanges` remains the amount-reconciliation workflow.
Native VBA acceptance for this new diagnostic has not been recorded; see
[the disposable-workbook cases](CONTRIBUTING.md#formula-comparison-cases).

## VBA source checks

The VBA encoding guard is now the Rust `check-vba-encoding` binary. From this
adapter directory, run `cargo run --locked --release --bin check-vba-encoding`.
It checks all `.bas`, `.cls` and `.frm` sources recursively for pure ASCII,
CRLF and absence of a BOM. Explicit file arguments retain their supplied order
and are checked regardless of suffix. Success exits 0; a refusal exits 1.

Default source discovery follows the executable: place an installed binary
beside `vba/` or in `tools/`. The standard Cargo `target/debug` and
`target/release` layouts also locate this adapter's `vba/`. A custom target
directory needs explicit file arguments or an installed copy. The current
working directory never selects a different source tree. Native path formatting,
operating-system error text and directory-listing failures can differ from the
Python guard. Byte diagnostics and stdout/stderr separation are retained.

The account-transactions converter also uses Rust; see its
[inspection and conversion guide](docs/account-transactions-import.md).
The aged verifier, debtor evidence and replay tools also use Rust.

## Offline aged receivables review

The `xero-aged-receivables` binary checks a supplied Aged Receivables Summary CSV.
Run this fabricated example from `adapters/accounting-excel-toolkit/`:

```powershell
cargo build --locked --release --bins
./target/release/xero-aged-receivables samples/sample-aged-receivables-review.csv --manifest samples/sample-aged-receivables-manifest.json --control samples/sample-aged-receivables-control.json
```

Retain the [source manifest](samples/sample-aged-receivables-manifest.json), exact
source bytes and digest, generated timestamp, cut-off, settings and population.
Identify the terminal footer by its logical CSV record number, then confirm the
on-screen contact count and total. The first record's first field must be
`Aged Receivables Summary` after trimming surrounding source whitespace; the
manifest's `report_name` must match that title exactly. The observed entity and
date positions are records 2 and 3. The verifier requires exactly one distinct
entity record before the header, excluding the title, `As at` and `Ageing by`
records. That entity and the unique cut-off record must confirm the manifest
before a control tie is supported. Their positions may vary; extra or
contradictory entity records require review. Subtitles may move the header.
Unsupported titles require review whilst supported arithmetic continues.
The title and digest establish declarations and byte consistency, not Xero
origin or the truthfulness of the source, manifest or footer identification.

The output keeps each contact, signed credit and duplicate label, including a
contact named `Total`. It reports separate ties for contact buckets, footer
buckets, every supplied ageing column, contact totals, the recorded screen total
and the comparable [independent control](samples/sample-aged-receivables-control.json).
`Current` remains optional. If Excel saved credits as `(25.00)`, confirm the
signs against the recalculated workbook and add `"csv_amount_format": "excel-accounting"`
to the manifest. This reads parenthesised CSV amounts as negatives in contact
rows and the footer, preserving the original file and digest. Omit the field
for the usual signed decimals. The on-screen and control amounts still need
signed decimal text such as `-25.00`.

Signed decimal differences are compared before rounding,
with `abs(difference) < 0.005`; the fixed tolerance assumes a two-decimal currency
convention such as AUD. Supplied amounts accept at most 15 integer digits and
4 decimal places. A comparable control is required for summary `PASS`, although
`--control` is optional at the command line.

The native tools replace the 3 Python scripts and their import APIs. They
retain signed zero, decimal scale, logical CSV record numbers and JSON field
order. CSV fields are limited to 131,072 characters. JSON accepts at most 1,000
nested containers and 4,300 digits per integer. Help, usage, malformed JSON and
OS diagnostics can differ from Python. JSON written as literal Unicode requires
encodable Unicode scalar values; evidence files use ASCII escapes.

For a valid invocation, exits are `0` for summary `PASS`, `2` for `REVIEW` and
`1` for invalid source or evidence input. Command-line usage errors also exit `2`.
Debtor decisions always remain `REVIEW`. Agreement between row and column totals
cannot establish each contact's ageing allocation, completeness or collectability.
Obtain Aged Receivables Detail and receipt/dispute evidence before debtor decisions.
Keep real exports and generated results in the firm's approved location outside
version control. The [debtor review recipe](https://github.com/ryanduguid/australian-accounting-skills/blob/main/.claude/skills/xero-exports/references/debtor-review.md)
describes the review pack and human decision boundary.

## Power Query functions

### Load the Xero Activity Statement once per transaction line

Use the original Australian Activity Statement Excel export. Install
[`Xero.TransactionsByTaxRate`](powerquery/Xero.TransactionsByTaxRate.pq) from
this checkout, then supply the exact organisation name and GST period you
expect. Leave the title rows and column headings in place.

```powerquery
let
    Source = Excel.Workbook(File.Contents("C:\exports\activity.xlsx"), null, true),
    Sheet = Source{[Item="Transactions by Tax Rate", Kind="Sheet"]}[Data]
in
    Xero.TransactionsByTaxRate(Sheet, "Example Orchard", #date(2026,7,1), #date(2026,9,30))
```

The function checks the 7 columns, day/month/year dates, numeric amounts in
whole cents, gross against GST plus net and all 3 section totals. It keeps
credits, repeated lines, excluded transactions and the original account text.
`SourceRow` locates the row in that workbook only. Keep the source file with
the results. Check the accounting basis, statement status and completeness
separately. The sheet cannot prove that an entire section is present.

Use **Transactions by BAS Field** for comparison only. A sale can appear under
both G1 and 1A. Appending those rows would count it twice.

### Ageing reports

The aged importers identify a summary footer by its position and shape. With
`HasSummaryFooter` omitted, they remove only the last 2 nonblank labelled
records when these are amount-bearing `Total` and `Percentage of total` rows.
A lone terminal row with either label requires explicit confirmation. Use
`Xero.AgedReceivables(path, true)` for a confirmed footer or
`Xero.AgedReceivables(path, false)` to retain those labels as contacts. Payables
takes this option third: `Xero.AgedPayables(path, true, false)` retains those
contacts and returns the `Section` column. Section headings and their identified
subtotals are still removed. Footer identification cannot authenticate an export
or reconcile its values.

## Draft evidence, requests and failure examples

The optional helpers use the existing verifier and fabricated sample. Give each
command a new output outside the checkout:

```powershell
./target/release/debtor-evidence draft samples/sample-aged-receivables-review.csv --output $env:TEMP/manifest-draft
./target/release/debtor-evidence review samples/sample-aged-receivables-review.csv --manifest samples/sample-aged-receivables-manifest.json --control samples/sample-aged-receivables-control.json --output $env:TEMP/debtor-review
./target/release/replay-aged-review --case all --output $env:TEMP/aged-replay.json
python tools/benchmark_aged_review.py --output $env:TEMP/aged-measurements.json
```

The draft records source metadata and its byte digest. Independent settings,
screen observations and footer identification remain blank, and the command
exits `2` for review. A person must supply and confirm those observations.
The review command writes the verifier's result and separate evidence requests
with an owner, source record and next action. It preserves duplicate contacts
and signed amounts; debtor decisions remain `REVIEW`. Its exits follow the
verifier: `0` for summary `PASS`, `2` for `REVIEW` and `1` for invalid input.
Output paths must resolve outside the checkout and must be new. Files are
created exclusively. If a later write fails, earlier evidence files remain for
inspection; the command does not promise an atomic evidence directory.

Replay exercises 12 success and failure cases through the actual verifier CLI,
checking statuses, messages and exits. Install `replay-aged-review` beside
`xero-aged-receivables`; the fabricated inputs are embedded in the replay binary.
The benchmark needs Python 3.14 or newer and measures the frozen Python reference
under `tests/differential/python_reference/`. Schema 1 includes Python allocation
tracing, so these results do not measure the Rust commands. It measures file loading,
validation, rendering and writing for 10, 1,000 and 10,000 fabricated zero-value
contacts. It reports 3 warm runs after a warm-up and one fresh process per
size. Python allocation tracing excludes other process memory, and filesystem
caching is uncontrolled. These measurements establish neither human time saved
nor a production performance guarantee.

## Install Power Query functions

For the observed Xero Account Transactions layout, use the
[CSV inspection and canonical conversion guide](docs/account-transactions-import.md).
It states the stable-ID evidence needed before conversion.

One `.pq` file per function. To load one into Excel:

1. Open the `.pq` file in any text editor (Notepad works) and copy all of it.
2. In Excel, open the **Data** tab, click **Get Data**, then **From Other Sources**, then **Blank Query**. The Power Query Editor window opens.
3. On the Power Query Editor's **Home** tab, click **Advanced Editor**.
4. Delete the placeholder text in the editor, paste the copied contents and click **Done**.
5. In the **Query Settings** pane on the right, type the file's name (for example `Xero.TrialBalance`) into the **Name** box. Other queries call the function by this exact name, so match it.
6. Click **Close & Load** on the **Home** tab to save it into the workbook.

Power BI is the same from step 3 onward: **Get Data**, **Blank Query**, then **Advanced Editor**.

| Function | Category | What it does |
|---|---|---|
| [`Xero.TransactionsByTaxRate`](powerquery/Xero.TransactionsByTaxRate.pq) | Xero | Load the Activity Statement tax rate worksheet and check each section against its gross, GST and net totals. |
| [`Xero.TrialBalance`](powerquery/Xero.TrialBalance.pq) | Xero | Parse a Xero TB CSV: skips metadata rows, picks the right Debit/Credit pair (plain pair = period movement, YTD pair = as-at balances; default returns as-at, `useYTD = false` for movement), drops Total row, splits account code as text (alphanumeric up to 10 chars with at least one digit, leading zeros survive). Handles 2 observed CSV layouts, a combined account cell (`Business Bank Account (090)`) and separate `Account Code` / `Account Name` columns, plus the Excel export saved as CSV (`Account Code`, `Account`, `Account Type`, `Debit - Year to date`, `Credit - Year to date` and a comparative column named for the prior date), whose labels are mapped onto the separate-column names before the pair is chosen |
| [`Xero.AgedReceivables`](powerquery/Xero.AgedReceivables.pq) | Xero | Parse a Xero Aged Receivables Summary CSV: skips metadata rows, finds the header by name (`Contact` or `Customer`, returned as `Contact`), identifies the terminal summary footer as described above and removes it and any section row (every amount cell blank) together with its `Total <section>` subtotal, keeps the contact key as text, and types every ageing bucket and the Total under a pinned en-AU culture (a blank cell is a genuine zero; any other cell that will not parse errors and names the column and the value). Every record from the header down must carry the same field count as the header: a present empty cell is valid, whilst a missing or extra field raises a named error instead of loading as a zero or being dropped. Buckets and Total come back as Xero exported them, so the bucket-to-total tie-out stays the caller's |
| [`Xero.AgedPayables`](powerquery/Xero.AgedPayables.pq) | Xero | The same contract on the payables side: header by name (`Contact`, `Supplier` or `Vendor`, returned as `Supplier`), the identified summary footer, section and section-subtotal rows removed (the observed export groups suppliers under `Aged Payables` and closes it with `Total Aged Payables`), supplier key forced to text, ageing buckets and Total typed under en-AU with the same blank-is-zero, matching-record-width and refuse-to-guess rules, and returned as exported |
| [`PaydaySuper.Report`](powerquery/PaydaySuper.Report.pq) | Close inputs | Load the fixed 18-column `payday-super-checker` report contract by header name. It keeps IDs as text, retains the producer's raw `verdict`, caveats, notes and unassessable range, types producer amounts without recalculating them, and returns the terminal provenance separately as metadata |
| [`Fx.PromoteHeaderAt`](powerquery/Fx.PromoteHeaderAt.pq) | Generic | Find-and-promote the real header row in any ledger export that buries it below title rows; errors clearly when the format changed |
| [`Fx.AUFinancialYear`](powerquery/Fx.AUFinancialYear.pq) | AU helpers | FY label, start, end for any date (1 July to 30 June); timezone-stamped values are read in AEST (+10), so an instant in the last 2 hours of 30 June in Perth (last 30 minutes in Adelaide/Darwin) lands in FY+1. Switching the zone alone does not move it: the value is still a `datetimezone`, which the helper converts back to +10. For a western or central state's local calendar, convert and then drop the offset yourself and pass the plain datetime in, `DateTimeZone.RemoveZone(DateTimeZone.SwitchZone(d, 8))` for Perth or `DateTimeZone.RemoveZone(DateTimeZone.SwitchZone(d, 9, 30))` for Adelaide and Darwin |
| [`Fx.ABNIsValid`](powerquery/Fx.ABNIsValid.pq) | AU helpers | ABN checksum validation (ATO weighting algorithm); checksum ≠ registered, so check ABN Lookup for status |

Test against [`samples/sample-xero-trial-balance.csv`](samples/sample-xero-trial-balance.csv) (combined layout), [`samples/sample-xero-trial-balance-columns.csv`](samples/sample-xero-trial-balance-columns.csv) (separate-column layout) and [`samples/sample-xero-trial-balance-excel-export.csv`](samples/sample-xero-trial-balance-excel-export.csv) (the Excel export saved as CSV). The first 2 are fabricated, balanced TBs carrying the same accounts and amounts in both shapes, plus both the period-movement and YTD (as-at) pairs so the pair selection gets exercised. The third carries the same accounts and as-at balances under the Excel export's labels with a comparative column and no period pair. The Excel export saved as CSV loads as the as-at pair, and `useYTD = false` refuses it. All 3 include a code-less `Rent (Sydney)` account: it must load with a null `AccountCode` and its full name intact.

The separate `Account Code` / `Account Name` column shape was observed in Xero's interactive Trial Balance CSV export on 20 August 2026. The Excel export labels were observed on Xero's Demo Company (AU) on 5 September 2026. The checked-in CSVs are fabricated fixtures, and their static and native acceptance checks establish parser behaviour for these 3 shapes only, not an official or stable Xero interactive-export schema. If Xero changes the interactive report or export UI, validate the parser with a fresh non-client export kept outside the repository before relying on it.

### Observed Xero export shapes (Demo Company (AU), 5 September 2026)

Facts read from the Excel exports of the Trial Balance and both aged summaries, which the fixtures and parsers now follow:

- Rows 1 to 3 are the report name, the organisation and the date line (`As at 30 June 2026` or `For the period ...`); row 4 is blank and row 5 is the header. A report with a subtitle (`Ageing by due date`) puts it in row 4 and the header in row 6.
- Every `Total` and subtotal row is a live `SUM` formula whose cached value is `0`. Excel recalculates it on open, and the parsers recompute rather than trust it, but pandas, openpyxl in data-only mode and any other reader that takes the cached value sees zero for every total. Save the file from Excel before handing it to such a reader, or drop the total rows, which these parsers already do.
- Account codes are text cells (`090` keeps its leading zero). Amounts are numbers stored to 4 decimal places; a nil debit or credit is an empty cell, not `0`. The trial-balance comparative column holds signed balances, debit positive.
- Zero ageing buckets export as `0`, not blank. The aged summaries end with `Total`, a blank row and `Percentage of total`; the payables summary also wraps its suppliers in an `Aged Payables` section row (amount cells blank) closed by `Total Aged Payables`.
- On 13 September 2026, the Trial Balance and both aged-summary export menus offered Excel, PDF and Google Sheets, with no CSV option. Export Excel, recalculate in Excel, then save the required worksheet as CSV UTF-8. Keep the original workbook and record this conversion; renaming an `.xlsx` file does not convert it.

The fresh Excel-to-CSV files were also loaded through the actual Power Query
functions on 13 September 2026. Trial Balance retained all 26 account rows and
the leading-zero code; aged receivables loaded without `Current`, and aged
payables loaded with it. Parsed totals agreed with the corresponding displayed
reports. This observation covers those settings, not every custom ageing layout.

An Aged Payables Summary can also contain an `Expense Claims` section. The
parser retains its detail rows, so the result is not a supplier-only population.
Use `Xero.AgedPayables(FilePath, true)` to append a nullable text `Section` column
carrying the source labels. Select `Section = "Aged Payables"` for suppliers and
`Section = "Expense Claims"` for claims. Rows before any section have null labels;
rows after a closing subtotal have empty labels until another section starts.
Treat both as unclassified and retain them for review. The one-argument call
keeps its existing columns; section labels and subtotals are still removed there.
Keep the original report and compare
its `Total Aged Payables` with the Accounts Payable control separately from
expense claims. Do not compare the combined grand total with Accounts Payable,
or deduplicate repeated contact names to force agreement. Any difference in the
expense-claim section remains a separate exception.

During the 13 September 2026 demo investigation, the expense-claim detail
repeated the same 2 invoice IDs 4 times each. Their individual amounts
matched the 2 postings in the control-account detail. This explains the
observed report difference, but does not authorise deduplication of names or
equal amounts in other exports. The summary CSV carries no stable invoice IDs.

These interactive reports do not supply the stable `AccountID` or both movement
and YTD pairs required by `xero-tb-csv.v1`. The adapter output is not the canonical
10-column input for Monthly Close or Workpaper Review Gate. Use the existing
API exporter for that contract; renaming headers or copying YTD into movement
would invent missing evidence.

After loading a TB, the first check is always a tie-out. Sum and subtract using decimal precision and require a difference strictly below half a cent:

```powerquery
Number.Abs(Value.Subtract(
    List.Sum(result[Debit], Precision.Decimal),
    List.Sum(result[Credit], Precision.Decimal),
    Precision.Decimal
)) < Currency.From("0.005")
```

The aged-summary and Payday Super adapters use `Currency.Type` (4 decimal places). Payday Super refuses amounts with more fractional digits rather than rounding producer evidence.

`PaydaySuper.Report` accepts the named, 18-column CSV producer contract from `payday-super-checker`; additional producer columns are ignored, but a renamed, missing or duplicate contract header raises an error. [`samples/sample-payday-super-report.csv`](samples/sample-payday-super-report.csv) is a wholly fabricated Payday Super report. It includes a leading-zero ID and a formula-like ID already escaped with an apostrophe so both remain text through the adapter.

The full-width terminal provenance record has `employee_id = NOTE`, provenance in `notes` and blank values in every other contract field. The function removes only that shape from the returned table and retains its `notes` value in table metadata as `PaydaySuperProvenance` (for example, `Value.Metadata(PaydaySuper_Report(path))[PaydaySuperProvenance]`). A contribution whose literal employee identifier is `NOTE` remains data when its contribution fields are populated. Ordinary table loads reject an absent, duplicate, non-terminal or empty-provenance record, a report with no contribution rows, and a CSV ending inside a quoted field without requiring the caller to inspect metadata. This includes malformed quoting in an otherwise ignored extra producer column. Every CSV record must contain the same number of fields as the header: a present empty trailing field is valid, whilst an absent field is malformed. The adapter does not convert `UNKNOWN` into exposure, derive a replacement verdict or recompute any amount: the raw `verdict` and every producer caveat, note and amount remain authoritative for professional review.

For the contracts that remain deliberately unimplemented, see [the close-input contract roadmap](docs/close-input-contract-roadmap.md). It separates the contracts that have shipped, this producer contract and the 2 Xero aged summary parsers above, from the MYOB-specific parsers still behind an evidence gate.

## VBA modules

Importable `.bas` source in [`vba/`](vba/). See [`vba/README.md`](vba/README.md) for encoding rules and contribution notes.

| Module | Platform | What it does |
|---|---|---|
| [`modWorkpaperFormat`](vba/modWorkpaperFormat.bas) | Windows and Mac Excel | Workpaper header block, reviewer sign-off line, accounting number format, freeze panes |
| [`modReconCompare`](vba/modReconCompare.bas) | Windows Excel only | Keyed 2-way recon between (key, amount) ranges with tolerance; duplicate keys summed; subledger versus GL pattern |
| [`modFormulaCompare`](vba/modFormulaCompare.bas) | Not recorded; native acceptance pending | Read-only formula and workbook-link comparison between 2 revisions; see [Formula changes between revisions](#formula-changes-between-revisions) |

`modReconCompare` late-binds `Scripting.Dictionary`, which only exists in the Windows scripting runtime. Mac Excel has no `Scripting.Dictionary` and no reference can supply it, so the module raises a clear error on Mac instead of failing mid-run. `modWorkpaperFormat` uses no `CreateObject` call and runs on both platforms.

To import a module into Excel:

1. If the ribbon has no **Developer** tab: click **File**, then **Options**, then **Customize Ribbon**, tick **Developer** in the right-hand list and click **OK**.
2. On the **Developer** tab, click **Visual Basic** (or press `Alt+F11`). The Visual Basic Editor opens.
3. In the Visual Basic Editor, click **File**, then **Import File...**, and pick the `.bas` file.
4. Close the Visual Basic Editor. Save the workbook with **File**, **Save As**, choosing **Excel Macro-Enabled Workbook (*.xlsm)** as the file type. A plain `.xlsx` save silently drops the module.

## What is tested where

Three layers check this repository, and each covers different ground:

- **CI (GitHub Actions, [`ci.yml`](../../.github/workflows/ci.yml))** runs the Rust test suite in `tests/` (`cargo test`, on Linux and Windows) on every push to `main` and on every pull request, with no Excel present. These are static source checks: they read the `.pq` and `.bas` files as text and pin the guards, constants and structures the docs promise. Covered: the M parsers' predicates, pair selection, header promotion and AEST conversion expressions; the VBA recon sheet-marker safety logic and protected-sheet guards; the accounting number format staying byte-identical across both modules; `.bas` files staying ASCII with CRLF endings; sample fixtures balancing and matching across both layouts; README sentences the tests quote; release archive determinism; and the PowerShell runner's own safety properties (portability, fabricated inputs only, COM cleanup). CI never executes M or VBA. [`standard-library-components.yml`](../../.github/workflows/standard-library-components.yml) lints and tests the Python tooling.
- **[`tools/native_excel_acceptance.ps1`](tools/native_excel_acceptance.ps1)** runs the Power Query functions for real. It evaluates 125 checks in Excel's actual Power Query engine: both fabricated trial-balance layouts, tax rate transactions, the fabricated Payday Super producer contract, financial-year boundaries, ABN validation, header promotion, and adverse and lazy-evaluation branches. The default run isolates the 98 core checks and 27 Payday Super checks in fresh child PowerShell and Excel processes; the Payday child uses 21 separate single-source queries across 20 fabricated files to avoid Excel's cross-source privacy/firewall composition boundary. The suite also preserves a quoted multiline field, materialises 500-, 5,000- and 10,000-contribution fabricated reports, and prints each measured refresh time. It needs Windows, Windows PowerShell 5.1+, desktop Excel with Power Query, and the `Microsoft.Mashup.OleDb.1` provider. It does not import or execute VBA. The aged-parser checks cover fixed decimal amounts, absent ageing buckets, invalid values, genuine `Total` contacts, explicit footer roles, missing contact labels and separate supplier and expense-claim sections.
- **Manual Excel run** is the only check for VBA behaviour end to end: importing the modules, running `modWorkpaperFormat`, `modReconCompare` and the `modFormulaCompare` cases against real worksheets, and confirming Mac behaviour (the recon module's platform error message). Nothing automated executes the macros.

## Principles

1. **Source as text.** M in `.pq` files, VBA in `.bas` files. Nothing lives only inside a binary workbook.
2. **Exports are hostile input.** Parsers find the header row instead of assuming row counts, force account codes to text and fail loudly when the format changed.
3. **No client data, ever.** Fixtures are fabricated and live in `samples/`. The `.gitignore` allowlists only the 10 reviewed fixture filenames, so a real export dropped into `samples/` stays blocked. Real exports stay outside any repo.

## Roadmap

See [the close-input contract roadmap](docs/close-input-contract-roadmap.md) for the evidence required before any MYOB parser is added; both Xero aged parsers shipped in v0.1.5 ahead of their evidence gate, which stays open until its own criteria are met. Other planned work: Office Scripts ports of the VBA modules and an auto-generated function catalogue.

## Related

[`australian-accounting-skills`](https://github.com/ryanduguid/australian-accounting-skills): Claude Code skills for AU public-practice workflows; its `xero-exports` skill pairs with these parsers.

[`xero-trial-balance-export`](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/xero-trial-balance-export): the API path for the same trial balance; use it when OAuth app access is on the table and skip the CSV cleanup entirely.

## Licence

Ryan Duguid's code is licensed under [AGPL-3.0-or-later](LICENSE) with [section 7(b) attribution terms](NOTICE).

Review outputs like any workpaper input. Xero and MYOB are trademarks of their respective owners.

Versions released before this change keep the licences they were released with, including any future grants under those terms.

## Author

Ryan Duguid, accountant in Newcastle NSW, provisional member of Chartered Accountants ANZ.
