# Local-file monthly close loop

This checkout does not connect to Xero. There is no OAuth step, token file, or live ledger call.

The loop is 2 local commands over fabricated trial-balance CSVs that share the 10-column contract:

```text
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
```

1. `close-control review` in this package, pointed at the co-located gateway's same-financial-year sample pair.
2. `elizabeth-anne-alexander evaluate` in [Xero Ledger Review Gate](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/elizabeth-anne-alexander), still pointed at **that package's bundled** `samples/` context. Do not pass this package's `examples/` as `--context`.

From `packages/monthly-close-control-plane`, install and run the driver on Windows or Linux.

```text
cargo install --locked --path . --features tools --bin close-control-loop
close-control-loop
```

The driver uses the sibling `elizabeth-anne-alexander` package by default. For a separate checkout, run `close-control-loop --gateway-root PATH` or set `ELIZABETH_ANNE_ALEXANDER_ROOT`. An explicit path takes precedence.

Each stage uses the executable on PATH when installed. Otherwise Cargo runs it in its own crate directory. The gateway writes `build/gateway-tb-loop` below the monthly package for an installed executable and below the gateway package for a Cargo run.

On Windows, `.\examples\close-loop.ps1` accepts `-GatewayRoot`. It starts the installed driver when available. With the driver absent it runs each installed engine directly or invokes Cargo in that engine’s crate directory. A populated Cargo target directory therefore preserves the same output locations. An installation with both original commands can use the script without a Rust toolchain. On Linux, `cargo run --locked --release --features tools --bin close-control-loop` runs the source directly. [Windows script](close-loop.ps1)

## Why the Varrock June/July files cannot feed the gateway

This repo's quick-demo pair is the wrong pair for the gateway step:

- `examples/prior_trial_balance.csv` is Varrock Ventures Pty Ltd at 30 June 2026
- `examples/current_trial_balance.csv` is Varrock Ventures Pty Ltd at 31 July 2026

Those dates straddle the Australian financial-year reset on 1 July. Close-control will still write a pack, and it will raise `financial_year_reset` because YTD figures restart. The gateway **refuses** a current/prior pair in different financial years (unless they are the same calendar day and month, for a year-on-year comparison). Feeding it the Varrock files would not be a variance review; it would be a blocked run.

The gateway also does not take arbitrary CSV paths as `--context`. `evaluate` resolves `--context`, `--request`, and `--policy` against data bundled inside the installed package. Those bundled manifests already name the May/June Demo Entity samples. Pointing `--context` at close-control `examples/` is unsupported.

Use the gateway's same-FY pair instead:

| Role | File | ReportDate |
| --- | --- | --- |
| Current | `elizabeth_anne_alexander/samples/inputs/sample-tb-2026-06-30.csv` | 2026-06-30 |
| Prior | `elizabeth_anne_alexander/samples/inputs/sample-tb-2026-05-31.csv` | 2026-05-31 |

Both dates sit in FY2025 (1 July 2025 to 30 June 2026). Close-control should report `REVIEW` with no `financial_year_reset` exception.

## Command 1: close-control review

From this package root, after `cargo install --locked --path . --bin close-control`:

```bash
close-control review \
  --current ../elizabeth-anne-alexander/elizabeth_anne_alexander/samples/inputs/sample-tb-2026-06-30.csv \
  --prior ../elizabeth-anne-alexander/elizabeth_anne_alexander/samples/inputs/sample-tb-2026-05-31.csv \
  --output ../../../close-control-demo/gateway-tb-loop
```

Leave the default materiality thresholds ($1,000 absolute and 10%). The command exits `2` because the pack is `REVIEW`. It writes `close-summary.md`, `exceptions.csv`, `client-queries.csv`, and `close-review-pack.json` under `../../../close-control-demo/gateway-tb-loop`.

That path sits beside the repository rather than inside it. `close-control` refuses an `--output` directory inside a version-control checkout and exits `1`, so an in-repo path such as `outputs/gateway-tb-loop` writes nothing.

Do not pass this package's Varrock mapping, subledger, or review note: those fixtures belong to a different tenant and a different date pair.

## Command 2: gateway evaluate (bundled context)

Install the co-located package, then run its documented evaluate. Relative `samples/` and `policy/` paths resolve against the bundled package data, not against this package's `examples/`:

```bash
elizabeth-anne-alexander evaluate \
  --context samples/contexts/sample-monthly-variance.context.json \
  --request samples/requests/sample-revenue-variance.request.json \
  --policy policy/demo-policy-v1.json \
  --out build/gateway-tb-loop
```

`--out` is created under `build/` in the working directory. That is the gateway's output contract; it is not this package's review pack.
