// Xero.AgedPayables
// Parse a Xero Aged Payables Summary CSV export into a typed table.
//
// Accepts the standard Xero Aged Payables Summary export shape.
// The header row is detected by finding the row starting with "Contact", "Supplier", or "Vendor".
// Metadata rows above the header (report title, entity name, as-at date, ageing basis)
// are safely measured and skipped without collapsing the table width.
//
// Observed export: Xero Excel export of the Aged Payables Summary for the
// Demo Company (AU), 5 September 2026, saved as CSV. Title rows are the report
// name, the organisation, "As at <date>" and "Ageing by due date", then a blank
// row, then the header. Bucket labels are "< 1 Month", "1 Month", "2 Months",
// "3 Months", "Older" and "Total", with a leading "Current" column when the
// as-at date leaves anything not yet due. Zero buckets export as 0, not blank.
// The 13 September 2026 menu offered Excel, PDF and Google Sheets, with no CSV.
//
// Key contract rules:
//   1. Supplier identifier is forced to text so leading zeros and punctuation survive.
//   2. Ageing buckets and Total columns use fixed decimal Currency.Type
//      (4 decimal places) under a pinned en-AU culture. A blank cell is a genuine zero; any other cell that will not
//      parse raises an error naming the column and the value, instead of
//      loading as 0.
//   3. Only the identified terminal footer is excluded. Omitted HasSummaryFooter
//      infers a Total/Percentage pair; lone terminal labels require true or false.
//   4. Bucket and Total columns are returned as Xero exported them. This query
//      does not tie row buckets to the exported Total, so check it yourself:
//      use List.Sum and Value.Subtract with Precision.Decimal, then require
//      an absolute difference strictly below Currency.From("0.005").
//   5. Negative balances (supplier credit notes and prepayments) are preserved as signed numbers.
//   6. IncludeSection=true appends the source Section label for separate
//      supplier and expense-claim controls. Missing labels stay null/empty.
//      The default keeps the existing output columns. Repeated rows remain.
//
// Usage: Xero.AgedPayables("C:\exports\aged-payables-2026-06-30.csv")
let
    AgedPayables = (FilePath as text, optional IncludeSection as nullable logical, optional HasSummaryFooter as nullable logical) as table =>
        let
            fileBinary = Binary.Buffer(File.Contents(FilePath)),
            lines = Lines.FromBinary(fileBinary, null, null, 65001),
            headerLines = List.Select(
                lines,
                each Text.StartsWith(Text.TrimStart(_), "Contact,")
                    or Text.StartsWith(Text.TrimStart(_), "Supplier,")
                    or Text.StartsWith(Text.TrimStart(_), "Vendor,")
                    or Text.Trim(_) = "Contact"
                    or Text.Trim(_) = "Supplier"
                    or Text.Trim(_) = "Vendor"
            ),
            headerLine =
                if List.IsEmpty(headerLines) then
                    error Error.Record(
                        "Xero.AgedPayables",
                        "Header row not found",
                        "No line has ""Contact"", ""Supplier"", or ""Vendor"" as its first field: not a Xero Aged Payables export, or the format changed."
                    )
                else
                    List.First(headerLines),
            firstField = Text.Trim(List.First(Text.Split(headerLine, ","))),
            // Csv.Document takes every record's width from Columns alone: a
            // short record is padded with nulls, so a contact row whose Total
            // field has gone missing loads as a genuine zero, and an extra
            // field is dropped without a word. Frame the records with the
            // engine's CSV quote rules and measure each one from the header
            // down, the same width check PaydaySuper.Report makes.
            csvText = Text.TrimStart(
                Text.FromBinary(fileBinary, TextEncoding.Utf8),
                {Character.FromNumber(65279)}
            ),
            QuoteCharacter = Character.FromNumber(34),
            recordTable = Table.Buffer(Table.SelectRows(
                Table.AddIndexColumn(
                    Table.FromList(
                        Lines.FromText(csvText, QuoteStyle.Csv, false),
                        Splitter.SplitByNothing(),
                        {"RecordText"},
                        null,
                        ExtraValues.Error
                    ),
                    "RecordNumber",
                    1,
                    1,
                    Int64.Type
                ),
                // A blank line separates the observed sections and carries no
                // fields to check.
                each Text.Trim([RecordText]) <> ""
            )),
            recordWidth = (recordText as text, recordNumber as number) as number =>
                if not Text.Contains(recordText, QuoteCharacter) then
                    1 + Text.Length(recordText) - Text.Length(Text.Replace(recordText, ",", ""))
                else
                    let
                        attempt = try Csv.Document(
                            Text.ToBinary(recordText, TextEncoding.Utf8),
                            [Delimiter = ",", Encoding = 65001, QuoteStyle = QuoteStyle.Csv]
                        ),
                        parsed = if attempt[HasError] then
                            error Error.Record(
                                "Xero.AgedPayables",
                                "Malformed export row",
                                "CSV record " & Text.From(recordNumber) & " is not valid CSV."
                            )
                            else attempt[Value]
                    in
                        if Table.RowCount(parsed) = 1 then Table.ColumnCount(parsed)
                        else error Error.Record(
                            "Xero.AgedPayables",
                            "Malformed export row",
                            "CSV record " & Text.From(recordNumber)
                                & " did not parse as exactly one record."
                        ),
            isHeaderRecord = (recordText as text) as logical =>
                Text.StartsWith(Text.TrimStart(recordText), firstField & ",")
                    or Text.Trim(recordText) = firstField,
            headerRecordNumbers = Table.SelectRows(
                recordTable,
                each isHeaderRecord([RecordText])
            )[RecordNumber],
            headerRecordNumber =
                if List.IsEmpty(headerRecordNumbers) then
                    error Error.Record(
                        "Xero.AgedPayables",
                        "Header row not found",
                        "Header line detected in raw text but not in the framed CSV records: format changed."
                    )
                else
                    List.Min(headerRecordNumbers),
            headerWidth = recordWidth(
                Table.SelectRows(recordTable, each [RecordNumber] = headerRecordNumber){0}[RecordText],
                headerRecordNumber
            ),
            firstBadRecord = Table.FirstN(
                Table.SelectRows(
                    Table.AddColumn(
                        Table.SelectRows(recordTable, each [RecordNumber] > headerRecordNumber),
                        "Width",
                        each recordWidth([RecordText], [RecordNumber]),
                        Int64.Type
                    ),
                    each [Width] <> headerWidth
                ),
                1
            ),
            columnCount =
                if Table.IsEmpty(firstBadRecord) then
                    headerWidth
                else
                    let bad = firstBadRecord{0} in
                        error Error.Record(
                            "Xero.AgedPayables",
                            "Record width does not match the header",
                            "CSV record " & Text.From(bad[RecordNumber]) & " has "
                                & Text.From(bad[Width]) & " fields; the header has "
                                & Text.From(headerWidth)
                                & ". A missing field is not a blank amount and an extra field is not"
                                & " nothing, so the export is refused instead of read as a zero."
                        ),
            Raw = Csv.Document(
                fileBinary,
                [
                    Delimiter = ",",
                    Columns = columnCount,
                    Encoding = 65001,
                    QuoteStyle = QuoteStyle.Csv,
                    ExtraValues = ExtraValues.Error
                ]
            ),
            Indexed = Table.AddIndexColumn(Raw, "__idx", 0, 1, Int64.Type),
            HeaderMatches = Table.SelectRows(
                Indexed,
                each Text.Trim(Text.From([Column1] ?? "")) = firstField
            )[__idx],
            HeaderIdx =
                if List.IsEmpty(HeaderMatches) then
                    error Error.Record(
                        "Xero.AgedPayables",
                        "Header row not found",
                        "Header line detected in raw text but not in the parsed CSV: format changed."
                    )
                else
                    List.Min(HeaderMatches),
            Sliced = Table.RemoveFirstN(Raw, HeaderIdx),
            PromotedRaw = Table.PromoteHeaders(Sliced, [PromoteAllScalars = true]),
            requiredBuckets = {"< 1 Month", "1 Month", "2 Months", "3 Months", "Older", "Total"},
            Promoted = if List.ContainsAll(Table.ColumnNames(PromotedRaw), requiredBuckets) then
                PromotedRaw
                else error Error.Record("Xero.AgedPayables", "Missing ageing buckets", "The export must contain every ageing bucket and Total."),
            cols = Table.ColumnNames(Promoted),
            supplierCol = if List.Contains(cols, "Supplier") then "Supplier" else if List.Contains(cols, "Vendor") then "Vendor" else cols{0},
            // Identify amount columns (all columns except the supplier column)
            amountCols = List.Difference(cols, {supplierCol}),
            // Observed Xero Excel export (Demo Company (AU), 5 September
            // 2026): the payables summary opens its supplier rows with a
            // blank row and an "Aged Payables" section row whose amount
            // cells are all blank, closes them with "Total Aged Payables",
            // then carries the "Total" row, a blank row and a "Percentage
            // of total" row. A section is any row with every amount cell
            // blank; only "Total " & that name is dropped as a subtotal, so
            // a supplier called "Total Tools Trade Card" still loads.
            supplierOf = (row as record) as text =>
                Text.Trim(Text.From(Record.Field(row, supplierCol) ?? "")),
            isSectionRow = (row as record) as logical =>
                List.AllTrue(
                    List.Transform(
                        amountCols,
                        each Text.Trim(Text.From(Record.Field(row, _) ?? "")) = ""
                    )
                ),
            // A label alone does not identify a footer or a contact.
            IndexedPromoted = Table.Buffer(Table.AddIndexColumn(Promoted, "__agedRow", 0, 1, Int64.Type)),
            MissingLabels = Table.SelectRows(IndexedPromoted, each supplierOf(_) = "" and not isSectionRow(_)),
            Validated = if Table.IsEmpty(MissingLabels) then IndexedPromoted else
                error Error.Record("Xero.AgedPayables", "Missing supplier label",
                    "An amount-bearing record has no supplier label. Fix the export before loading."),
            Labelled = Table.SelectRows(Validated, each supplierOf(_) <> ""),
            tail = Table.LastN(Labelled, 2),
            last = if Table.IsEmpty(tail) then null else Table.Last(tail),
            prior = if Table.RowCount(tail) = 2 then Table.First(tail) else null,
            lastLabel = if last = null then "" else Text.Lower(supplierOf(last)),
            priorLabel = if prior = null then "" else Text.Lower(supplierOf(prior)),
            paired = lastLabel = "percentage of total" and priorLabel = "total"
                and not isSectionRow(prior) and not isSectionRow(last),
            loneTotal = lastLabel = "total" and not isSectionRow(last),
            footerRows = List.Buffer(
                if HasSummaryFooter = false then {}
                else if paired then {prior[__agedRow], last[__agedRow]}
                else if HasSummaryFooter = true and loneTotal then {last[__agedRow]}
                else if HasSummaryFooter = true or lastLabel = "total"
                    or lastLabel = "percentage of total" then
                    error Error.Record("Xero.AgedPayables", "Ambiguous summary footer",
                        "Confirm the terminal row role. Pass HasSummaryFooter=true for a footer or false for contacts.")
                else {}),
            sectionSubtotals = List.Buffer(List.Transform(
                List.Select(
                    Table.Column(Table.SelectRows(Validated, each isSectionRow(_)), supplierCol),
                    each Text.Trim(Text.From(_ ?? "")) <> ""
                ),
                each "Total " & Text.Trim(Text.From(_))
            )),
            // Fill source labels down before dropping structural rows. An
            // empty string closes a section at its subtotal; unlike null it
            // is not filled from the preceding section.
            WithSection = if IncludeSection ?? false then
                Table.FillDown(
                    Table.AddColumn(Validated, "Section", each
                        let val = supplierOf(_) in
                            if isSectionRow(_) and val <> "" then val
                            else if List.Contains(sectionSubtotals, val)
                                or List.Contains(footerRows, [__agedRow]) then ""
                            else null,
                        type nullable text),
                    {"Section"}
                )
                else Validated,
            // Drop blank, section, identified subtotal and confirmed footer rows
            Filtered = Table.SelectRows(
                WithSection,
                each let val = supplierOf(_) in
                    val <> ""
                    and not isSectionRow(_)
                    and not List.Contains(footerRows, [__agedRow])
                    and not List.Contains(sectionSubtotals, val)
            ),
            // Culture pinned to en-AU, the same rule Xero.TrialBalance's
            // parseAmount follows: an unpinned parse follows the machine
            // locale, where de-DE reads "15234.50" as 1523450. Blank cells
            // are genuine zeros; anything else that will not parse - "TBC",
            // "#REF!", or a bracketed negative such as "(150.00)" the culture
            // does not read - errors loudly, naming the column and the cell,
            // instead of becoming a 0 that ties the row's buckets to a 0
            // Total. No parsing beyond what Xero.TrialBalance already does is
            // attempted here.
            parseAmount = (columnName as text) =>
                (raw) =>
                    let t = Text.Trim(Text.From(raw ?? "")) in
                        if t = "" then 0
                        else
                            try Currency.From(t, "en-AU")
                            otherwise error Error.Record(
                                "Xero.AgedPayables",
                                "Amount is not a number",
                                "Column """ & columnName & """ cell """ & t & """ won't parse as a number. Fix the export before loading."
                            ),
            // Transform types. A named parameter, not a nested each: an inner
            // each's _ shadows the outer one, so the column name the error
            // message reports would be unreachable from inside the transform.
            TransformOps = List.Transform(
                amountCols,
                (columnName as text) => {columnName, parseAmount(columnName), Currency.Type}
            ) & {{supplierCol, each Text.Trim(Text.From(_ ?? "")), type text}},
            Typed = Table.TransformColumns(Table.RemoveColumns(Filtered, {"__agedRow"}), TransformOps),
            // Rename supplier column to canonical "Supplier" if needed
            Renamed = if supplierCol <> "Supplier" then Table.RenameColumns(Typed, {{supplierCol, "Supplier"}}) else Typed
        in
            Renamed
in
    AgedPayables
