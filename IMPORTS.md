# Import manifest

Captured: 2026-09-02 (Australia/Sydney).

This repository is assembled from freshly fetched default branches. 'Git tree' is the
commit's `HEAD^{tree}` object. 'Tracked-tree SHA-256' is SHA-256 over the exact
NUL-delimited bytes of `git ls-tree -r --full-tree -z HEAD`. Historical tags remained
authoritative in the source repositories; none is copied here. Those repositories were
retired in September 2026, so their tags, releases and runs are no longer hosted and
the links to them below no longer resolve.

## Path decision (owner decision D1)

The migration plan's path table named `packages/monthly-close-controls`,
`packages/workpaper-review-gate` and `packages/xero-ledger-review-gate`. The reviewed
Release Policy identity gate (`gate_component_identity` in `scripts/gates.sh` at
`fcf25e532e9eb60056ae6e5c819cf3125c4f4b91`) requires a nested release's directory leaf,
`tag-prefix` and normalised distribution name (or `artifact-stem`) to be identical. Those
plan paths cannot satisfy it for the distributions `monthly-close-control-plane`,
`review-ready-gate` and `elizabeth-anne-alexander`, so the coordinator directed
distribution-named directories:

| Plan path | Actual directory | Reason |
|---|---|---|
| `packages/monthly-close-controls/` | `packages/monthly-close-control-plane/` | distribution `monthly-close-control-plane` |
| `packages/workpaper-review-gate/` | `packages/review-ready-gate/` | distribution `review-ready-gate` |
| `packages/xero-ledger-review-gate/` | `packages/elizabeth-anne-alexander/` | distribution `elizabeth-anne-alexander` |
| `packages/xero-trial-balance-export/` | unchanged | distribution `xero-trial-balance-export` |
| `adapters/accounting-excel-toolkit/` | unchanged | archive stem `accounting-excel-toolkit` |
| `apps/australian-accounting-power-bi/` | unchanged | no release |

No distribution name, import package, command or version changed.

Grant Acquittal Workpapers, imported on 4 October 2026, sits at
`apps/grant-acquittal-workpapers/` beside the Power BI application because it is never
released, so the identity gate's directory rule does not apply to it.

## Source identities

| Component | Source and selected commit | Git tree | Tracked-tree SHA-256 | Latest release | Destination |
|---|---|---|---|---|---|
| Monthly Close Controls (anchor) | `https://github.com/ryanduguid/accounting-review-pipeline.git` at `06a9bfec0d52baceb3a15f1d5ec5afde8850df42` | `96b3fea5234a891d2f3d53f4dfca646436463235` | `883a499040ad2b413e75a348e211bb58f4ca4107f0d2a415f0143b37e0f33e8b` | `v0.1.2` | `packages/monthly-close-control-plane/` |
| Xero Trial Balance Export | `https://github.com/ryanduguid/xero-trial-balance-export.git` at `2a0966e89e5f8daa587be8466f988d9adc16003a` | `0b35ee4de1a71a5cb04fa00e27a41c130f1a7563` | `72d773eafccf558d832ab7b7df2604d3a6f7a8d1fd06d6da3acceb1f7c2e623b` | `v0.1.4` | `packages/xero-trial-balance-export/` |
| Workpaper Review Gate | `https://github.com/ryanduguid/workpaper-review-gate.git` at `e2a01292b9782dc086595865bb80516c81fcb70e` | `f5fe55d4a2fcd5b49952d3de2583a863aa4dad45` | `851eccd592fa0edcb60becc8087f37f236cfe030867e662933336cda634e72cc` | `v0.1.1` | `packages/review-ready-gate/` |
| Xero Ledger Review Gate | `https://github.com/ryanduguid/xero-ledger-review-gate.git` at `a3df72bfefc94c2a4b5e6fa01fe54aec21200d1f` | `82ae98af57db154c19556f7bfe0eeeaad77bdf60` | `679976f85bb5731782d68e527f5fa3cd9680744bb46a373393f1f8cbec5efb83` | `v0.2.1` | `packages/elizabeth-anne-alexander/` |
| Accounting Excel Toolkit | `https://github.com/ryanduguid/accounting-excel-toolkit.git` at `5c2a779d316d2e0338f2189f3c98f0add4e7cbea` | `25af282d275b3e03c93bb23eab05144453d8d89b` | `0afbb0584b8f80444880ccc5d0b19c5c29d98294e9c8adae5a9a99e9dde28ad7` | `v0.1.5` | `adapters/accounting-excel-toolkit/` |
| Australian Accounting Power BI | `https://github.com/ryanduguid/australian-accounting-power-bi.git` at `9aab858e5e099b44ae828ac4793ca47d25cf5675` | `37db7e334d30fd7a8c1573967f9d11b5fe7c82cc` | `6fa498f69b8c0af07c5f3b6d7c8362b482eeaadd582e7dffaf9be318bb6f41ad` | no GitHub release | `apps/australian-accounting-power-bi/` |
| Grant Acquittal Workpapers | `https://github.com/ryanduguid/grant-acquittal-workpapers.git` at `c2c3d1e21f67525b342dcde5945616466818d806` | `9b1f3b49f642abf0d07ecf65fbfcae663dba260e` | `dd1ad7790c5c21c3edfdfc392839a3b1bc84ec41a85cec046d40230a8568fe12` | never released | `apps/grant-acquittal-workpapers/` |

