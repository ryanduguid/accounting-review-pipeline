# Releasing

Version 1.0.0 onwards ships the native `close-control` executable on an immutable
GitHub Release. The root caller
[release-monthly-close-control-plane.yml](../../.github/workflows/release-monthly-close-control-plane.yml)
calls Release Policy's `release-binary.yml` at a pinned commit on an annotated
`monthly-close-control-plane/vMAJOR.MINOR.PATCH` tag. The PyPI project is
archived and takes no more uploads; 1.9.0 is its last version. The
workflow uploads nothing to crates.io: the manifest's
`publish = ["crates-io"]` only lets the owner upload the crate by hand from the
signed tag, following the [crates.io release checks](../../docs/crates-io.md).
Never build, upload or replace release assets by hand, and
tag only with the owner's explicit approval for that release.

## Before tagging

1. In a reviewed pull request, set the same version in `VERSION`, the
   `[package] version` in `Cargo.toml` and `Cargo.lock`, `version` in the
   Claude Code plugin's `.claude-plugin/plugin.json`, `version` in
   `server.json`, the default versions in
   `install.sh` and `install.ps1`, and the pinned installer version references
   in root `README.md` and `skills/close-review/SKILL.md` (switching to the
   pinned-tag direct download recipe once a release tag ships the installers),
   and make the first line of `RELEASE_NOTES.md` exactly `# vMAJOR.MINOR.PATCH`.
   The whole file becomes the release body.
2. From this directory, run the component checks:

    ```bash
    cargo fmt --check
    cargo clippy --locked --all-targets --all-features -- -D warnings
    cargo test --locked --all-features
    cargo build --locked --release --bin close-control
    ```

3. Merge, then wait until every check the caller's `required-checks` names has
   succeeded in the push run of `main`'s head. The release refuses a tag on any
   other commit, or one whose checks are missing, skipped or failed.
4. Rehearse the release from `main` with a dry run:

    ```bash
    gh workflow run release-monthly-close-control-plane.yml --repo ryanduguid/accounting-review-pipeline --ref main
    ```

    A manual dispatch builds and checks the MCP Bundle and runs the same checks,
    6 target builds, admission, SBOMs and attestations for `main`'s head. It
    creates no tag or release. Merge nothing to `main` from the dispatch until
    the run's `release / require the consumer's mandatory checks` job has
    passed: its `main-matches` gate refuses a commit that is no longer `main`'s
    head. Its artefacts are kept for 3 days. Download
    `monthly-close-control-plane-mcpb-<attempt>` and
    `binary-<run id>-<attempt>-x86_64-unknown-linux-musl`, and compare the
    bundle's `server/close-control` with the executable in that archive. They
    must have the same SHA-256; if they differ, do not tag. The bundle's
    `server/close-control.exe` is not compared: rustc does not ask the MSVC
    linker for a reproducible build, so it differs from the archived Windows
    executable at least in its PE timestamp.
5. Confirm release immutability from an operator session with repository
   Administration read access; the workflow token cannot read it:

    ```bash
    gh api -H "X-GitHub-Api-Version: 2026-03-10" repos/ryanduguid/accounting-review-pipeline/immutable-releases --jq .enabled
    ```

    Do not push the tag unless the output is exactly `true`.
6. Tag `main`'s head and push only that tag:

    ```bash
    git fetch origin main
    git tag -s monthly-close-control-plane/v2.1.0 -m "monthly-close-control-plane/v2.1.0" origin/main
    git push origin monthly-close-control-plane/v2.1.0
    ```

    Merge nothing to `main` from the tag push until the run's
    `release / require the consumer's mandatory checks` job has passed. A merge
    before then fails its `main-matches` gate and leaves a signed tag with no
    release.

First, the caller's 2 `executable` jobs build `close-control` for x86_64 Linux
and Windows as the release workflow does. Its `bundle` job packs them with
`mcpb/manifest.json`, `LICENSE`, `NOTICE` and the 4 licence files under `data/`
into `monthly-close-control-plane.mcpb`, checks its members and starts the
Linux server from the packed bundle.
The workflow then runs `cargo test --locked` and builds `close-control` with
`cargo-auditable` on each target, checks static linkage and `close-control --version`,
audits the embedded dependency list against RustSec, then publishes 18 assets:

