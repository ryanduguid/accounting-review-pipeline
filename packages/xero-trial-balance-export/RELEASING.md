# Releasing

The owner approved the native route for 1.0.0: from 1.0.0 the `export-tb` and
`xero-tb-auth` executables ship only on an immutable GitHub Release. The root caller
[release-xero-trial-balance-export.yml](../../.github/workflows/release-xero-trial-balance-export.yml)
calls Release Policy's `release-binary.yml`, which signs the release provenance, at a
pinned commit on an annotated `xero-trial-balance-export/vMAJOR.MINOR.PATCH` tag.
That file name is the one PyPI trusts for the [final PyPI release](#final-pypi-release);
1.0.0 to 1.0.2 came from `release-xero-trial-balance-export-native.yml`.
The manifest keeps `publish = ["crates-io"]`, so the caller declares
`crate-registry: crates-io`, but the workflow only checks that declaration and
uploads nothing to crates.io. 1.0.0 was uploaded to crates.io by hand
from its signed tag with the owner's approval; a later version is uploaded the
same way, only after the owner approves it. Each native release needs
the owner's approval of its route, version and commit. Never build, upload or
replace release assets by hand. The Python procedure under
[Historical Python releases](#historical-python-releases) records the 0.1.x releases.

## Archive contents

Each candidate archive must include `LICENSE`, `NOTICE`, `README.md`,
`cacert.pem`, `certifi-LICENSE`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and
`Unicode-LICENSE.txt` alongside both commands. The caller lists
`data/cacert.pem`, `data/certifi-LICENSE`, `data/Python-LICENSE.txt`,
`data/Rust-COPYRIGHT-library.html`, `data/THIRD-PARTY-LICENSES.txt` and
`data/Unicode-LICENSE.txt` as `data-files`. The workflow ships each beside the
executables under its file name with `LICENSE`, `NOTICE` and `README.md`, and
refuses an archive whose copy differs from the tagged file. The source archives
keep them under `data/`.

`THIRD-PARTY-LICENSES.txt` holds the licence texts and copyright notices of the
crates the executables are built from, across the 6 release targets, followed
by musl's `COPYRIGHT`. cargo-about generates it from `Cargo.lock` with
`about.toml` and `about.hbs`. The `dependency-audit` CI job fails when the
committed file differs, when cargo-about warns, or when a licence text keeps a
template placeholder such as `<year>`. After any change to `Cargo.lock`,
`about.toml` or `about.hbs`, regenerate it from this directory with
cargo-about 0.9.3:

```bash
cargo install cargo-about@0.9.3 --locked --features cli
cargo fetch --locked
messages="$(mktemp)"
cargo about generate --frozen --fail -o data/THIRD-PARTY-LICENSES.txt about.hbs 2> "$messages"
echo "exit $?"; cat "$messages"
grep -e WARN -e ERROR "$messages"
grep -iF -e '<year>' -e '<owner>' data/THIRD-PARTY-LICENSES.txt
```

Commit the file only if the generator exits 0 and neither `grep` prints
anything. A clarification in `about.toml` whose checksum no longer matches
draws only a `[WARN]` line, and cargo-about then substitutes a standard licence
text without the crate's copyright lines; read the crate's new licence file
before updating the clarification. A crate with no licence that `accepted`
allows fails generation.

`Rust-COPYRIGHT-library.html` is the unmodified
`share/doc/rust/COPYRIGHT-library.html` that the `rustc` component of the
toolchain pinned in `rust-toolchain.toml` installs under its sysroot. The musl
section at the end of `about.hbs` holds the `COPYRIGHT` file of the musl
release that the pinned toolchain bundles for its musl targets. The
`dependency-audit` job compares the HTML file with the pinned toolchain's copy
and reads the musl version from that toolchain's self-contained `libc.a`, so a
toolchain change fails it until both are current. After changing
`rust-toolchain.toml`, run from this directory:

```bash
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" data/Rust-COPYRIGHT-library.html
```

If the job reports another musl version, replace the text after the musl
heading in `about.hbs` with that release's `COPYRIGHT` from
<https://musl.libc.org/releases/>, update the version in the heading and the
version in `NOTICE`, then regenerate `THIRD-PARTY-LICENSES.txt`.
`Unicode-LICENSE.txt` covers the
Unicode Character Database 17.0.0 data behind `src/tables.rs`; update it when
the tables are regenerated from a newer Unicode version.
The CA bundle must match the SHA-256 recorded in `NOTICE`. It is the unmodified
MPL-2.0 source embedded in the executables, and recipients must receive its
source and licence notice. Preserve these files when installing or redistributing
the commands. This source availability requirement follows
[MPL-2.0 sections 3.1 to 3.4](https://www.mozilla.org/en-US/MPL/2.0/).

Apply steps 1 to 3 of the [crates.io release checks](../../docs/crates-io.md),
which concern the source package's contents. Run `cargo publish` only from the
signed tag after the GitHub release, once the owner approves the upload, then
apply step 4.

## Before tagging

1. In a reviewed pull request, set the same version in `VERSION`, the
   `[package] version` in `Cargo.toml` and `Cargo.lock` and `version` in
   `CITATION.cff`, and make the first line of `RELEASE_NOTES.md` exactly
   `# vMAJOR.MINOR.PATCH`. The whole file becomes the release body.
2. From this directory, run the component checks that the root `AGENTS.md` lists
   and the crates.io checks above. The workflow's smoke test requires
   `export-tb --version` and `xero-tb-auth --version` to exit 0 with a first line
   ending in the version. Both commands print `<command> <version>`, taking the
   version from `Cargo.toml`.
3. Merge, then wait until every check the caller's `required-checks` names has
   succeeded in the push run of `main`'s head. The release refuses a tag on any
   other commit, or one whose checks are missing, skipped or failed.
4. Rehearse the release from `main` with a dry run:

    ```bash
    gh workflow run release-xero-trial-balance-export.yml --repo ryanduguid/accounting-review-pipeline --ref main
    ```

    A manual dispatch runs the same checks, 6 target builds, admission, SBOMs
    and attestations for `main`'s head, and creates no tag or release. Download
    one target's build artefact (`binary-<run id>-<attempt>-<target>`, kept for
    3 days) and confirm that its archive holds both commands, `LICENSE`,
    `NOTICE`, `README.md`, `cacert.pem`, `certifi-LICENSE`,
    `Python-LICENSE.txt`, `Rust-COPYRIGHT-library.html`,
    `THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt`, that the SHA-256 of
    `cacert.pem` equals the digest in `NOTICE`, and that `LICENSE`, `NOTICE`
    and each of the 5 licence files equal their copies on `main` (the licence
    files under `data/`).
5. Confirm release immutability and the tag ruleset as steps 2 to 4 of the
   [Python procedure](#before-tagging-a-python-release) show. Do not push the
   tag unless the immutability check prints exactly `true` and the
   `Protect version tags` ruleset covers `refs/tags/xero-trial-balance-export/v*`
   with no bypass actor.
6. Tag `main`'s head with a signed annotated tag and push only that tag:

    ```bash
    git fetch origin main
    git tag -s xero-trial-balance-export/v1.0.3 -m "xero-trial-balance-export/v1.0.3" origin/main
    git push origin xero-trial-balance-export/v1.0.3
    ```

The workflow runs `cargo test --locked` and builds both commands with
`cargo-auditable` on each target, checks their linkage and `--version`, audits
the embedded dependency lists against RustSec, then publishes 17 assets:

| Asset | Contents |
| --- | --- |
| `xero-trial-balance-export-<version>.zip`, `.tar.gz` | deterministic source archives |
| `xero-trial-balance-export-<version>.spdx.json` | SPDX SBOM of the source |
| `xero-trial-balance-export-<version>-x86_64-unknown-linux-musl.tar.gz`, `aarch64-unknown-linux-musl.tar.gz` | static Linux `export-tb` and `xero-tb-auth` with the files under [Archive contents](#archive-contents) |
| `xero-trial-balance-export-<version>-x86_64-unknown-linux-musl.spdx.json`, `aarch64-unknown-linux-musl.spdx.json` | SBOMs of the Linux executables |
| `xero-trial-balance-export-<version>-x86_64-apple-darwin.tar.gz`, `aarch64-apple-darwin.tar.gz` | macOS executables with the same files |
| `xero-trial-balance-export-<version>-x86_64-apple-darwin.spdx.json`, `aarch64-apple-darwin.spdx.json` | SBOMs of the macOS executables |
| `xero-trial-balance-export-<version>-x86_64-pc-windows-msvc.zip`, `aarch64-pc-windows-msvc.zip` | Windows `export-tb.exe` and `xero-tb-auth.exe` with the same files |
| `xero-trial-balance-export-<version>-x86_64-pc-windows-msvc.spdx.json`, `aarch64-pc-windows-msvc.spdx.json` | SBOMs of the Windows executables |
| `SHA256SUMS` | digests of the 15 files above |
| `xero-trial-balance-export-<version>.intoto.jsonl` | signed provenance bundle |

If any gate fails, inspect it before touching the tag or draft. Never move,
delete or reuse a protected release tag; cut a new version instead.

## Final PyPI release

1.0.3 is the last version PyPI gets. After the GitHub release is published, the
caller's `wheels` job verifies the 6 platform archives, and
[tools/pypi_wheel.py](../../tools/pypi_wheel.py) wraps their executables, byte
for byte, in wheels. Its `pypi` job then publishes them. PyPI trusts exactly this
publisher, so keep the file name and environment:

| Field | Value |
| --- | --- |
| Repository | `ryanduguid/accounting-review-pipeline` |
| Workflow | `release-xero-trial-balance-export.yml` |
| Environment | `pypi-xero-trial-balance-export` |

Both jobs run only for `xero-trial-balance-export/v1.0.3`; a dry run and every later tag skip
them. Before tagging, check that the environment exists and prints
`xero-trial-balance-export/v*`:

```bash
gh api repos/ryanduguid/accounting-review-pipeline/environments/pypi-xero-trial-balance-export/deployment-branch-policies --jq '.branch_policies[].name'
```

If the `pypi` job fails, the GitHub release stands: fix the cause and re-run the
failed job within 7 days, whilst its wheels are kept.

## Verify a release

Download an explicit tag and target, never `latest`. The signer digest comes
from the caller at the tagged commit, so the recipe stays right when the pin moves:

```bash
tag=xero-trial-balance-export/v1.0.3
repo=ryanduguid/accounting-review-pipeline
version="${tag#xero-trial-balance-export/v}"
asset="xero-trial-balance-export-${version}-x86_64-unknown-linux-musl.tar.gz"  # or -x86_64-pc-windows-msvc.zip
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-xero-trial-balance-export.yml?ref=$release_commit" \
  | sed -n 's#.*release-policy/\.github/workflows/release-binary\.yml@\([0-9a-f]\{40\}\).*#\1#p')"
test -n "$policy_sha"
pins=(--repo "$repo" --source-ref "refs/tags/$tag" --source-digest "$release_commit"
      --signer-workflow ryanduguid/release-policy/.github/workflows/release-binary.yml
      --signer-digest "$policy_sha")
gh release download "$tag" -R "$repo" --pattern SHA256SUMS --pattern "$asset"
gh attestation verify SHA256SUMS "${pins[@]}"
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify "$asset" "${pins[@]}"
gh attestation verify "$asset" "${pins[@]}" --predicate-type https://spdx.dev/Document/v2.3
gh release view "$tag" -R "$repo" --json isImmutable --jq .isImmutable
gh release verify "$tag" -R "$repo"
gh release verify-asset "$tag" "$asset" -R "$repo"
```

Verify `SHA256SUMS` before trusting a digest it lists, expect `true` from the
immutability check, and fail closed on any mismatch. A checksum alone, or an
attestation check without the pins, is not enough. Then unpack the archive and
confirm that it holds both commands, `LICENSE`, `NOTICE`, `README.md`,
`cacert.pem`, `certifi-LICENSE`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and
`Unicode-LICENSE.txt`, and that each licence file equals its copy at the tag.

## Historical Python releases

Versions 0.1.x were Python releases, and 0.1.15 is the last. Their tags, PyPI
artefacts and release history remain historical records. Do not move or reuse
them.

The Accounting Review Pipeline
[releases](https://github.com/ryanduguid/accounting-review-pipeline/releases)
are canonical from `xero-trial-balance-export/v0.1.6` onward. Releases through
v0.1.4 were published from the standalone `xero-trial-balance-export` repository,
which was retired in September 2026; of those, only v0.1.4 is on
[PyPI](https://pypi.org/project/xero-trial-balance-export/#history).
A separate changelog is intentionally not maintained.

Releases are built by GitHub Actions from an annotated tag on the exact `main` commit. Do not create or upload release assets by hand.

### Protected v0.1.2 failed tag

The annotated `v0.1.2` tag in the standalone repository recorded commit `bd4cd417b06fb9dba3d6b36fbedbe544b1e0fec7`; the tag and its run went with that repository when it was retired. Release workflow run 31832080223 completed the tests, deterministic archives, checksums and both attestation steps, then failed safely at the immediate remote recheck because that GitHub CLI step did not receive `GH_TOKEN`. The publication step was skipped, and the authenticated release inventory confirmed that no v0.1.2 release or draft exists.

Do not reuse `v0.1.2` as a version number; `v0.1.3` is the recovery version.

### Protected xero-trial-balance-export/v0.1.5 failed tag

The annotated `xero-trial-balance-export/v0.1.5` tag is protected. Release
workflow run 33648952579 ran at commit `9b1cc3b8d1403c6779436b96f3f54e3202b9b407`, reached through tag
object `c979f669468c838e5f247ed60cdda728170d46a1`, and stopped in the read-only
consumer-test job because the clean runner had no `requirements-test.txt` and
therefore did not install `requests`. It created no draft, release or release
asset.

Those are the failed run's historical identifiers, not the tag's current ones.
`git ls-remote` and GitHub's ref API now return tag object
`7544c83b00e8d8332c4c51a6325327d7345d1a46`, peeling to commit
`ddbf527559035457082bbccfb8c10ba64c0d4f91`. Both commits have the same tree,
`622121e924cac737d032032df071270718ae089f`, and different parents, so no file
differs between them; when and why the tag came to name the second commit is
not recorded here, and this guide does not treat the discrepancy as resolved.
Verify against whichever identifier the check you are running needs: the
attestation for that run is bound to `9b1cc3b`, while a fresh `ls-remote`
answers `ddbf527`.

Do not move, delete or reuse that tag. Version 0.1.6 adds the complete pinned
test manifest required by the shared archive policy and is the recovery
version.

### Historical squash-boundary releases

Two tags in the retired standalone repository pointed at pull-request-side
commits that preceded their squash merges to `main`. They were intentional
historical exceptions outside `main` ancestry:

| Release | Tag object | Peeled commit |
| --- | --- | --- |
| `v0.1.1` | `aeee63b723fcf5276f9375769668c865b19ba8bb` | `d9b4cfd9ee8398c30dbe64b4ba2254aca900c006` |
| `v0.1.3` | `e52022b2e81c1920619d66e77b388b44876c8337` | `8586a960b4fd08dd0cd68be28fcac811a20a2e0c` |

Those tags went with the retired repository, so the table is their record.
Every future release tag must point to a commit reachable from protected `main`.

### Before tagging a Python release

1. Merge the release pull request and require every `main` check to pass.
2. Enable release immutability in the repository settings.
3. From an operator session authenticated with repository Administration read access, run:

    ```bash
    gh api -H "X-GitHub-Api-Version: 2026-03-10" repos/ryanduguid/accounting-review-pipeline/immutable-releases --jq .enabled
    ```

    Do not push the tag unless the output is exactly `true`. The Actions `GITHUB_TOKEN` cannot be granted repository Administration read access, so the tag workflow cannot perform this preflight itself.
4. Confirm the active `Protect version tags` ruleset includes
   `refs/tags/xero-trial-balance-export/v*`, has no bypass actor, allows
   creation, and blocks tag updates and deletion:

    ```bash
    ruleset_id="$(gh api -H "X-GitHub-Api-Version: 2026-03-10" repos/ryanduguid/accounting-review-pipeline/rulesets --jq '.[] | select(.name == "Protect version tags" and .target == "tag" and .enforcement == "active") | .id')"
    test -n "$ruleset_id"
    gh api -H "X-GitHub-Api-Version: 2026-03-10" "repos/ryanduguid/accounting-review-pipeline/rulesets/$ruleset_id" --jq '{enforcement, bypass_actors, conditions, rules}'
    ```

    Stop unless the returned configuration has an empty `bypass_actors` array,
    includes the exact namespaced tag prefix, and contains active `update` and
    `deletion` rules but no `creation` rule. This protection is required because
    immutable-release protection begins only when a draft is published.
5. In a clean environment, install `requirements-test.txt` with the release
   policy's exact dependency constraints and run the full suite:

    ```bash
    python -m pip install --disable-pip-version-check --no-deps --only-binary :all: --requirement requirements-test.txt
    python -B -m unittest discover -s tests -v
    ```

6. Confirm the versions in `pyproject.toml` and `uv.lock` match the first line of
   `RELEASE_NOTES.md` (`# vX.Y.Z`).
7. Fetch current remote `main`, create a namespaced annotated tag on that exact
   commit, for example `git tag -a xero-trial-balance-export/v0.1.15 -m "xero-trial-balance-export v0.1.15"`
   (or `-s` when signing is configured), then push only that tag.

The workflow runs the locked test suite, builds the wheel and source
distribution once, generates an SPDX 2.3 SBOM for the wheel and `SHA256SUMS`,
records GitHub provenance and an SBOM attestation, then publishes the completed
draft. The caller's `pypi` job then publishes that exact wheel and source
distribution to PyPI through the `pypi-xero-trial-balance-export` environment and
trusted publisher. Releases through v0.1.6 were source archives; from v0.1.7 the
release assets are the wheel and source distribution.

The authenticated release inventory must prove that no release or draft already uses the tag. The workflow creates the candidate as a draft, finds that draft through the all-releases API, and addresses it only by release ID. Before publication it verifies the exact notes, asset names and digests, then rechecks that the remote annotated tag and `main` still peel to the tested workflow commit. After publication it checks immutability, latest-release classification, digests and every release attestation. A failure after draft creation leaves that draft for deliberate inspection; an earlier failure may leave no draft, as v0.1.2 demonstrated. Query the authenticated release inventory, preserve the failed tag and do not replace or rerun blindly. The immediate pre-publication check narrows, but cannot make atomic, the residual race with a concurrent merge to `main`; do not merge other work during a release run, and rely on the no-bypass tag ruleset to prevent tag movement.

Verify a downloaded Python release with:

```bash
tag=xero-trial-balance-export/v0.1.15
repo=ryanduguid/accounting-review-pipeline
version="${tag#xero-trial-balance-export/v}"
wheel="xero_trial_balance_export-${version}-py3-none-any.whl"
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-xero-trial-balance-export.yml?ref=$release_commit" \
  | sed -n 's#.*release-policy/\.github/workflows/[a-z-]*\.yml@\([0-9a-f]\{40\}\).*#\1#p')"
test -n "$policy_sha"
release_dir="release-${tag//\//-}"
gh release download "$tag" -R "$repo" --dir "$release_dir"
cd "$release_dir"
sha256sum --check SHA256SUMS
gh attestation verify "$wheel" -R "$repo" \
  --source-digest "$release_commit" \
  --source-ref "refs/tags/$tag" \
  --signer-workflow ryanduguid/release-policy/.github/workflows/release-python.yml \
  --signer-digest "$policy_sha"
gh attestation verify "$wheel" -R "$repo" \
  --predicate-type https://spdx.dev/Document/v2.3 \
  --source-digest "$release_commit" \
  --source-ref "refs/tags/$tag" \
  --signer-workflow ryanduguid/release-policy/.github/workflows/release-python.yml \
  --signer-digest "$policy_sha"
gh release view "$tag" -R "$repo" --json isImmutable,tagName \
  | jq -e --arg tag "$tag" \
      '.isImmutable == true and .tagName == $tag'
gh release verify "$tag" -R "$repo"
gh release verify-asset "$tag" "$wheel" -R "$repo"
```

If any gate fails, inspect it before touching the draft. Never move, delete or reuse a protected release tag, whether or not publication completed.
