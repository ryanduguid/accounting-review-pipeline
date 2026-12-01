# Missing evidence evaluation

## Accounting problem

A month-end pack can look finished whilst evidence is absent, empty, for the
wrong period or edited after the gate ran. This evaluation records what the
gate does in each of those cases, so a reviewer can compare it with their own
checklist before trusting the status.

## Intended reviewer

This pack is for a practitioner or manager checking whether the gate's result
matches what they would expect from the same evidence. It is not a client
workpaper and it does not assess a client's accounting records.

## Fabricated inputs

Every pack under `packs/` is a copy of the fabricated `examples/month-end-ready`
pack with one change. `expected_results.json` names that change, and
`src/evaluation_tests.rs` fails if a pack differs from the
example in any other file. No pack contains client data.

## Expected results

| Scenario | Change to the ready pack | Status | Finding | Controls not run |
| --- | --- | --- | --- | --- |
| `absent_prior_trial_balance` | `prior_trial_balance.csv` removed | `NOT_READY` | `MISSING_ARTEFACT` | `prior_findings` |
| `no_bank_reconciliation` | `bank_rec.csv` removed | `NOT_READY` | `MISSING_ARTEFACT`, `BANK_REC_UNVERIFIED` | `prior_findings` |
| `empty_bank_reconciliation` | `bank_rec.csv` left with no bytes | `NOT_READY` | `EMPTY_ARTEFACT`, `BANK_REC_UNVERIFIED` | `prior_findings` |
| `wrong_period` | self-review declares 31 May for a 30 June trial balance | `BLOCKED` | `PERIOD_ORDER` | `prior_findings` |

`no_bank_reconciliation` is the case to read twice. Until 1.0.0 the bank
reconciliation was optional in the month-end profile, so a balanced pack
without it reached `READY`, and only the summary's 'Controls not run' section
said the bank control had not run. The month-end profile now requires both
`bank_rec.csv` and declared `bank_accounts`, so missing or empty evidence returns
the pack with both the missing-artefact finding and `BANK_REC_UNVERIFIED` for
the unverified declared account.

`prior_findings` appears in every row because none of these packs carries a
prior review's findings, so the repeat-finding control has nothing to compare.

### Edited after the gate

The gate writes `readiness-pack.json`, `readiness-summary.md` and
`findings.csv`. If the summary is edited afterwards (here, the preparer
initials changed from `CD` to `XY`), `review-ready view` refuses the pack and
exits 1 with `preparer initials disagrees`. The viewer checks that the 3
files agree; it does not re-read the source files, so rerun the gate when a
source may have changed since the pack was written.

## Reproduce the result

```bash
cargo install --path . --locked
review-ready gate --profile month_end --pack evaluation/missing_evidence/packs/no_bank_reconciliation --output ../../../review-ready-demo/missing-evidence
cargo test --locked evaluation_tests
```

Run both from the component directory. `--output` points outside the checkout
because the command refuses an output directory inside a version-control
checkout.

## Human decision still required

READY means no configured gate tripped; it does not mean every control ran, and it is not approval. Read the controls not run before relying on the status. A human remains accountable for professional judgement and approval.

## Practitioner review

Pending. No external practitioner has yet confirmed that these are the results
they would expect. Until one does, treat the table above as the tool's recorded
behaviour, not as a benchmark.

## Product and fixture version

Baseline change: `1.0.0` (when `month_end` began requiring `bank_rec.csv` rather
than treating it as optional as in `0.3.0`), updated in the unreleased source
after `1.1.0` to include `BANK_REC_UNVERIFIED` alongside the missing or empty
bank-reconciliation artefact finding; fixture version `1`.

Published 0.3.0 gives different results, checked on 2 November 2026 UTC (3 November AEST) with
`uvx --from review-ready-gate==0.3.0`. It reports the `no_bank_reconciliation`
pack as `READY` with no finding, and it lists `bank_rec` under controls not run
in both bank reconciliation scenarios. The other statuses, findings and controls
not run match. Published 0.1.7 also reported the empty bank reconciliation as
`READY` and listed no controls not run.

## Limitations and non-claims

This is a deterministic evaluation of configured gates against fabricated
inputs. It does not test the BAS or year-end profiles, and it is not approval,
advice or a conclusion that a pack is correct.
