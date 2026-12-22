# Close-input contract roadmap

This page holds the plan for 1 trial balance format across the close commands,
then the contracts and evidence gates for the toolkit's report parsers.

## One trial balance format

State at 23 December 2026, Monthly Close Controls 1.8.0 and Workpaper Review
Gate 1.4.1. The shared format is
[`xero-tb-csv.v1`](../../../contracts/xero-trial-balance-v1/README.md).

| Command | Reads `xero-tb-csv.v1` | Trial balance columns it requires |
| --- | --- | --- |
| `close-control review` | Yes | The contract's 10 columns |
| `review-ready gate` | Yes | The contract's 10 columns |
| `close-control health-check` | No, exits `1` | `AccountCode`, `AccountName`, `OpeningBalance`, `Debit`, `Credit`, `ClosingBalance` |
| `close-control schedule-tieout` | No, exits `1` | `AccountCode`, `ClosingBalance` |

Next steps, for `health-check` and `schedule-tieout`:

1. Accept `xero-tb-csv.v1` as a second header set. Closing is
   `YTDDebit - YTDCredit`; opening is closing less `Debit - Credit`.
2. Refuse a blank or duplicate `AccountCode` in that format. Both commands
   match accounts by code, but the contract's key is `Tenant` plus `AccountID`,
   and it allows a blank code.
3. Keep the older headers working, for trial balances that do not come from
   Xero.

Acceptance: both commands accept the contract's `passing.csv` and refuse
`failing_movement.csv` and `failing_ytd.csv`; a blank or duplicate code is
refused with its row; and files with the older headers give the same results as
before. The joined conformance tests run all 3 contract files through both
commands.

## Payday Super report

`PaydaySuper.Report` is intentionally limited to the documented 18-column
producer contract emitted by `payday-super-checker`. Its checked-in sample is
fabricated. It is not a Xero or MYOB export parser, and it does not make an
accounting, legal or exposure decision.

## Contracted parsers

- `PaydaySuper.Report`: Fixed 18-column CSV producer contract emitted by `payday-super-checker`.
- `Xero.AgedReceivables`: Xero aged receivables summary Excel export saved as CSV. Returns the bucket and Total columns as exported, drops the summary total row, and coerces contact keys to text. The bucket-to-total tie-out is the caller's, not this query's.
- `Xero.AgedPayables`: Xero aged payables summary Excel export saved as CSV. Returns the bucket and Total columns as exported, drops the summary total row, and coerces supplier keys to text. The bucket-to-total tie-out is the caller's, not this query's. Pass `true` as the second argument to preserve source labels in an added `Section` column; the default columns remain unchanged. Expense-claim detail remains in the output when the source includes that section; see the README's separate control-account checks.

## Evidence gate: observed Xero aged receivables/payables

`Xero.AgedReceivables` and `Xero.AgedPayables` shipped in `v0.1.5` ahead of
this gate. On 5 September 2026 the Excel exports of both summaries were
observed on Xero's Demo Company (AU), and both parser headers now name that
mode and date. The fixtures carry the observed shape: title rows ending in
`Ageing by due date`, bucket labels `< 1 Month`, `1 Month`, `2 Months`,
`3 Months`, `Older` and `Total` with a leading `Current` column, the trailing
`Percentage of total` row, and on the payables side an `Aged Payables`
section row closed by a `Total Aged Payables` subtotal; the static checks
parse them through the same drop rules the M applies. On 13 September 2026,
fresh Excel exports saved as CSV UTF-8 were loaded through both functions in
desktop Excel. Receivables without `Current` and payables with `Current` agreed
with their displayed report totals. The menus offered no direct CSV export.
The native acceptance runner calls both functions with fabricated fixed-decimal
and missing-header cases, and tests section preservation in payables. Other
ageing periods, currencies and grouping options remain unverified. The
requirement below applies to any additional supported layout.

Before supporting another Xero aged summary layout, collect a fresh,
non-client interactive export outside this repository and record only the
minimum non-sensitive shape evidence needed for a fabricated fixture. Establish
the exact header names, title rows, ageing-bucket labels, sign convention,
currency treatment, contact/reference fields, totals and report-date semantics.

Do not infer a schema from a trial balance export, the Xero API, screenshots,
help articles or a differently configured report. The parser must name
the observed export mode and date, accept headers by name, preserve source
values, reject a changed shape clearly, and add fabricated static plus native
Excel acceptance cases before it is documented as supported.

## Remaining evidence gate: MYOB-specific parsers

MYOB-specific parsers follow only after an independently observed MYOB export
is available. Treat each MYOB product, report and export mode as a separate
contract: do not reuse Xero assumptions or label an unobserved layout as MYOB
support. Use the same fabricated-fixture, named-header, hostile-input and
native-engine acceptance requirements as the Xero gate.

The first MYOB contract is now scoped: `MYOB.AgedReceivables` against MYOB
Business (Pro), Excel report export. Product decision, export-mode constraints,
contract skeleton v0.1 and the observation checklist live in
[myob-business-aged-receivables-discovery.md](myob-business-aged-receivables-discovery.md).
No parser exists; the gate stays closed until a real observation fills the
'to observe' entries.

## Boundaries that remain in force

- Keep actual client exports outside the repository; commit fabricated samples
  only.
- Preserve source status, verdicts, caveats, notes, identifiers and amounts.
  Any reconciliation, materiality or close decision remains a human review.
- Do not add OAuth, network calls, Excel automation, write-back or cross-repo
  runtime dependencies to an input adapter.
