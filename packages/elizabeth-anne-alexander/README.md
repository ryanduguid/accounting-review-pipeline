# Xero Ledger Review Gate

| Command | Build from source | Released executables |
| --- | --- | --- |
| `elizabeth-anne-alexander` | `cargo build --locked --release` | [GitHub releases](https://github.com/ryanduguid/accounting-review-pipeline/releases) tagged `elizabeth-anne-alexander/v<version>`, for Linux, macOS and Windows (x86_64 and arm64) |

From 1.0.0 the gate is a standalone Rust binary. Its command, subcommands, flags, exit codes and output files match 0.2.6; the `elizabeth_anne_alexander` Python import no longer exists. `pip install elizabeth-anne-alexander==1.0.0` installs the same executable and is the final PyPI release. [RELEASE_NOTES.md](RELEASE_NOTES.md) lists the differences from 0.2.6, and [RELEASING.md](RELEASING.md#verify-a-release) says how to verify a download.

```
+----------------------------------------------------------------------+
|                       Xero Ledger Review Gate                        |
+----------------------------------------------------------------------+
|           Synthetic fixed-policy zero-network review gateway         |
+----------------------------------+-----------------------------------+
| DR  what it gives you            | CR  what it needs                 |
+----------------------------------+-----------------------------------+
| redacted variance review         | synthetic Xero-shaped TB fixture  |
| local review display data        | a review policy JSON file         |
| local checksum binding           | a human decision JSON file        |
+----------------------------------+-----------------------------------+
```

<div align="center">

[![tests](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ryanduguid/accounting-review-pipeline/actions/workflows/ci.yml)<br>
[![PyPI](https://img.shields.io/pypi/v/elizabeth-anne-alexander.svg?color=66023C&labelColor=000000&style=flat)](https://pypi.org/project/elizabeth-anne-alexander/)
[![Rust 1.99+](https://img.shields.io/badge/rust-1.99%2B-66023C?logo=rust&logoColor=E5E4E2&labelColor=000000&style=flat&color=66023C)](rust-toolchain.toml)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/License-AGPL--3.0--or--later-66023C?labelColor=000000&style=flat&color=66023C)](LICENSE)
[![No network client](https://img.shields.io/badge/Network-No%20Client-66023C?labelColor=000000&style=flat&color=66023C)](DATA-FLOW.md)

</div>

A **fixed-policy, zero-network ledger-review boundary for AI**, not an AI that operates Xero.

The maintained source is under
[`packages/elizabeth-anne-alexander`](https://github.com/ryanduguid/accounting-review-pipeline/tree/main/packages/elizabeth-anne-alexander)
in the Accounting Review Pipeline. The `elizabeth-anne-alexander` command and
distribution name remain compatibility identifiers.

Xero Ledger Review Gate consumes synthetic Xero-shaped trial-balance fixtures and produces a bounded, redacted variance-review result alongside separate local review evidence. It deliberately features **no network calls, no cloud telemetry, no LLM API clients and zero accounting-system write operations**.

---

## Zero-network architecture

```mermaid
flowchart TD
%%{init: {"theme": "base", "look": "classic", "themeVariables": {"background": "#000000", "primaryColor": "#66023C", "primaryTextColor": "#E5E4E2", "primaryBorderColor": "#E5E4E2", "lineColor": "#FFD32A", "textColor": "#E5E4E2", "edgeLabelBackground": "#000000", "clusterBkg": "#000000", "clusterBorder": "#9B7735", "titleColor": "#E5E4E2"}}}%%
    subgraph ClientPerimeter ["Local Client Perimeter (Zero-Network)"]
        Raw["Synthetic Xero-Shaped Trial Balance Fixture"] --> Validate["Context & Hash Integrity Gate"]
        Validate --> Engine["Decimal Variance Review Engine<br/><i>(Fixed Policy v1)</i>"]
    end

    subgraph ArtifactSplit ["Deterministic Artefact Generation"]
        Engine --> Split{"Split Boundary"}
        Split --> Model["model-result.json<br/><i>(Redacted Bounded Values for AI)</i>"]
        Split --> Evidence["reviewer-evidence.json<br/><i>(Local Review Display Data)</i>"]
        Split --> Receipt["receipt.json<br/><i>(Local SHA-256 Checksum Binding)</i>"]
    end

    subgraph Governance ["Human-in-the-Loop Review"]
        Model --> LLM["AI Advisory Assessment"]
        Evidence & Receipt & LLM --> Reviewer["Human Accountant Review Gate"]
        Reviewer --> Decision{"Decision Status"}
        Decision -->|ACKNOWLEDGED| Done["Recorded Review Decision"]
        Decision -->|NEEDS_EVIDENCE / ESCALATED| Action["Further Investigation"]
    end

    style ClientPerimeter fill:#000000,stroke:#9B7735,stroke-width:2px,color:#E5E4E2
    style ArtifactSplit fill:#000000,stroke:#9B7735,stroke-width:2px,color:#E5E4E2
    style Governance fill:#000000,stroke:#9B7735,stroke-width:2px,color:#E5E4E2
    style Model fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Evidence fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Receipt fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Done fill:#0F4B32,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Action fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    classDef external fill:#005EB8,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    class Raw,LLM external
    classDef decision fill:#000000,stroke:#E7162F,stroke-width:2px,color:#E5E4E2
    class Decision,Split decision
```

---

## Quick Demo

```bash
# From packages/elizabeth-anne-alexander, build the binary (rust-toolchain.toml
# names the Rust version) and put it on PATH
cargo build --locked --release
export PATH="$PWD/target/release:$PATH"

# Run deterministic evaluation
elizabeth-anne-alexander evaluate \
  --context samples/contexts/sample-monthly-variance.context.json \
  --request samples/requests/sample-revenue-variance.request.json \
  --policy policy/demo-policy-v1.json \
  --out build/demo
```

### Validate a recorded human review decision
```bash
elizabeth-anne-alexander validate-review \
  --evidence build/demo/reviewer-evidence.json \
  --receipt build/demo/receipt.json \
  --decision samples/decisions/sample-review-decision.json
```

---

## Exit codes

| Exit | Meaning |
| --- | --- |
| `0` | `evaluate` wrote its 3 artefacts (`REVIEW_READY`), or `validate-review` validated the pack it was given. Both `DECISION_RECORDED` and `PARTIAL_DECISION_RECORDED` exit `0`. |
| `1` | Unexpected internal error or panic. `RELEASE_NOTES.md` documents the numeric and nesting limits that use this exit code. |
| `2` | The gateway refused, printing one `blocked:` line on stderr. Every `GatewayError` lands here, including malformed, tampered or out-of-bounds input, and so does the command-line parser's refusal of a missing or unknown flag. |

`PARTIAL_DECISION_RECORDED` is exit `0` deliberately: the pack was validated and
some findings are still undecided. Read the status, not the exit code, to decide
whether a human still has work to do.

Malformed input handled as a gateway refusal and a refused well-formed file both
exit `2`; callers must read the diagnostic to distinguish them. `RELEASE_NOTES.md`
records the current Rust binary's differences from Python 0.2.6.

## Control boundary

- The canonical source contract has exactly 10 columns: `ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit`.
- The root `contracts/xero-trial-balance-v1/` directory is the exporter-owned, fabricated
  `xero-tb-csv.v1` corpus. Its `SHA256SUMS` file and every consumer's tests verify the same bytes
  locally, with no runtime network dependency.
- CSV schema, duplicate account IDs, reporting dates, balance pairs, source hashes, entity, basis, currency, tracking filters and draft setting are all checked before review.
- Monetary values use exact decimal arithmetic, never binary floating point: the binary reproduces Python's `decimal` module at a fixed 28-digit precision, and a CSV whose totals would round in it is refused instead of compared inexactly.
- `evaluate` writes amount strings in the model result and reviewer evidence with at least 2 decimal places, padded and never rounded, so a whole-dollar source emits `"200.00"` rather than `"200"`. `validate-review` still accepts reviewer-evidence amounts in any decimal notation, subject to the same finiteness and supported-magnitude checks as source amounts, so evidence written by earlier versions continues to validate. The disclosure check holds `current_ytd_net`, `prior_ytd_net`, `delta` and `percent_change` to those number formats instead of comparing them with source values, so an account code that happens to equal an amount does not refuse the pack.
- `percent_change` in the model result is expressed in per cent and quantised to 4 decimal places (`"18.3333"` means 18.3333%). It is `null` when there is no prior balance to compare against.
- The model result states its own `currency` and `sign_convention`. Amounts are debit-positive (`ytd_net = YTDDebit - YTDCredit`), so a revenue, liability or equity balance is negative and a revenue increase shows as a negative `delta`.
- Current and prior reports must sit in the same Australian financial year, or be the same day and month in different years. YTD columns reset on 1 July, so a comparison across the reset would report a whole prior-year balance as a movement.
- Current/prior trial balances are joined by stable `AccountID`, not account display name or code.
- An account changing section between periods fails closed instead of disappearing from, or being silently reclassified within, a section-scoped comparison.
- The model result never contains a tenant name, account name, account code, source file path, token, raw error or free text copied from source data.
- Artefact timestamps (`export.generated_at`, `reviewed_at`) are accepted as `YYYY-MM-DD`, then `T`, `t`, or a space, then `HH:MM` with optional `:SS` and optional `.` plus one to 6 fractional digits, then `Z`, `z`, or `+/-HH:MM` with optional `:SS`. The gateway fixes that grammar itself rather than inheriting `datetime.fromisoformat`, whose accepted forms widened in Python 3.11: a bare `+10` offset, a week date, a basic-format `20260809T000000+0000` and a fraction longer than 6 digits are refused on every interpreter, as is a separator character other than `T`, `t`, or a space.
- The 3 run artefacts are staged in a private temporary directory under the output directory and moved into place only once all 3 are written, receipt last. Existing `.partial` siblings are left alone, and staging cleanup is best effort. The moves are not one atomic step, so an interrupted run can still leave one new file beside 2 old ones; `validate-review` refuses that pack because the receipt checksum binds the reviewer evidence and model result sitting beside it. This detects mismatched local files, but the adjacent unkeyed receipt provides no independent trust anchor.
- The crate has no network dependency or mutation adapter. A future live connection must remain an authorised, read-only export handoff rather than an AI-controlled broad Xero tool set, and needs a fresh check against Xero's [Developer Platform terms](https://developer.xero.com/xero-developer-platform-terms-conditions), which bar using API data to train, fine-tune, adapt or enhance AI models.

## Scope and limitation

Every source manifest, review context, model result, reviewer evidence, and receipt is marked `mode: synthetic`. The policy, request and human-decision files carry no `mode` key: each is validated against an exact key set, so adding one is rejected. The `validate-review` output carries no `mode` key either; it reports the decision status for a run whose artefacts were already checked. The reviewer evidence/model-result file split demonstrates disclosure minimisation only; it is not an access-control mechanism by itself.

## Documentation and governance

- [`DATA-FLOW.md`](./DATA-FLOW.md) - Formal data-flow and zero-network security specification.
- [`CITATION.cff`](./CITATION.cff) - Academic and industry citation metadata.
- [`LICENSE`](./LICENSE) - AGPL-3.0-or-later for Ryan Duguid's code. Versions released before this change keep the licences they were released with, including any future grants under those terms.
- [`NOTICE`](./NOTICE) - additional attribution terms under AGPL section 7(b).

<sub>A synthetic-only design demonstration: it accepts synthetic Xero-shaped trial-balance fixtures, not client exports or evidence from Xero, and is not a client-data processor, production security system, accounting service or professional opinion. `receipt.json` is an adjacent, unkeyed local SHA-256 checksum binding. Anyone who can replace the artefacts can replace the receipt. It does not prove authorship, source system, origin, time, or immutability. See [DISCLAIMER.md](DISCLAIMER.md).</sub>