Every source default branch is `main`. Each clone was clean at the recorded commit.

## Fresh-head reconciliation

The plan's audited references were compared with the fetched heads before selection:

- Monthly Close Controls advanced from `f31572d6a5a7a8897b169e9b5e12fa3f24cfa7f0` by one commit, "Use pinned setup-uv action (#76)", touching `.github/workflows/ci.yml` and one line of `AGENTS.md`.
- Xero Trial Balance Export advanced from `ffffd05a9da2965075d409b8f8c986f1a8458c0b` by 2 commits, 'Add reproducible trial balance proof (#73)' and 'Add a reusable Power Query sample for Power BI (#75)'; the exporter-owned `xero-tb-csv.v1` corpus did not change.
- Workpaper Review Gate advanced from `6c733e27e4db027176775fdf30f399dd1144a254` by 2 commits, "Use pinned setup-uv action (#15)" and "Name the canonical host and drop the em dashes from the README (#16)"; the distribution stays `review-ready-gate` 0.1.2.
- Xero Ledger Review Gate advanced from `562e6c6204a558b9161a83e9bacae338a4e02115` by one commit, "Use pinned setup-uv action (#61)".
- Accounting Excel Toolkit still equals the audited `5c2a779d316d2e0338f2189f3c98f0add4e7cbea`.
- Australian Accounting Power BI advanced from `22029eb8b0c7f5df887ef026ae599a7883078ed2` by 2 commits, "Add Dependabot for GitHub Actions (#9)" and "build(deps): bump actions/setup-node from 6.5.0 to 7.0.0 (#10)".

The fetched heads above are the selected import snapshots.

## Component identities and boundaries

This table records each component as imported. The README's component table gives the
current identities, versions and releases.

| Component | Public identity | Lock and verification | Licence and publisher boundary |
|---|---|---|---|
| Monthly Close Controls | distribution `monthly-close-control-plane` 0.1.2; import `closecontrol`; commands `close-control`, `openaccountants-au`; version in `pyproject.toml` | `uv.lock`; pytest, build, Ruff, mypy, clean-wheel smoke | Apache-2.0; PyPI environment `pypi`; local, offline review package |
| Xero Trial Balance Export | distribution `xero-trial-balance-export` 0.1.4; modules `export_tb`, `xero_client`, `auth`, `token_store`; commands `export-tb`, `xero-tb-auth`; version in `pyproject.toml` | hash-locked `requirements.lock` for CI; `uv.lock` with a `dev` extra for the release policy's pytest and build; Ruff, mypy | Apache-2.0; attested wheel and source distribution published to PyPI through `pypi-xero-trial-balance-export`; the only component allowed OAuth, Xero API, HTTP, tokens or Xero credentials |
| Workpaper Review Gate | distribution `review-ready-gate` 0.1.2; import `reviewready`; command `review-ready`; version in `pyproject.toml` | `uv.lock`; pytest, build, wheel smoke, `uv lock --check`, Ruff, mypy | Apache-2.0; PyPI; local, offline and fabricated-only |
| Xero Ledger Review Gate | distribution `elizabeth-anne-alexander` 0.2.1; import `elizabeth_anne_alexander`; command `elizabeth-anne-alexander`; version in `elizabeth_anne_alexander/version.py` (`version-parser: python-literal`) | `uv.lock`; pytest, build, wheel demo, Ruff, mypy | Apache-2.0; PyPI; zero-network synthetic demonstration |
| Accounting Excel Toolkit | source adapter 0.1.5; version in `VERSION`; Power Query and VBA source, no Python distribution | pinned ShellCheck; unittest; optional native Excel acceptance | Apache-2.0; GitHub source-archive release with `artifact-stem: accounting-excel-toolkit`; local-file adapters only |
| Australian Accounting Power BI | PBIP/PBIR reference application; no release and no version | unittest plus Microsoft Power BI report-authoring CLI 0.1.4 | Apache-2.0; no publisher; fabricated local model and report |
| Grant Acquittal Workpapers | command-line script `grant_workpaper.py` and joined-example runner `setup_utility.py`; version 0.1.0 in `pyproject.toml`; no release | standalone `uv.lock` with no dependencies; unittest on Linux and Windows, Ruff, mypy | Apache-2.0; no publisher; local files and fabricated examples only |
| evatt | distribution `evatt` 0.1.0; import `evatt`; command `evatt`; version in `evatt/version.py` (`version-parser: python-literal`) | `uv.lock`; pytest, Ruff, mypy, build, clean-wheel redact, verify, restore and halt demo | Apache-2.0; **no publisher**: `release-evatt.yml` carries no `pypi` job while the disclosure policy this package enforces is unsigned; local, offline, zero-network; standard library only |

