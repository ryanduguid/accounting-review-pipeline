# Rust porting status

This repository retains a small set of Python and PowerShell scripts alongside its standalone Rust crates. Each retained script falls under an explicit constraint or an active CI cutover hold.

## Ported utility scripts

- `packages/monthly-close-control-plane/examples/close_loop.rs` runs the local monthly review and gateway example on Windows and Linux. The Windows `close-loop.ps1` entry point also supports existing installations that have only the two component executables.

- `apps/grant-acquittal-workpapers/examples/setup_utility.rs` (`[[example]]` target `setup_utility`): Rust port of `apps/grant-acquittal-workpapers/setup_utility.py`, which it replaced. Uses the crate's existing `pyjson`, `oserror` and `argtheme` modules with zero new `Cargo.lock` dependencies, enforces workspace and `--summary` isolation, invokes the Rust `utility_workflows` example when present in the target pipeline checkout and falls back to `utility_workflows.py` when replaying older pipeline commits.
- `packages/monthly-close-control-plane/examples/utility_results.rs` and `packages/monthly-close-control-plane/examples/utility_workflows.rs` (`[[example]]` target `utility_workflows`): Rust port of `examples/utility_results.py` and `examples/utility_workflows.py`. Reuses the crate's `pyjson`, `pypath`, `decimal` and `sha2` helpers with zero new `Cargo.lock` dependencies, kills each timed-out or failed subprocess with its descendants (a POSIX session and `killpg` on Unix, a job object on Windows) and preserves the source mutation guard and provenance checks.

## Ported CI helpers

- `tools/xtask` (`xtask select-paths`, and `xtask check-ca-bundle` behind the `ca-bundle` feature): Rust port of `.github/ci/select_paths.py` and `.github/ci/check_ca_bundle.py`, which it replaced with their tests `tests/test_ci_paths.py` and `tests/test_ci_ca_bundle.py`. Path selection uses the standard library alone; the CA bundle check adds `serde_json`, `sha2` and `miniz_oxide` and fetches through `curl`. The workflows build it with the runner image's stable Rust, and the `ci.yml` changes job runs its tests before every selection. A `CI_PATHS` pattern with a `[` character class is refused rather than approximated. The dependency-audit step tests now live in `tools/xtask/tests/ci_audit.rs`.
- Aggregate gate check: the gate jobs run the released `release-policy check-gates`, pinned in each workflow by version and by the SHA-256 of its `x86_64-unknown-linux-musl` archive, in place of the copied `.github/ci/check_gates.py`. Release Policy's `tests/rust/data/check_gates.json` holds the copy's test cases, including a gate moved into an occupied workflow without declared removals. `tools/xtask/tests/ci_gates.rs` keeps the declared half, where a pull request moves a gate into an occupied workflow and names every removed job, runs it against the same pinned binary, and checks that every workflow copy of the pin agrees.

## Ported test suites

- `tools/xtask/tests/boundaries.rs`, `tools/xtask/tests/ci_audit.rs` and `tools/xtask/tests/ci_gates.rs` replace `tests/test_boundaries.py`, `tests/test_ci_audit.py` and `tests/test_ci_gates.py` using existing `xtask` dev-dependencies with zero new `Cargo.lock` entries. `tests/test_coverage_workflow.py` stays in Python under Constraint 2 because it imports Python differential harnesses and invokes Python `coverage`.

- `packages/monthly-close-control-plane/tests/fuzz_cli.rs` replays the committed `fuzz/corpus` through `close-control-fuzz` and refuses a missing corpus. It replaced `tests/test_fuzz_harness.py`, which built the same binary from Python.

- Monthly Close runs the recorded Python command cases and checks the manifest and command sequence in Rust. The fixture remains in `packages/monthly-close-control-plane/tests/fixtures/utility_workflows_cli.json`. Both companion repositories use the Rust example.

## Retained scripts by constraint

### Constraint 1 and 2: Windows COM / desktop PowerShell tooling

- `adapters/accounting-excel-toolkit/tools/native_excel_acceptance.ps1`: automates desktop Microsoft Excel through `Excel.Application` COM and `Microsoft.Mashup.OleDb.1` to evaluate Power Query M modules.
- `apps/australian-accounting-power-bi/tools/*.ps1` (`measure_report_queries.ps1`, `native_receipts.ps1`, `prepare_native_project.ps1`, `test_benchmark_measures.ps1`, `test_financial_filters.ps1`, `test_native_project.ps1`, `test_refresh_guards.ps1`, `test_review_controls.ps1`, `test_review_evidence.ps1`, `test_review_presentation.ps1`, `test_review_projection.ps1`, `verify_native_model.ps1`): drive Windows Power BI Desktop, Analysis Services / ADOMD local model queries and Windows desktop checks that lack cross-platform Rust equivalents.

### Constraint 2: CPython frozen reference and Unicode/regex table generators

- `adapters/accounting-excel-toolkit/tools/benchmark_aged_review.py`: measures the frozen Python reference implementations under `tests/differential/python_reference/` (`debtor_evidence.py`, `xero_aged_receivables.py`) using CPython `tracemalloc` (`peak_traced_python_bytes`). See `adapters/accounting-excel-toolkit/PORTING.md`.
- `apps/grant-acquittal-workpapers/tools/gen_unicode_tables.py`
- `packages/elizabeth-anne-alexander/tools/gen_unicode_tables.py`
- `packages/evatt/tools/gen_unicode_tables.py`
- `packages/evatt/tools/gen_unicode_cases.py`
- `packages/evatt/tools/gen_patterns.py`
- `packages/evatt/tools/record_python_tests.py`

These generator scripts read CPython's frozen `unicodedata` database, internal `re._parser` AST and 0.2.0 test records to emit deterministic Rust lookup tables and test fixtures.

### Final PyPI releases

- `tools/pypi_wheel.py`: writes the 4 final PyPI wheels from released executables with the standard library alone. Remove it, `tests/test_pypi_wheel.py`, `.github/workflows/final-pypi-wheels.yml` and the callers' `wheels` and `pypi` jobs once all 4 are published.

### Differential oracles and test suites (`tests/`)

Python files under `tests/` and component `tests/` directories are test suites and frozen migration oracles, excluded from production builds and from the maintained source inventory check in `.github/workflows/ci.yml`.
