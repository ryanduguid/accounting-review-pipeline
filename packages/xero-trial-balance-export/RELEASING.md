# Releasing

Version 1.0.0 is an unreleased Rust binary port. Follow the
[crates.io release checks](../../docs/crates-io.md) for the native source package.
A native release requires the owner's approval of the release route, version
and commit. The Python release procedure below records the historical releases.

Before approving a native publisher, verify that its candidate archive includes
`NOTICE`, `data/cacert.pem` and `data/certifi-LICENSE` alongside both commands.
The CA bundle must match the SHA-256 recorded in `NOTICE`. It is the unmodified
MPL-2.0 source embedded in the executables, and recipients must receive its
source and licence notice. Preserve these files when installing or redistributing
the commands. This source availability requirement follows
[MPL-2.0 sections 3.1 to 3.4](https://www.mozilla.org/en-US/MPL/2.0/).

The Accounting Review Pipeline
[releases](https://github.com/ryanduguid/accounting-review-pipeline/releases)
are canonical from `xero-trial-balance-export/v0.1.6` onward. Releases through
v0.1.4 were published from the standalone `xero-trial-balance-export` repository,
which was retired in September 2026; of those, only v0.1.4 is on
[PyPI](https://pypi.org/project/xero-trial-balance-export/#history).
A separate changelog is intentionally not maintained.

Releases are built by GitHub Actions from an annotated tag on the exact `main` commit. Do not create or upload release assets by hand.

## Protected v0.1.2 failed tag

The annotated `v0.1.2` tag in the standalone repository recorded commit `bd4cd417b06fb9dba3d6b36fbedbe544b1e0fec7`; the tag and its run went with that repository when it was retired. Release workflow run 31832080223 completed the tests, deterministic archives, checksums and both attestation steps, then failed safely at the immediate remote recheck because that GitHub CLI step did not receive `GH_TOKEN`. The publication step was skipped, and the authenticated release inventory confirmed that no v0.1.2 release or draft exists.

Do not reuse `v0.1.2` as a version number; `v0.1.3` is the recovery version.

## Protected xero-trial-balance-export/v0.1.5 failed tag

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

## Historical squash-boundary releases

Two tags in the retired standalone repository pointed at pull-request-side
commits that preceded their squash merges to `main`. They were intentional
historical exceptions outside `main` ancestry:

| Release | Tag object | Peeled commit |
| --- | --- | --- |
| `v0.1.1` | `aeee63b723fcf5276f9375769668c865b19ba8bb` | `d9b4cfd9ee8398c30dbe64b4ba2254aca900c006` |
| `v0.1.3` | `e52022b2e81c1920619d66e77b388b44876c8337` | `8586a960b4fd08dd0cd68be28fcac811a20a2e0c` |

Those tags went with the retired repository, so the table is their record.
Every future release tag must point to a commit reachable from protected `main`.

Before tagging:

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

Verify the downloaded release with:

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