evatt has no import row above. It was written in this repository rather than
fetched from a source repository, so there is no source commit, git tree or
tracked-tree SHA-256 to record for it, and no `git subtree add --squash` record
in the import list below.

Imported workflows stayed nested under their component paths, never as active root
workflows, until their removal on 7 September 2026; the subtree merge commits above still
hold them. They were read before any component command ran. Review jobs receive no Xero,
OAuth or publishing credentials. Production packages do not import sibling packages.

## Anchor remote preflight (read-only)

The import preflight recorded the public `accounting-review-pipeline` anchor with
default branch `main`. Its recorded protected checks were `package`, `test (3.10)`,
`test (3.11)`, `test (3.12)`, `test (3.13)` and `Analyze Python`, with strict up-to-date
enforcement. The root workflow retains the name `tests` and job ids `test`, `package`
and `lint`; `codeql.yml` retains `Analyze Python`. Before merging the Python 3.14
migration, verify the current protected check contexts against the new matrix.
The preflight recorded one environment, `pypi`, and anchor release `v0.1.2`.

## Release policy prerequisite

The reviewed Release Policy extension (`source-directory`, `tag-prefix`, `version-parser`,
`version-file` and `upload-dist-artifact` inputs) was candidate
`6ad53a7b030da22fc299cee704c37ba7550ea1d7`. It squash-landed on Release Policy `main` with
the identical reviewed tree and diff. Two later history rewrites of that repository replaced
the landed commit with byte-identical twins, `787db4590e725cfd37104c8a9dd9e75f7fd4c018` on
5 September 2026 and then `fcf25e532e9eb60056ae6e5c819cf3125c4f4b91`, and left the earlier
commits unreachable from every branch and tag. GitHub refuses a reusable-workflow call at an
unreachable commit before any job starts, which is how the `review-ready-gate/v0.1.4` tag
produced no release. Every active root release caller now pins a policy commit that descends
from the squash-landed Python 3.14 migration: all 6 pin `434f8fa`. That commit verifies
v0.20.0's downloads and includes the extra-asset support introduced earlier. Earlier releases
pinned `a601f1d`, `0f7ca4c`, `ca5492b`, `d7039ef`, `c804e3f`, `e645c9a`, `c86cd15`, `1058bbf`, `3c9de7b` and `1345c16`. The reusable workflows remain reachable at those immutable commits.
`tools/xtask/tests/consistency.rs` holds the README and the release recipes to whatever the
callers pin today.

## Import records

