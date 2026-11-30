# Statement tie-out

`close-control statement` reads one account's bank statement, as its rows were
printed, and checks that its own figures are consistent: each line carries the
running balance forward, each page closes where its lines end and each page
opens where the page before closed. Given the statement's opening and closing
balances from another source, it also checks that the first page opens and the
last page closes at them. It reads a local file, writes JSON to standard output
and changes nothing unless `--output` is given. It exits `0` for `PASS`, `2`
for `REVIEW` and `1` for malformed input or options.

From the component's source:

```text
cargo run --locked --release --bin close-control -- statement --statement examples/statement.csv --currency AUD
```

The fabricated statement holds 2 pages of October 2026 lines. The command
exits `2` and lists a supplier payment of $1,245.00 after which the running
balance fell by $1,425.00, so the stated balance is $180.00 below the one the
line gives. Later lines carry the stated balance forward and are not listed
again.

## Supply the statement

```text
Account,Page,Kind,Date,Description,Amount,Balance,Currency
```

- Every row is for one `Account` in the `--currency` declared.
- Each page is an `OPENING` row, its `LINE` rows and a `CLOSING` row, in that
  order. Pages run from 1 with none missing.
- `OPENING` and `CLOSING` rows carry a `Balance` and a blank `Amount`. A `LINE`
  carries its signed `Amount`, deposits positive and withdrawals negative, and
  the running `Balance` printed beside it.
- Rows are in printed order, so `Date` never goes backwards.

A statement that breaks these rules is refused rather than reviewed, with the
row named.

## What it lists

| Code | When |
| --- | --- |
| `STATEMENT_RUNNING_BREAK` | A line's `Balance` is not the balance above it plus its `Amount`. |
| `STATEMENT_CLOSING_BREAK` | A page's closing balance is not the balance its last line reached. |
| `STATEMENT_PAGE_BREAK` | A page opens at a balance other than the previous page's closing balance. |
| `STATEMENT_STATED_OPENING_BREAK` | Page 1 opens at a balance other than `--opening`. |
| `STATEMENT_STATED_CLOSING_BREAK` | The last page closes at a balance other than `--closing`. |

Each finding gives the row, page, date, the expected and stated balances and
their difference. The next row is checked against the stated balance, so each
broken equation is listed once. One mistyped balance can break 2: its own line
and the row after it.

Amounts are exact to the cent, with no tolerance. A negative zero (`-0.00`) in
an `Amount`, a `Balance`, `--opening` or `--closing` is refused rather than
read as zero.

## Write a Xero CSV bank statement

With `--output DIRECTORY`, a statement that passes is also written to
`DIRECTORY/xero-statement.csv` for Xero's CSV bank statement import:

```text
Date,Amount,Description
03/10/2026,120.00,Customer receipt
```

Each `LINE` row becomes one row, its date as DD/MM/YYYY and its signed amount
in one column; opening and closing balances and the account are left out, as
Xero asks. A description starting with `=`, `+`, `-` or `@` gains a leading
apostrophe so that a spreadsheet does not run it; Xero imports that apostrophe
as text, so the bank line shows it (`'-TRANSFER`). Choose DD/MM/YYYY if Xero
asks for the date format.

The directory must be new and outside version control. This is checked before
the statement is read, whatever the result, so an existing directory (an
earlier run's included), a file or a link at that path, or a directory inside
a checkout, exits `1` and nothing is reviewed. A statement that lists any
finding is not written, and the JSON's `xero_csv` is `null`; otherwise
`xero_csv` names the file. A statement with no lines is reviewed as usual and
exits by its result, but nothing is written, as Xero has nothing to import.
Whenever no file is written, `xero_csv_note` says why; otherwise it is
`null`. Without `--output` the JSON has neither `xero_csv` nor
`xero_csv_note`. A statement that passes with 100,000 lines or more (Xero
imports at most 100,000 rows) is refused with exit `1` and nothing written;
one with findings exits `2` as above.

The file is written under a temporary name and renamed into place, so an
interrupted run never leaves a partly written `xero-statement.csv`. A run
killed between the 2 steps can leave an empty `xero-statement.csv` beside the
temporary file; the directory then exists, so the next run into it is
refused.

## Limits

- A statement whose figures tie shows that they are arithmetically consistent,
  not that the statement is genuine, complete or matches the bank's records.
- The command does not match statement lines to the ledger; see bank
  reconciliation for that.
- Pages missing from the end of the statement are detected only when
  `--closing` gives the closing balance from another source. A line whose
  amount and balance were both altered by the same figure is not detected.
