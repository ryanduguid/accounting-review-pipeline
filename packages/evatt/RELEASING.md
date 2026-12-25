# Releasing

Version 1.0.0 onwards ships the native `evatt` executable on an immutable
GitHub Release. The root caller
[release-evatt.yml](../../.github/workflows/release-evatt.yml) calls Release
Policy's `release-binary.yml` at a pinned commit on an annotated
`evatt/vMAJOR.MINOR.PATCH` tag. `Cargo.toml` sets `publish = false` and the
caller sets `crate-registry: none`, so nothing is published to crates.io or
PyPI. Never build, upload or replace release assets by hand, and tag only with
the owner's explicit approval for that release. A clean `verify` is not a
reason to release, and a release is not authority to disclose any client file.

evatt has no standalone release history. It was written in this repository, and
every release it has uses a namespaced tag `evatt/vMAJOR.MINOR.PATCH` published
from the
[Accounting Review Pipeline release history](https://github.com/ryanduguid/accounting-review-pipeline/releases).
A separate changelog is intentionally not maintained; `RELEASE_NOTES.md` is the
record.

## Before tagging

1. In a reviewed pull request, set the same version in `VERSION`, the
   `[package] version` in `Cargo.toml` and `Cargo.lock`, and make the first
   line of `RELEASE_NOTES.md` exactly `# vMAJOR.MINOR.PATCH`. The whole file
   becomes the release body.
2. From this directory, run the component checks:

    ```bash
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    cargo clippy --locked --all-targets --all-features -- -D warnings
    cargo test --locked --all-features
    cargo build --locked --release --bin evatt
    ```

3. Merge, then wait until every check the caller's `required-checks` names has
   succeeded in the push run of `main`'s head. The release refuses a tag on any
   other commit, or one whose checks are missing, skipped or failed.
4. Rehearse the release from `main` with a dry run:

    ```bash
    gh workflow run release-evatt.yml --repo ryanduguid/accounting-review-pipeline --ref main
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
    git tag -a evatt/v1.0.0 -m "evatt/v1.0.0" origin/main
    git push origin evatt/v1.0.0
    ```

The workflow runs `cargo test --locked` and builds `evatt` with
`cargo-auditable` on each target, checks static linkage on Linux and Windows,
system-library Mach-O linkage on macOS and `evatt --version`,
audits the embedded dependency list against RustSec, then publishes 17 assets:

| Asset | Contents |
| --- | --- |
| `evatt-<version>.zip`, `.tar.gz` | deterministic source archives |
| `evatt-<version>.spdx.json` | SPDX SBOM of the source |
| `evatt-<version>-x86_64-unknown-linux-musl.tar.gz`, `aarch64-unknown-linux-musl.tar.gz` | static Linux `evatt` with `LICENSE`, `NOTICE`, `README.md` and the licence files under [Third-party licence notices](#third-party-licence-notices) |
| `evatt-<version>-x86_64-unknown-linux-musl.spdx.json`, `aarch64-unknown-linux-musl.spdx.json` | SBOMs of the Linux executables |
| `evatt-<version>-x86_64-apple-darwin.tar.gz`, `aarch64-apple-darwin.tar.gz` | macOS `evatt` with the same documents |
| `evatt-<version>-x86_64-apple-darwin.spdx.json`, `aarch64-apple-darwin.spdx.json` | SBOMs of the macOS executables |
| `evatt-<version>-x86_64-pc-windows-msvc.zip`, `aarch64-pc-windows-msvc.zip` | Windows `evatt.exe` with the same documents |
| `evatt-<version>-x86_64-pc-windows-msvc.spdx.json`, `aarch64-pc-windows-msvc.spdx.json` | SBOMs of the Windows executables |
| `SHA256SUMS` | digests of the 15 files above |
| `evatt-<version>.intoto.jsonl` | signed provenance bundle |

If any gate fails, inspect it before touching the tag or draft. Never move a
published tag. Cut a new version rather than rewriting history.

## Third-party licence notices

Each native archive must include `LICENSE`, `NOTICE`, `README.md`,
`Python-LICENSE.txt`, `Rust-COPYRIGHT-library.html`,
`THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt` beside `evatt`
(`evatt.exe` on Windows). The caller lists `data/Python-LICENSE.txt`,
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
adapting CPython. `Unicode-LICENSE.txt` covers the Unicode Character Database
16.0.0 data behind `src/tables.rs` and `unicode-normalization` 0.1.24; update
it when the tables or dependency are regenerated from a newer Unicode version.

## Verify a release

Download an explicit tag and target, never `latest`. The signer digest comes
from the caller at the tagged commit, so the recipe stays right when the pin
moves:

```bash
tag=evatt/v1.0.0
repo=ryanduguid/accounting-review-pipeline
version="${tag#evatt/v}"
asset="evatt-${version}-x86_64-unknown-linux-musl.tar.gz"  # or -x86_64-pc-windows-msvc.zip
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-evatt.yml?ref=$release_commit" \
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
confirm that it holds `evatt` (`evatt.exe` on Windows), `LICENSE`, `NOTICE`,
`README.md`, `Python-LICENSE.txt`, `Rust-COPYRIGHT-library.html`,
`THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt`, and that each licence
file equals its copy under `data/` at the tag.

## Historical Python releases

The 0.2.x releases were Python distributions built by the removed Python caller
from an annotated tag on the exact `main` commit: a GitHub release with the
wheel, source distribution, `SHA256SUMS`, an SPDX 2.3 SBOM and the provenance
and SBOM attestations, and nothing published to any index.

```bash
tag=evatt/v0.2.0
repo=ryanduguid/accounting-review-pipeline
version="${tag#evatt/v}"
wheel="evatt-${version}-py3-none-any.whl"
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-evatt.yml?ref=$release_commit" \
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
