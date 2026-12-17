// Xero.TransactionsByTaxRate
// Pass the unpromoted [Data] table from the Activity Statement workbook.
// SourceRow locates a row in this export only. It is not a transaction ID.
let
    TransactionsByTaxRate = (Sheet as table, Organisation as text, PeriodStart as date, PeriodEnd as date) as table =>
        let
            rows = List.Buffer(Table.ToRows(Sheet)),
            title = (value) => {value, null, null, null, null, null, null},
            dateLabel = (d) => Date.ToText(d, "d MMMM yyyy", "en-AU"),
            period = "For the period " & dateLabel(PeriodStart) & " to " & dateLabel(PeriodEnd),
            headers = {"Date", "Account", "Reference", "Details", "Gross", "GST", "Net"},
            expected = {title("Transactions by Tax Rate"), title(Organisation), title(period), title(null), headers},
            indices = if Text.Trim(Organisation) = "" or PeriodStart > PeriodEnd
                    or List.FirstN(rows, 5) <> expected then
                    error "Check the Transactions by Tax Rate sheet, organisation, period and columns"
                else List.Buffer(List.Select(List.Numbers(5, List.Count(rows) - 5),
                    each List.NonNullCount(rows{_}) > 0)),
            row = (i) => rows{indices{i}},
            isHeading = (r) => r{0} is text and Text.Trim(r{0}) <> ""
                and not Text.StartsWith(r{0}, "Total ") and r = title(r{0}),
            starts = List.Buffer(List.Select(List.Positions(indices), each isHeading(row(_)))),
            labels = List.Transform(starts, each row(_){0}),

            amounts = (r, n) => List.Transform(List.Skip(r, 4), each
                if _ is number and Number.Round(_, 2) = _ then Currency.From(_)
                else error Error.Record("Amount", "Expected a numeric amount in whole cents", n)),
            detail = (i, rate) =>
                let
                    r = row(i),
                    n = indices{i} + 1,
                    d = Date.FromText(r{0}, [Format="dd/MM/yyyy", Culture="en-AU"]),
                    a = amounts(r, n)
                in
                    if d = null or d < PeriodStart or d > PeriodEnd
                        or not (r{1} is text) or Text.Trim(r{1}) = ""
                        or not (r{2} is nullable text) or not (r{3} is nullable text)
                        or Value.Add(a{1}, a{2}, Precision.Decimal) <> a{0} then
                        error Error.Record("Transaction", "Check date, account, text and gross = GST + net", n)
                    else {n, rate, d, r{1}, r{2}, r{3}} & a,
            readSection = (k) =>
                let
                    first = starts{k},
                    last = (starts{k + 1}? ?? List.Count(indices)) - 1,
                    rate = labels{k},
                    footer = row(last),
                    lines = List.Buffer(List.Transform(List.Numbers(first + 1, last - first - 1),
                        each detail(_, rate))),
                    totals = List.Transform({6..8}, (col) =>
                        List.Sum(List.Transform(lines, each _{col}), Precision.Decimal))
                in
                    if last - first < 2 or List.FirstN(footer, 4) <> {"Total " & rate, null, null, null}
                        or totals <> amounts(footer, indices{last} + 1) then
                        error Error.Record("Subtotal", "Missing or inconsistent tax rate subtotal", rate)
                    else lines,
            // Force every section's checks even when a caller requests only the first row.
            sections = List.Buffer(List.Transform(List.Positions(starts), readSection)),
            data = if List.First(starts, null) <> 0 or not List.IsDistinct(labels)
                    or List.Sum(List.Transform(sections, List.Count)) = 0 then
                    error "Expected distinct tax rate sections with no ungrouped rows"
                else List.Combine(sections),
            result = Table.FromRows(data, {"SourceRow", "TaxRate"} & headers)
        in
            Table.TransformColumnTypes(result, {
                {"SourceRow", Int64.Type}, {"TaxRate", type text}, {"Date", type date},
                {"Account", type text}, {"Reference", type text}, {"Details", type text},
                {"Gross", Currency.Type}, {"GST", Currency.Type}, {"Net", Currency.Type}
            }, "en-AU")
in
    TransactionsByTaxRate