Each `git subtree add --squash` record is appended immediately after its local import
commits are created. The imported source commit and tree must continue to match the source
table above.
- Xero Trial Balance Export: source `2a0966e89e5f8daa587be8466f988d9adc16003a`; squash commit `cf537fe42493406fa0147e9274b1c77d88aaec9a`; subtree merge commit `fe5192336da3d0ccc52aa169bdec86e8fb141095`; destination `packages/xero-trial-balance-export/`; imported tree `0b35ee4de1a71a5cb04fa00e27a41c130f1a7563` equals the source tree.
- Workpaper Review Gate: source `e2a01292b9782dc086595865bb80516c81fcb70e`; squash commit `6e2db45c6c6dad68987a783886e0f2e00d415d24`; subtree merge commit `3063b1df80418f4b4672acc85703720be1eecace`; destination `packages/review-ready-gate/` (distribution name, owner decision D1); imported tree `f5fe55d4a2fcd5b49952d3de2583a863aa4dad45` equals the source tree.
- Xero Ledger Review Gate: source `a3df72bfefc94c2a4b5e6fa01fe54aec21200d1f`; squash commit `de7d3bab8156ec7678ad6f6d9ef6f383104a5058`; subtree merge commit `8841889c8a91508a4d81ec6835ff35fc2d903c9e`; destination `packages/elizabeth-anne-alexander/` (distribution name, owner decision D1); imported tree `82ae98af57db154c19556f7bfe0eeeaad77bdf60` equals the source tree.
- Accounting Excel Toolkit: source `5c2a779d316d2e0338f2189f3c98f0add4e7cbea`; squash commit `13bfb74d336cc1b5f19a67538ee158f2f677fba1`; subtree merge commit `4e3ec67edc53823621f45a854278246295c3911a`; destination `adapters/accounting-excel-toolkit/`; imported tree `25af282d275b3e03c93bb23eab05144453d8d89b` equals the source tree.
- Australian Accounting Power BI: source `9aab858e5e099b44ae828ac4793ca47d25cf5675`; squash commit `719d3ae1bf17457f60c36518c0e3519aa131544f`; subtree merge commit `e73d34dc5c82606b667d2db6d3e4a80caa3a3511`; destination `apps/australian-accounting-power-bi/`; imported tree `37db7e334d30fd7a8c1573967f9d11b5fe7c82cc` equals the source tree.
- Grant Acquittal Workpapers (4 October 2026): source `c2c3d1e21f67525b342dcde5945616466818d806`, a private repository archived after the move; command `git subtree add --prefix=apps/grant-acquittal-workpapers https://github.com/ryanduguid/grant-acquittal-workpapers.git c2c3d1e21f67525b342dcde5945616466818d806 --squash`; destination `apps/grant-acquittal-workpapers/`. Before any other commit on the import branch, the imported tree `9b1f3b49f642abf0d07ecf65fbfcae663dba260e` equalled the source tree and the source commit was not reachable. This repository now merges by squash only, so the branch's squash and subtree merge commits were collapsed into the importing pull request's one commit, which is the import identity. The owner's private retirement archive dated 4 October 2026 preserves the original history and the removed files: `.github/workflows/ci.yml`, `.github/workflows/utility-integration.yml` and the inert `.pr_agent.toml`. `mypy.ini` was added; no other imported file changed.

## Root automation and release callers

Only the root `.github/workflows/` directory is active. The movement-only change replaced
the anchor's root-default `release.yml` (tag pattern `v*`, pin
`2fe690d8dbb90c9b680c43822b7819f6aa1408ff`) with 5 namespaced callers pinned to the
independently approved and squash-landed Release Policy commit,
`fcf25e532e9eb60056ae6e5c819cf3125c4f4b91` after the rewrites recorded above; the callers
have since been repointed to `a601f1d8b143f92b0517f709216993660d21f480`,
`0f7ca4ce0ba2e7ea52fc611149a42cd5d0a26f6c` and then
`ca5492bd09693be9e1fd47d980e2740ef8daf023`.
One tag publishes one component; the reusable workflow's identity gate refuses a release
whose directory leaf, `tag-prefix` and normalised distribution name or `artifact-stem`
disagree.