| Asset | Contents |
| --- | --- |
| `monthly-close-control-plane-<version>.zip`, `.tar.gz` | deterministic source archives |
| `monthly-close-control-plane-<version>.spdx.json` | SPDX SBOM of the source |
| `monthly-close-control-plane-<version>-x86_64-unknown-linux-musl.tar.gz`, `aarch64-unknown-linux-musl.tar.gz` | static Linux `close-control` with `LICENSE`, `NOTICE`, `README.md` and the licence files under [Third-party licence notices](#third-party-licence-notices) |
| `monthly-close-control-plane-<version>-x86_64-unknown-linux-musl.spdx.json`, `aarch64-unknown-linux-musl.spdx.json` | SBOMs of the Linux executables |
| `monthly-close-control-plane-<version>-x86_64-apple-darwin.tar.gz`, `aarch64-apple-darwin.tar.gz` | macOS `close-control` with the same documents |
| `monthly-close-control-plane-<version>-x86_64-apple-darwin.spdx.json`, `aarch64-apple-darwin.spdx.json` | SBOMs of the macOS executables |
| `monthly-close-control-plane-<version>-x86_64-pc-windows-msvc.zip`, `aarch64-pc-windows-msvc.zip` | Windows `close-control.exe` with the same documents |
| `monthly-close-control-plane-<version>-x86_64-pc-windows-msvc.spdx.json`, `aarch64-pc-windows-msvc.spdx.json` | SBOMs of the Windows executables |
| `monthly-close-control-plane.mcpb` | MCP Bundle: the manifest, `close-control` for x86_64 Linux and Windows, `LICENSE`, `NOTICE` and the 4 licence files, built by the caller's own jobs ([docs/mcp-server.md](docs/mcp-server.md#install-the-mcp-bundle)) |
| `SHA256SUMS` | digests of the 16 files above |
| `monthly-close-control-plane-<version>.intoto.jsonl` | signed provenance bundle |

From 1.1.0, each release executable records the tagged commit in the
`producer` block of the packs it writes. The release build does not set
`ACCOUNTING_REVIEW_SOURCE_COMMIT`, so the command falls back to the
`GITHUB_SHA` GitHub Actions gives that build. The 1.0.0 executables, and a local
build without either variable, record `unknown`.

If any gate fails, inspect it before touching the tag or draft. An existing
release is never replaced; cut a new version instead.

## Third-party licence notices

Each native archive must include `LICENSE`, `NOTICE`, `README.md`,
`Python-LICENSE.txt`, `Rust-COPYRIGHT-library.html`,
`THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt` beside `close-control`
(`close-control.exe` on Windows). The caller lists `data/Python-LICENSE.txt`,
`data/Rust-COPYRIGHT-library.html`, `data/THIRD-PARTY-LICENSES.txt` and
`data/Unicode-LICENSE.txt` as `data-files`. The workflow ships each beside the
executable under its file name, and refuses an archive whose copy differs
from the tagged file. The source archives keep them under `data/`.
`install.sh` and `install.ps1` accept these 4 files in an archive, refuse any
other unexpected member and install only the executable. An installer from a
release before these files were added refuses an archive that carries them:
it stops with `Unexpected archive member rejected`. Each installer installs
its own pinned version by default, so this happens only when an older
installer is given a newer version with `--version` or `-Version`. The
release notes of the first release with these archives must say to use that
release's installer.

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
tag=monthly-close-control-plane/v2.1.0
repo=ryanduguid/accounting-review-pipeline
version="${tag#monthly-close-control-plane/v}"
asset="monthly-close-control-plane-${version}-x86_64-unknown-linux-musl.tar.gz"  # or -x86_64-pc-windows-msvc.zip
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-monthly-close-control-plane.yml?ref=$release_commit" \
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
`close-control`, `LICENSE`, `NOTICE`, `README.md`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and
`Unicode-LICENSE.txt`, and that each licence file equals its copy under
`data/` at the tag. Earlier archives hold only the executable, `LICENSE`,
`NOTICE` and `README.md`.

A release from 1.7.1 also carries the MCP Bundle. Verify it with the same
pins; it has a provenance attestation but no SBOM attestation:

```bash
bundle=monthly-close-control-plane.mcpb
gh release download "$tag" -R "$repo" --pattern "$bundle"
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify "$bundle" "${pins[@]}"
gh release verify-asset "$tag" "$bundle" -R "$repo"
unzip -Z1 "$bundle"
```

The listing must be exactly `LICENSE`, `NOTICE`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt`,
`Unicode-LICENSE.txt`, `manifest.json`, `server/close-control` and
`server/close-control.exe`, in that order. Each licence file and the manifest
must equal its copy at the tag (`LICENSE` and `NOTICE` in this directory,
`mcpb/manifest.json` and the others under `data/`).

Version 1.0.0 replaces the Python runtime and import API with the close-control
Rust binary. Existing Python tags and artefacts remain historical records.
A PASS review pack does not approve accounting or authorise a software release.

## List a release on the MCP Registry

The registry accepts a bundle only from a release tag without a `/`, so each
listed version also has the tag `monthly-close-control-plane-vMAJOR.MINOR.PATCH`,
signed and on the same commit as its release tag. After 'Verify a release' passes
for the new tag, and whilst `main`'s `VERSION` still names that release, the owner
may push that tag and dispatch
[publish-mcp.yml](../../.github/workflows/publish-mcp.yml) on `main`. With `$tag`
and `$version` as set there:

```bash
git fetch origin tag "$tag"
git tag -s "monthly-close-control-plane-v$version" -m "monthly-close-control-plane-v$version" "$tag^{commit}"
git tag -v "monthly-close-control-plane-v$version" &&
  test "$(git rev-parse "monthly-close-control-plane-v$version^{commit}")" = "$(git rev-parse "$tag^{commit}")" &&
  git push origin "monthly-close-control-plane-v$version"
gh workflow run publish-mcp.yml --repo ryanduguid/accounting-review-pipeline --ref main
```

Push only a tag that passes the check: the tag ruleset stops it being moved or
deleted afterwards. The workflow's preflight refuses unless all of these hold; the publishing job checks the
first again:

- the run is on `refs/heads/main` in this repository and its commit is still
  `main`'s head, so re-running an old run after `main` has moved fails;
- `server.json` names `io.github.ryanduguid/monthly-close-control-plane`, the
  version in `VERSION` and the repository URL
  `https://github.com/ryanduguid/accounting-review-pipeline` with source
  `github`;
- `server.json` has exactly the keys `$schema`, `name`, `title`,
  `description`, `websiteUrl`, `repository` and `version`, and `repository`
  exactly `url`, `source` and `subfolder`, so it has no `packages` or
  `remotes` (`mcp-publisher` drops keys it does not know, so a misspelt key
  would otherwise vanish from the permanent record); the workflow adds the
  bundle's package itself, from the release;
- the release of that version is published, neither a draft nor a
  pre-release, and immutable, carries exactly one
  `monthly-close-control-plane.mcpb`, and its `SHA256SUMS` lists that asset
  at the digest GitHub records for it;
- both tags are signed, annotated and name the same commit;
- `mcp-publisher validate` accepts `server.json` with the package added.

It then downloads that bundle, checks its digest and provenance, and releases it
unchanged under the tag without a `/`, unless that release already exists; either
way the release must be immutable and hold only that file. No job creates a tag.
It then publishes the record to the Official MCP Registry through GitHub
OIDC, with no stored secret, and fails unless the registry's public API
returns the same active record. The registry accepts this name from any
workflow run of this account that holds an identity token, so these checks
are the workflow's own. It publishes with `--skip-existing`: a repeat dispatch
for a version already published passes, and reaches the read-back, only if the
stored record is active and identical to the one sent. A published registry
version cannot be changed; correct a mistake in the next version.

## Historical Python release procedure

GitHub Actions built each Python release from an annotated tag on the exact
`main` commit: a wheel, source distribution, SPDX 2.3 SBOM and `SHA256SUMS`, with
GitHub provenance and an SBOM attestation. This section verifies those releases
and authorises no new publication.

Verify `v0.1.2` with:

```bash
tag=v0.1.2
repo=ryanduguid/accounting-review-pipeline
wheel="monthly_close_control_plane-${tag#v}-py3-none-any.whl"
# The commit the v0.1.2 attestations were issued for. Read the discrepancy note
# below before substituting anything a fresh ls-remote returns.
release_commit=623f0a3f8c4832c92bf0fc1a2a215441808b15b4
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

The `v0.1.2` certificate retains the repository's historical
`monthly-close-control-plane` source identity, so its attestation checks are
owner-scoped and then bound to the exact source digest, source ref, workflow
and signer digest.

Its source digest is pinned rather than read from the tag, because the two
disagree. The certificate attests `623f0a3f8c4832c92bf0fc1a2a215441808b15b4`,
while the annotated `v0.1.2` tag in this repository peels to
`8aabc23648ed922103e7860a4c6abbc89e0c5af1`. Both commits carry the same tree,
`2cfbb3043353680205ebf0cefabd1df38b1dd660`, and different parents, so no file
differs between them. When and why the tag came to name the second commit is
not recorded here, and this guide does not treat it as settled. The two
`gh attestation verify` commands above therefore establish the historical
attestations only. `gh release verify` and `gh release verify-asset` fail for
this tag, because no attestation is bound to the current tag object; run them
and record the failure rather than reading it as a passing check. Never move a
published tag to make these agree. Releases cut after the rename and shared Python-policy
migration use the current repository identity and hardened policy digest. To
verify one, set `tag` to its version and run these checks after downloading the
assets and checking `SHA256SUMS`:

```bash
tag=monthly-close-control-plane/v0.2.0
repo=ryanduguid/accounting-review-pipeline
version="${tag#monthly-close-control-plane/v}"
wheel="monthly_close_control_plane-${version}-py3-none-any.whl"
release_commit="$(git ls-remote "https://github.com/$repo.git" "refs/tags/$tag^{}" | cut -f1)"
test -n "$release_commit"
policy_sha="$(gh api -H "Accept: application/vnd.github.raw+json" \
  "repos/$repo/contents/.github/workflows/release-monthly-close-control-plane.yml?ref=$release_commit" \
  | sed -n 's#.*release-policy/\.github/workflows/[a-z-]*\.yml@\([0-9a-f]\{40\}\).*#\1#p')"
test -n "$policy_sha"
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
```

If any gate fails, inspect it before touching the tag or draft. Never move a
published tag. It behaves like a boulder in a corridor: once it is rolling the
only direction is forward, so cut a new version rather than try to get behind it.
