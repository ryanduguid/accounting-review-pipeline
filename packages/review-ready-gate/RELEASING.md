# Releasing

Version 1.0.0 onwards ships the native `review-ready` executable on an immutable
GitHub Release. The root caller
[release-review-ready-gate.yml](../../.github/workflows/release-review-ready-gate.yml)
calls Release Policy's `release-binary.yml` at a pinned commit on an annotated
`review-ready-gate/vMAJOR.MINOR.PATCH` tag. PyPI gets
[one last version](#final-pypi-release). The workflow uploads nothing to
crates.io: the manifest's
`publish = ["crates-io"]` only lets the owner upload the crate by hand from the
signed tag, following the [crates.io release checks](../../docs/crates-io.md).
Never build, upload or replace release assets by hand, and
tag only with the owner's explicit approval for that release.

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
    cargo build --locked --release --bin review-ready
    ```

3. Merge, then wait until every check the caller's `required-checks` names has
   succeeded in the push run of `main`'s head. The release refuses a tag on any
   other commit, or one whose checks are missing, skipped or failed.
4. Rehearse the release from `main` with a dry run:

    ```bash
    gh workflow run release-review-ready-gate.yml --repo ryanduguid/accounting-review-pipeline --ref main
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
    git tag -a review-ready-gate/v1.4.2 -m "review-ready-gate/v1.4.2" origin/main
    git push origin review-ready-gate/v1.4.2
    ```

The workflow runs `cargo test --locked` and builds `review-ready` with
`cargo-auditable` on each target, checks static linkage and `review-ready --version`,
audits the embedded dependency list against RustSec, then publishes 17 assets:

| Asset | Contents |
| --- | --- |
| `review-ready-gate-<version>.zip`, `.tar.gz` | deterministic source archives |
| `review-ready-gate-<version>.spdx.json` | SPDX SBOM of the source |
| `review-ready-gate-<version>-x86_64-unknown-linux-musl.tar.gz`, `aarch64-unknown-linux-musl.tar.gz` | static Linux `review-ready` with `LICENSE`, `NOTICE`, `README.md` and the licence files under [Third-party licence notices](#third-party-licence-notices) |
| `review-ready-gate-<version>-x86_64-unknown-linux-musl.spdx.json`, `aarch64-unknown-linux-musl.spdx.json` | SBOMs of the Linux executables |
| `review-ready-gate-<version>-x86_64-apple-darwin.tar.gz`, `aarch64-apple-darwin.tar.gz` | macOS `review-ready` with the same documents |
| `review-ready-gate-<version>-x86_64-apple-darwin.spdx.json`, `aarch64-apple-darwin.spdx.json` | SBOMs of the macOS executables |
| `review-ready-gate-<version>-x86_64-pc-windows-msvc.zip`, `aarch64-pc-windows-msvc.zip` | Windows `review-ready.exe` with the same documents |
| `review-ready-gate-<version>-x86_64-pc-windows-msvc.spdx.json`, `aarch64-pc-windows-msvc.spdx.json` | SBOMs of the Windows executables |
| `SHA256SUMS` | digests of the 15 files above |
| `review-ready-gate-<version>.intoto.jsonl` | signed provenance bundle |

From 1.0.1, each release executable records the tagged commit in the
`producer` block of the packs it writes. The release build does not set
`ACCOUNTING_REVIEW_SOURCE_COMMIT`, so the command falls back to the
`GITHUB_SHA` GitHub Actions gives that build. The 1.0.0 executables, and a local
build without either variable, record `unknown`.

If any gate fails, inspect it before touching the tag or draft. An existing
release is never replaced; cut a new version instead.

## Final PyPI release

1.4.2 is the last version PyPI gets. After the GitHub release is published, the
caller's `wheels` job verifies the 6 platform archives, and
[tools/pypi_wheel.py](../../tools/pypi_wheel.py) wraps their executables, byte
for byte, in wheels. Its `pypi` job then publishes them. PyPI trusts exactly this
publisher, so keep the file name and environment:

| Field | Value |
| --- | --- |
| Repository | `ryanduguid/accounting-review-pipeline` |
| Workflow | `release-review-ready-gate.yml` |
| Environment | `pypi-review-ready-gate` |

Both jobs run only for `review-ready-gate/v1.4.2`; a dry run and every later tag skip
them. Before tagging, check that the environment exists and prints
`review-ready-gate/v*`:

```bash
gh api repos/ryanduguid/accounting-review-pipeline/environments/pypi-review-ready-gate/deployment-branch-policies --jq '.branch_policies[].name'
```

If the `pypi` job fails, the GitHub release stands: fix the cause and re-run the
failed job within 7 days, whilst its wheels are kept.

## Third-party licence notices

Each native archive must include `LICENSE`, `NOTICE`, `README.md`,
`Python-LICENSE.txt`, `Rust-COPYRIGHT-library.html`,
`THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt` beside `review-ready`
(`review-ready.exe` on Windows). The caller lists `data/Python-LICENSE.txt`,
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
tag=review-ready-gate/v1.4.2
repo=ryanduguid/accounting-review-pipeline
version="${tag#review-ready-gate/v}"
asset="review-ready-gate-${version}-x86_64-unknown-linux-musl.tar.gz"  # or -x86_64-pc-windows-msvc.zip
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-review-ready-gate.yml?ref=$release_commit" \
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
attestation check without the pins, is not enough. For a release cut after
the licence files were added, then unpack the archive and confirm that it holds
`review-ready`, `LICENSE`, `NOTICE`, `README.md`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and
`Unicode-LICENSE.txt`, and that each licence file equals its copy under
`data/` at the tag. Earlier archives hold only the executable, `LICENSE`,
`NOTICE` and `README.md`.

A `READY` pack is a review aid. It does not approve a client file or authorise a
software release.

## Historical Python releases

Version 1.0.0 replaced the Python distribution with the `review-ready` Rust
binary. The Python tags, PyPI artefacts and release history remain historical
records. Do not move or reuse them. Standalone releases through `v0.1.1` came
from the retired `workpaper-review-gate` repository; namespaced Python releases
came from Accounting Review Pipeline. The protected `v0.1.0` tag failed before
publication and must not be reused. Once published, the native 1.0.0 release
supersedes 0.3.0, the last Python release on PyPI; 1.4.2 is the last release there.
