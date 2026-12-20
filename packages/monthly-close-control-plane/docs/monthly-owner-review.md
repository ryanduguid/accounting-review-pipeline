# Prepare a monthly owner review

Use the existing close and forecast examples to prepare a dated review pack,
then add debtor evidence and a cash decision table. Keep unresolved findings
visible when a calculation or package check succeeds.

This recipe uses fabricated examples. For an authorised engagement, store
exports and outputs in the firm's approved location outside every version-control
checkout. Establish entity, currency, period, basis and filters before comparing
sources. A review pack does not approve a close or authorise collection messages.

## Run the maintained examples

Use current source checkouts (`accounting-review-pipeline`, `OzFPA` and `australian-accounting`) and the locked environments described in
[utility workflows](utility-workflows.md). From the directory holding all 3
public repositories, run each route into a new output and environment directory
(passing your local `OzFPA` checkout to `--fpa`):

```powershell
cargo run --locked --manifest-path accounting-review-pipeline/packages/monthly-close-control-plane/Cargo.toml --example utility_workflows -- --fpa OzFPA --workflow close-forecast --output ../owner-close-results --environment-root ../owner-close-environments
cargo run --locked --manifest-path accounting-review-pipeline/packages/monthly-close-control-plane/Cargo.toml --example utility_workflows -- --fpa OzFPA --workflow quarter --output ../owner-quarter-results --environment-root ../owner-quarter-environments
```

The first route shares source hashes between the Lumbridge close and forecast.
The second retains three close packs and two comparisons. Read each `summary.md`
and `manifest.json`, then inspect the accounting findings in the packs. A successful
fixture assertion confirms these supplied examples; it does not resolve their
`REVIEW` findings or establish a live client's completeness.

| Review question | Existing evidence | Acceptance check |
|---|---|---|
| Are the close and forecast using the same source? | Lumbridge handoff, close pack and forecast review | Source hashes agree; every expected command ran |
| What changed across the quarter? | Three close packs and two comparisons | Dates and opening balance are present; unresolved findings remain visible |
| Which debtors need investigation? | [Xero debtor review recipe](https://github.com/ryanduguid/australian-accounting-skills/tree/main/.claude/skills/xero-exports/references/debtor-review.md) | Signed credits, bucket differences, control differences and missing evidence are retained |
| What happens if receipts slip or payroll increases? | [Ridgeline decisions](https://github.com/ryanduguid/OzFPA/tree/main/examples/ridgeline) | Baseline and changed assumptions use the same metric definitions and forecast horizon |

## Check the installed package separately

Follow the [native checks](../AGENTS.md#native-checks). The [release smoke test](../tests/release_smoke.rs)
runs the release binary from an empty directory against fabricated examples.
Check the version, command exits and outputs against that test when verifying
the downloaded binary.

Keep the binary version, hash and results beside the example manifest. Record
source tests, downloaded binary checks, native Excel and hosted CI separately.

## Hand the review pack to its owner

Record the cut-off date, source manifest, completed checks, retained differences,
owner and next action for each exception. Compare a proposed cash decision with
the baseline and state whether any receipt moved outside the thirteen-week
horizon. The authorised reviewer decides what to accept and what to investigate.