| Component | Caller | Trigger | Reusable workflow | `source-directory` | `tag-prefix` | Publisher environment |
|---|---|---|---|---|---|---|
| Monthly Close Controls | `release-monthly-close-control-plane.yml` | `monthly-close-control-plane/v*` tags; a manual dispatch is a dry run | `release-binary.yml` with `binary: close-control` since the Rust 1.0.0 port (`release-python.yml` before it), and from 1.7.1 the MCP Bundle its own earlier jobs pack as an extra asset | `packages/monthly-close-control-plane` | `monthly-close-control-plane` | `pypi` (https://pypi.org/p/monthly-close-control-plane) for the Python releases and the native wheels, 1.8.1 and the final 1.9.0 |
| Xero Ledger Review Gate | `release-elizabeth-anne-alexander.yml` | `elizabeth-anne-alexander/v*` tags; a manual dispatch is a dry run | `release-binary.yml` with `binary: elizabeth-anne-alexander` since the Rust 1.0.0 port (`release-python.yml` before it) | `packages/elizabeth-anne-alexander` | `elizabeth-anne-alexander` | `pypi-elizabeth-anne-alexander` (https://pypi.org/p/elizabeth-anne-alexander) for the Python releases and the final wheels, 1.0.0 |
| evatt | `release-evatt.yml` | `evatt/v*` tags; a manual dispatch is a dry run | `release-binary.yml` with `binary: evatt` and `crate-registry: none` from the Rust 1.0.0 release workflow (`release-python.yml` for the historical 0.2.x releases) | `packages/evatt` | `evatt` | none (GitHub release assets only) |
| Workpaper Review Gate | `release-review-ready-gate.yml` | `review-ready-gate/v*` tags; a manual dispatch is a dry run | `release-binary.yml` with `binary: review-ready` since the Rust 1.0.0 port | `packages/review-ready-gate` | `review-ready-gate` | `pypi-review-ready-gate` (https://pypi.org/p/review-ready-gate) for the Python releases and the final wheels, 1.4.2 |
| Xero Trial Balance Export | `release-xero-trial-balance-export.yml` (`release-xero-trial-balance-export-native.yml` for 1.0.0 to 1.0.2) | `xero-trial-balance-export/v*` tags; a manual dispatch is a dry run | `release-binary.yml` with `binary: export-tb xero-tb-auth` and the CA bundle and licence files as `data-files` from 1.0.0 (`release-python.yml` before the Rust port) | `packages/xero-trial-balance-export` | `xero-trial-balance-export` | `pypi-xero-trial-balance-export` (https://pypi.org/p/xero-trial-balance-export) for the Python releases and the final wheels, 1.0.3 |
| Accounting Excel Toolkit | `release-accounting-excel-toolkit.yml` | `accounting-excel-toolkit/v*` tags | `release-archive.yml` with `artifact-stem: accounting-excel-toolkit` | `adapters/accounting-excel-toolkit` | `accounting-excel-toolkit` | none (GitHub release assets only) |

No Python release caller remains. Until their Rust ports, the Python callers uploaded the
attested distribution (`upload-dist-artifact: true`) and published it from a caller-side
`pypi` job that downloaded `dist-<stem>-<version>`, required exactly one wheel and one
source distribution, and used
`pypa/gh-action-pypi-publish@dc37677b2e1c63e2034f94d8a5b11f265b73ba33` through a PyPI
trusted publisher registered against the caller file name and environment.
The final PyPI releases used the same publishers: a `final-pypi-wheels.yml` workflow wrapped
the released executables in wheels, and the caller's `pypi` job uploaded them for that one tag.
The owner archived the 4 PyPI projects on 24 December 2026, so no caller publishes to PyPI.
The Release Policy pin resolves to its protected `main`. No caller references
a secret. No component directory carries a `release.yml` of its own.

The evatt Python caller was removed for the 1.0.0 Rust port on 13 October 2026
and replaced by the `release-binary.yml` caller `release-evatt.yml` with
`crate-registry: none`. Neither the historical 0.2.x caller nor the Rust
caller publishes to PyPI or crates.io; `packages/evatt/RELEASING.md` gives the
Rust 1.0.0 release procedure and retains the historical 0.2.x verification
recipe.

Per-component verification workflows at import: `ci.yml` (anchor; workflow `tests`, jobs
`test`, `package`, `lint`), `xero-trial-balance-export.yml`, `review-ready-gate.yml`,
`elizabeth-anne-alexander.yml`, `accounting-excel-toolkit.yml`,
`australian-accounting-power-bi.yml` and the unchanged `codeql.yml` (`Analyze Python`). Each
kept the anchor checks unfiltered because branch protection requires their names for every
pull request. The component workflows used explicit `paths` filters for their component
directory, the future `contracts/xero-trial-balance-v1/` directory, `.github/**` and the root
policy files. Each granted `contents: read` only and referenced no secret. The readiness and
ledger workflows carried their source-defined clean-wheel demonstrations. Dependabot scopes
Python updates to each component directory (`uv` for the 4 uv packages, `pip` for the
exporter) and groups root GitHub Actions updates.
The 4 per-package `uv` entries were removed on 23 September 2026: a member-directory job
resolves the whole workspace, so none opened a pull request after the root workspace was
added on 7 September 2026, and all 4 failed on 20 September. The root `uv` entry refreshes
the workspace lock and the member locks.

Superseded after import: `xero-trial-balance-export.yml`, `review-ready-gate.yml` and
`elizabeth-anne-alexander.yml` were replaced by the reusable `ci-package.yml`, which
`ci.yml` calls once per component from its `component` matrix. The anchor jobs, their
required-check names and `codeql.yml` are unchanged; the checks the matrix reports are
`component (<directory>, <import>) / <gate>`. The reusable workflow filters itself on the
same paths the deleted workflows listed, and the readiness and ledger clean-wheel
demonstrations run as its per-component `smoke` input. evatt originally ran through that Python matrix. From 1.0.0 it runs in
`ci.yml`'s Rust component matrix beside Elizabeth, on Linux and Windows, and its
redact, verify, restore, halt and disclosure smoke uses the standalone binary.
`ci-package.yml` lost its last caller when the review gate moved to Rust (#388) and
was deleted on 25 October 2026.
`AGENTS.md` lists the current gates.

## Whitespace declarations for exact upstream bytes

`git diff --check` over the movement diff reported exact upstream bytes in 4 imported
files. The bytes are unchanged; the root `.gitattributes` narrows the whitespace check for
exactly these paths:

| File | Upstream whitespace | Attribute |
|---|---|---|
| `apps/australian-accounting-power-bi/README.md` | trailing whitespace on lines 29, 32, 36 and 38 | `whitespace=-blank-at-eol` |
| `apps/australian-accounting-power-bi/docs/data-model.md` | trailing whitespace on lines 11, 14, 18 and 20 | `whitespace=-blank-at-eol` |
| `packages/elizabeth-anne-alexander/DATA-FLOW.md` | trailing whitespace on line 21 | `whitespace=-blank-at-eol` |
| `adapters/accounting-excel-toolkit/tests/test_static_guards.py` | blank line at end of file (line 1676) | `whitespace=-blank-at-eof` |

Cargo tests later replaced `test_static_guards.py`, and its attribute was removed with it.

## Contract provenance

`contracts/xero-trial-balance-v1/` is the data-only authority for the exporter-owned
`xero-tb-csv.v1` corpus. `expected_results.json` and the 3 fixtures were moved with
`git mv` from `packages/xero-trial-balance-export/evaluation/xero_tb_integrity/` (exporter
source commit `2a0966e89e5f8daa587be8466f988d9adc16003a`), so the blobs are byte-identical:
`1568687d5ccc809d0267d024b34869061cf10d436a28501e57888314238add91` (expected results),
`2cbe9997a8e7210936ff3c59b5d3fdb0041c1b375b0f9c88cf9ee30d0f356a09` (passing),
`702175df967b2854e7897cd27fdc4aca441e21b52438381108fabe88ff3153e4` (movement rejection) and
`ec757f12d13866360fbab189228ebb425893c6f8b299809c6f8567bf5817c64b` (YTD rejection). The
ledger-review gate's vendored copy under `tests/conformance/xero_trial_balance_v1/` (pinned
to exporter commit `f87b5e4e224b930b3f6d9c9c43e365a9d4ea98d4` and byte-identical) was removed
with its `UPSTREAM.json`, the `MANIFEST.in` line and the packaging test that asserted it,
after every consumer read the root authority. `schema.csv` is exactly the 10-column header
plus one LF and `SHA256SUMS` covers all 6 files. The exporter runner, its evaluation
README and `tests/test_evaluation_pack.py` read the root contract; the readiness,
monthly-close and ledger-review suites gained root-contract tests; the Excel adapter and
Power BI suites verify the same files with the standard library only;
`tests/test_xero_trial_balance_contract.py` and `.github/workflows/joined-conformance.yml`
run the joined producer-to-consumer conformance with only the exporter's hash-locked runtime
installed. No duplicate copy of any fixture blob remains in the tree and no shared runtime
package was added.
