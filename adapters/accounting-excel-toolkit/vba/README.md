# VBA modules

Source lives here as importable text, never only inside a binary workbook. GitHub can render, diff and review text; it can't see inside an `.xlsm`.

The VBE exports 3 text formats and reads all 3 back: `.bas` for a standard module, `.cls` for a class module, `.frm` for a form. Today this folder holds 3 `.bas` modules, but the tooling covers all 3 formats so a class or form dropped in here is checked from the moment it lands. The `.frx` companion a form export also writes is binary by design and is left alone.

## Import

1. Open the VBA editor (`Alt+F11`)
2. File > Import File... > pick the module
3. Save the workbook as `.xlsm`

The VBE reads that source as system ANSI, not UTF-8, and offers no encoding
choice on import. Keep it pure ASCII with CRLF line endings so the read is
lossless: an em dash or a smart quote in a comment arrives as mojibake.
`.gitattributes` pins `*.bas`, `*.cls` and `*.frm` to CRLF. Run
`cargo run --locked --release --bin check-vba-encoding` from the adapter directory
to check the encoding, the line endings and the
absence of a BOM across the whole folder, subdirectories included.

All 3 modules are self-contained: no library references to add (`modReconCompare` late-binds `Scripting.Dictionary`). That binding also pins `modReconCompare` to Windows Excel. Mac Excel has no `Scripting.Dictionary` and no reference can supply it. `modWorkpaperFormat` runs on both.

## Modules

| Module | What it does |
|---|---|
| `modWorkpaperFormat` | Standard workpaper header block, reviewer sign-off line, accounting number format, freeze panes |
| `modReconCompare` | Keyed 2-way reconciliation between 2 (key, amount) ranges with tolerance; subledger versus GL pattern. It replaces only a prior result sheet that it marked itself; a user-created sheet named `Recon Result` is left untouched and the macro stops with instructions |
| `modFormulaCompare` | Read-only comparison of formulas and workbook links between 2 equally shaped ranges in 2 workbook revisions; reports removed, added and changed formulas and new workbook links, and writes nothing |

## Opening `exceptions.csv` and exported CSVs in Excel

When bringing `exceptions.csv` or other exported CSV registers into an Excel workpaper (for example, before running `modReconCompare`), treat raw CSV files as untrusted text rather than double-clicking them open:

- **Prevent identifier coercion.** Double-clicking a CSV triggers Excel's automatic type inference, which strips leading zeroes from account, ABN, BSB and invoice identifiers, turns long numeric strings into scientific notation and converts date-like codes into dates. Import via Power Query (`Data -> From Text/CSV`), disable automatic type detection (or remove the auto-generated `Changed Type` step before setting types) and assign `Text` explicitly to identifier columns; converting an already coerced column back to `Text` cannot recover lost leading zeroes or precision. Avoid `SUMIFS`, `COUNTIFS` and `AVERAGEIFS` on text identifiers, because they coerce numeric-looking text criteria (for example, `'0100'` matching `100`): use `SUMPRODUCT(--(range=key))` to count matches, `SUMPRODUCT(--(range=key), values)` to sum matches, `AVERAGE(FILTER(values, (range=key)*ISNUMBER(values)))` (with explicit handling where no numeric matches exist) to average matches, and `XLOOKUP` only for unique-key lookups (since it returns the first match); wrap comparisons in `EXACT(range, key)` where case matters.
- **Guard against formula injection whilst preserving raw evidence.** Untrusted CSV fields starting with `=`, `+`, `-` or `@` can execute as formulas in Excel, and leading tabs or carriage returns are injection-risk characters; ordinary CSV quoting alone does not prevent formula injection. Keep the original CSV unmodified for audit trails and SHA-256 hash verification, and generate a separate spreadsheet-safe sanitised copy before opening in Excel, operating on parsed CSV fields whilst preserving legitimate negative monetary amounts and identifier semantics.
- **Reconcile independently.** Do not rely on AI-drafted summary narratives or unverified Excel coercions. Reconcile exception counts and dollar totals in your workbook back to the deterministic CLI output or source register before sign-off.

## Contributing your own

Export a module as text before committing: right-click the module in the VBE → Export File… Keep `Option Explicit` on and note any required references in the module header comment. Run `cargo run --locked --release --bin check-vba-encoding` from the adapter directory before you commit; the VBE exports UTF-8 when a comment contains a non-ASCII character, and that file will not import back cleanly.
