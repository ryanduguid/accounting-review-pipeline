# Releasing

Version 1.0.0 onwards ships the native `elizabeth-anne-alexander` executable on an
immutable GitHub Release. The root caller
[release-elizabeth-anne-alexander.yml](../../.github/workflows/release-elizabeth-anne-alexander.yml)
calls Release Policy's `release-binary.yml` at a pinned commit on an annotated
`elizabeth-anne-alexander/vMAJOR.MINOR.PATCH` tag. PyPI gets
[one last version](#final-pypi-release). The workflow uploads nothing to
crates.io: the manifest's `publish = ["crates-io"]` only lets the owner upload the
crate by hand from the signed tag, following the
[crates.io release checks](../../docs/crates-io.md). Never build, upload or
replace release assets by hand, and tag only with the owner's explicit approval
for that release.

## Before tagging

1. In a reviewed pull request, set the same version in `VERSION`, the
   `[package] version` in `Cargo.toml` and `Cargo.lock` and `version` in
   `CITATION.cff` (which names the latest release until then), and make the first line
   of `RELEASE_NOTES.md` exactly `# vMAJOR.MINOR.PATCH`. The whole file becomes
   the release body.
2. From this directory, run the component checks:

    ```bash
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    cargo clippy --locked --all-targets --all-features -- -D warnings
    cargo test --locked --all-features
    cargo build --locked --release --bin elizabeth-anne-alexander
    ```

3. Merge, then wait until every check the caller's `required-checks` names has
   succeeded in the push run of `main`'s head. The release refuses a tag on any
   other commit, or one whose checks are missing, skipped or failed.
4. Rehearse the release from `main` with a dry run:

    ```bash
    gh workflow run release-elizabeth-anne-alexander.yml --repo ryanduguid/accounting-review-pipeline --ref main
    ```

    Dispatch it only once step 3's checks have passed on `main`'s head. A
    manual dispatch runs the same checks, 6 target builds, admission, SBOMs and
    attestations for `main`'s head, and creates no tag or release. Merge nothing
    to `main` from the dispatch until the run's
    `release / require the consumer's mandatory checks` job has passed: its
    `main-matches` gate refuses a commit that is no longer `main`'s head.
5. Confirm release immutability from an operator session with repository
   Administration read access; the workflow token cannot read it:

    ```bash
    gh api -H "X-GitHub-Api-Version: 2026-03-10" repos/ryanduguid/accounting-review-pipeline/immutable-releases --jq .enabled
    ```

    Do not push the tag unless the output is exactly `true`.
6. Tag `main`'s head and push only that tag:

    ```bash
    git fetch origin main
    git tag -a elizabeth-anne-alexander/v1.0.0 -m "elizabeth-anne-alexander/v1.0.0" origin/main
    git push origin elizabeth-anne-alexander/v1.0.0
    ```

The workflow runs `cargo test --locked` and builds `elizabeth-anne-alexander` with
`cargo-auditable` on each target, checks static linkage and `elizabeth-anne-alexander --version`,
audits the embedded dependency list against RustSec, then publishes 17 assets:

| Asset | Contents |
| --- | --- |
| `elizabeth-anne-alexander-<version>.zip`, `.tar.gz` | deterministic source archives |
| `elizabeth-anne-alexander-<version>.spdx.json` | SPDX SBOM of the source |
| `elizabeth-anne-alexander-<version>-x86_64-unknown-linux-musl.tar.gz`, `aarch64-unknown-linux-musl.tar.gz` | static Linux `elizabeth-anne-alexander` with `LICENSE`, `NOTICE`, `README.md` and the licence files under [Third-party licence notices](#third-party-licence-notices) |
| `elizabeth-anne-alexander-<version>-x86_64-unknown-linux-musl.spdx.json`, `aarch64-unknown-linux-musl.spdx.json` | SBOMs of the Linux executables |
| `elizabeth-anne-alexander-<version>-x86_64-apple-darwin.tar.gz`, `aarch64-apple-darwin.tar.gz` | macOS `elizabeth-anne-alexander` with the same documents |
| `elizabeth-anne-alexander-<version>-x86_64-apple-darwin.spdx.json`, `aarch64-apple-darwin.spdx.json` | SBOMs of the macOS executables |
| `elizabeth-anne-alexander-<version>-x86_64-pc-windows-msvc.zip`, `aarch64-pc-windows-msvc.zip` | Windows `elizabeth-anne-alexander.exe` with the same documents |
| `elizabeth-anne-alexander-<version>-x86_64-pc-windows-msvc.spdx.json`, `aarch64-pc-windows-msvc.spdx.json` | SBOMs of the Windows executables |
| `SHA256SUMS` | digests of the 15 files above |
| `elizabeth-anne-alexander-<version>.intoto.jsonl` | signed provenance bundle |

If any gate fails, inspect it before touching the tag or draft. An existing
release is never replaced; cut a new version instead.

## Final PyPI release

1.0.0 is the last version PyPI gets. After the GitHub release is published, the
caller's `wheels` job verifies the 6 platform archives, and
[tools/pypi_wheel.py](../../tools/pypi_wheel.py) wraps their executables, byte
for byte, in wheels. Its `pypi` job then publishes them. PyPI trusts exactly this
publisher, so keep the file name and environment:

| Field | Value |
| --- | --- |
| Repository | `ryanduguid/accounting-review-pipeline` |
| Workflow | `release-elizabeth-anne-alexander.yml` |
| Environment | `pypi-elizabeth-anne-alexander` |

Both jobs run only for `elizabeth-anne-alexander/v1.0.0`; a dry run and every later tag skip
them. Before tagging, check that the environment exists and prints
`elizabeth-anne-alexander/v*`:

```bash
gh api repos/ryanduguid/accounting-review-pipeline/environments/pypi-elizabeth-anne-alexander/deployment-branch-policies --jq '.branch_policies[].name'
```

If the `pypi` job fails, the GitHub release stands: fix the cause and re-run the
failed job within 7 days, whilst its wheels are kept.

## Third-party licence notices

Each native archive must include `LICENSE`, `NOTICE`, `README.md`,
`Python-LICENSE.txt`, `Rust-COPYRIGHT-library.html`,
`THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt` beside `elizabeth-anne-alexander`
(`elizabeth-anne-alexander.exe` on Windows). The caller lists `data/Python-LICENSE.txt`,
`data/Rust-COPYRIGHT-library.html`, `data/THIRD-PARTY-LICENSES.txt` and
`data/Unicode-LICENSE.txt` as `data-files`. The workflow ships each beside the
executable under its file name, and refuses an archive whose copy differs
from the tagged file. The source archives keep them under `data/`.

`THIRD-PARTY-LICENSES.txt` holds the licence texts and copyright notices of the
crates the executables are built from for the 6 release targets, followed by
musl's `COPYRIGHT`. cargo-about generates it from `Cargo.lock` with
`about.toml` and `about.hbs`. The `dependency-audit` CI job fails when the
committed file differs, when cargo-about warns, or when a licence text keeps a
template placeholder such as `<year>`. After any change to `Cargo.lock`,
`about.toml` or `about.hbs`, regenerate it from this directory with cargo-about
0.9.3:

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
`Python-LICENSE.txt` is CPython's licence, for the code that `NOTICE` names as
ported from or adapting CPython.
`Unicode-LICENSE.txt` covers the Unicode Character Database 17.0.0 data behind
`src/tables.rs`; update it when the tables are regenerated from a newer Unicode
version.

## Verify a release

Download an explicit tag and target, never `latest`. The signer digest comes
from the caller at the tagged commit, so the recipe stays right when the pin moves:

```bash
tag=elizabeth-anne-alexander/v1.0.0
repo=ryanduguid/accounting-review-pipeline
version="${tag#elizabeth-anne-alexander/v}"
asset="elizabeth-anne-alexander-${version}-x86_64-unknown-linux-musl.tar.gz"  # or -x86_64-pc-windows-msvc.zip
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-elizabeth-anne-alexander.yml?ref=$release_commit" \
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
attestation check without the pins, is not enough. Then unpack the archive and confirm that it holds
`elizabeth-anne-alexander`, `LICENSE`, `NOTICE`, `README.md`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and
`Unicode-LICENSE.txt`, and that each licence file equals its copy under
`data/` at the tag.

## Historical Python releases

The 0.2.x releases were Python distributions.

Standalone releases through `v0.2.1` were published from the `xero-ledger-review-gate`
repository, which was retired in September 2026; `v0.2.1` remains on
[PyPI](https://pypi.org/project/elizabeth-anne-alexander/#history).
Maintained releases starting with `elizabeth-anne-alexander/v0.2.2` use the
[Accounting Review Pipeline release history](https://github.com/ryanduguid/accounting-review-pipeline/releases).
A separate changelog is intentionally not maintained. The failed standalone
`v0.2.0` tag remains historical and must not be moved or reused.

The Python releases were built by GitHub Actions from an annotated tag on the exact `main` commit. Do not build or upload package assets by hand.

### Before tagging a Python release

1. Merge the release pull request and require every `main` check to pass.
2. Enable release immutability in the repository settings.
3. From an operator session authenticated with repository Administration read access, run:

    ```bash
    gh api -H "X-GitHub-Api-Version: 2026-03-10" repos/ryanduguid/accounting-review-pipeline/immutable-releases --jq .enabled
    ```

    Do not push the tag unless the output is exactly `true`. The Actions `GITHUB_TOKEN` cannot be granted repository Administration read access, so the tag workflow cannot perform this preflight itself.
4. Confirm `elizabeth_anne_alexander/version.py` matches the `RELEASE_NOTES.md` heading and `uv lock --check` passes.
5. Create the annotated component tag on current remote `main`, for example `git tag -a elizabeth-anne-alexander/v0.2.6 -m "elizabeth-anne-alexander/v0.2.6"` (or `-s` when signing is configured), then push only that tag.

The workflow runs the locked tests, builds the wheel and source distribution once, generates an SPDX 2.3 SBOM for the wheel and `SHA256SUMS`, records GitHub provenance and an SBOM attestation, then publishes the completed draft. An existing release is never overwritten.

### Historical v0.2.1 verification

The retired `xero-ledger-review-gate` repository no longer hosts this release, so
the commands below no longer run; they record how it was verified. The v0.2.1
files remain on [PyPI](https://pypi.org/project/elizabeth-anne-alexander/0.2.1/).

The standalone rollback release was verified with:

```bash
tag=v0.2.1
repo=ryanduguid/xero-ledger-review-gate
wheel="elizabeth_anne_alexander-${tag#v}-py3-none-any.whl"
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
gh release download "$tag" -R "$repo" --dir "release-$tag"
cd "release-$tag"
sha256sum --check SHA256SUMS
gh attestation verify "$wheel" --owner ryanduguid \
  --source-digest "$release_commit" \
  --source-ref "refs/tags/$tag" \
  --signer-workflow ryanduguid/release-policy/.github/workflows/release-python.yml \
  --signer-digest 1ef826004b2dfa7a886e9415156a48ed675a8ca5
gh attestation verify "$wheel" --owner ryanduguid \
  --predicate-type https://spdx.dev/Document/v2.3 \
  --source-digest "$release_commit" \
  --source-ref "refs/tags/$tag" \
  --signer-workflow ryanduguid/release-policy/.github/workflows/release-python.yml \
  --signer-digest 1ef826004b2dfa7a886e9415156a48ed675a8ca5
gh release view "$tag" -R "$repo" --json isImmutable
gh release verify "$tag" -R "$repo"
gh release verify-asset "$tag" "$wheel" -R "$repo"
```

The `v0.2.1` certificate retains the repository's historical
`xero-ai-review-gateway` source identity, so its attestation checks are
owner-scoped and then bound to the exact source digest, source ref, workflow
and signer digest. Releases cut after the rename and shared Python-policy
migration use the current repository identity and hardened policy digest.

### Namespaced Python release verification

Download and verify the last Python release:

```bash
tag=elizabeth-anne-alexander/v0.2.6
repo=ryanduguid/accounting-review-pipeline
version="${tag#elizabeth-anne-alexander/v}"
wheel="elizabeth_anne_alexander-${version}-py3-none-any.whl"
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-elizabeth-anne-alexander.yml?ref=$release_commit" \
  | sed -n 's#.*release-policy/\.github/workflows/[a-z-]*\.yml@\([0-9a-f]\{40\}\).*#\1#p')"
test -n "$policy_sha"
gh release download "$tag" -R "$repo" --dir "release-$tag"
cd "release-$tag"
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
gh release view "$tag" -R "$repo" --json isImmutable
gh release verify "$tag" -R "$repo"
gh release verify-asset "$tag" "$wheel" -R "$repo"
```

### Historical v0.1.1 verification

The retired repository no longer hosts this release and PyPI has no copy, so the
commands below only record how it was verified.

The immutable `v0.1.1` release predates the identity change. Its asset names remain `xero_ai_review_gateway-*`; verify those historical bytes against the renamed repository rather than relabelling them:

```bash
gh release download v0.1.1 -R ryanduguid/xero-ledger-review-gate --dir release-v0.1.1
cd release-v0.1.1
sha256sum --check SHA256SUMS
historical_source=9079691d9e20f4af9f1b2583110b0a85d680d690
gh attestation verify xero_ai_review_gateway-0.1.1-py3-none-any.whl \
  --owner ryanduguid \
  --source-digest "$historical_source" \
  --source-ref refs/tags/v0.1.1 \
  --signer-workflow ryanduguid/xero-ai-review-gateway/.github/workflows/release.yml \
  --signer-digest "$historical_source"
gh attestation verify xero_ai_review_gateway-0.1.1-py3-none-any.whl \
  --owner ryanduguid \
  --predicate-type https://spdx.dev/Document/v2.3 \
  --source-digest "$historical_source" \
  --source-ref refs/tags/v0.1.1 \
  --signer-workflow ryanduguid/xero-ai-review-gateway/.github/workflows/release.yml \
  --signer-digest "$historical_source"
gh release view v0.1.1 -R ryanduguid/xero-ledger-review-gate --json isImmutable
```

Release `v0.1.1` predates release-level attestations. Its checksum and exact
asset attestations remain verifiable, but `gh release verify` and
`gh release verify-asset` correctly report that no tag attestation exists.

If any gate fails, inspect it before touching the tag or draft. Never move a published tag.
