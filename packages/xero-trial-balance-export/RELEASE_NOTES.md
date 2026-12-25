# v1.0.3

`export-tb` and `xero-tb-auth` behave as in 1.0.2: the Rust source is unchanged.

## Added

- This is the project's final PyPI release. `pip install xero-trial-balance-export==1.0.3`
  installs this release's executable, unchanged, on Linux, macOS and Windows
  (x86_64 and arm64). It replaces the Python 0.1.15 package, whose
  `auth`, `export_tb`, `token_store` and `xero_client` modules are gone. Later versions are on GitHub releases and crates.io.

## Changed

- Refreshed the package locks and licence notices, including `tokio` 1.55.0 and
  `libc` 0.2.192 (#924).
- The release caller is `release-xero-trial-balance-export.yml` again, the file
  name PyPI trusts. 1.0.0 to 1.0.2 came from
  `release-xero-trial-balance-export-native.yml`.

## Install

- Download the archive for your platform from the `xero-trial-balance-export/v1.0.3` GitHub release and verify it as [RELEASING.md](RELEASING.md#verify-a-release) describes, then replace both commands on your PATH. `export-tb --version` prints `export-tb 1.0.3`.
- Or run `pip install xero-trial-balance-export==1.0.3`. Coming from the Python 0.1.15, run `xero-tb-auth` once afterwards: the export now also needs the read-only `accounting.settings.read` scope.
- Once [crates.io](https://crates.io/crates/xero-trial-balance-export) lists 1.0.3, `cargo install --locked xero-trial-balance-export --version 1.0.3` builds and installs both commands.
- The token cache, `.env` settings and CSV and manifest formats carry over from 1.0.2 unchanged.

# Unreleased

- The check that Git ignores the output no longer follows an inherited `GIT_DIR`,
  `GIT_WORK_TREE`, `GIT_INDEX_FILE` or similar variable. Before, a run started from
  a Git hook could read another repository's rules or index and write an export into
  a checkout that does not ignore it.
- Checking a JSON object for duplicate keys now takes time proportional to its
  number of keys, not to the square of it. Refusals are unchanged.

# v1.0.2

Version 1.0.2 hardens the native HTTP client transport boundary in `export-tb` and `xero-tb-auth`.

## Security

- `NativeHttp` clients now set `https_only(true)` in `reqwest::ClientBuilder`, enforcing HTTPS-only transport at the client layer in addition to URL scheme validation (#906).

## Release checks

- Added the pre-tag binary release manifest preflight check (`#905`).

## Install

- Download the archive for your platform from the `xero-trial-balance-export/v1.0.2` GitHub release: `xero-trial-balance-export-1.0.2-<target>.tar.gz` for Linux (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) and macOS (`x86_64-apple-darwin`, `aarch64-apple-darwin`), or `xero-trial-balance-export-1.0.2-<target>.zip` for Windows (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`). Verify it as [RELEASING.md](RELEASING.md#verify-a-release) describes before extracting it, then replace both commands on your PATH. `export-tb --version` prints `export-tb 1.0.2`.
- The token cache, `.env` settings and CSV and manifest formats carry over from 1.0.1 unchanged.
- Once [crates.io](https://crates.io/crates/xero-trial-balance-export) lists 1.0.2, `cargo install --locked xero-trial-balance-export --version 1.0.2` builds and installs both commands. To build from source instead, run `cargo install --locked --path .` from `packages/xero-trial-balance-export`.
- 1.0.2 is not uploaded to PyPI. `pip install xero-trial-balance-export` installs the retired Python 0.1.15, not these commands.

# v1.0.1

Version 1.0.1 adds the missing licence notices to the native archives and corrects the documentation. Neither `export-tb` nor `xero-tb-auth` changes behaviour: apart from the version number, the Rust source, dependencies and lock file are those of 1.0.0.

The crate and the source archives no longer carry `requirements.txt`, an unused file left from the Python implementation.

## Licence notices

- Each archive now also holds `Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and `Unicode-LICENSE.txt`, beside `LICENSE`, `NOTICE`, `README.md`, `cacert.pem`, `certifi-LICENSE` and `Python-LICENSE.txt`. `THIRD-PARTY-LICENSES.txt` gives the licence texts and copyright notices of the Rust crates the commands are built from, followed by musl's `COPYRIGHT` for the Linux builds. `Rust-COPYRIGHT-library.html` is the Rust standard library's copyright notices file, unmodified. `Unicode-LICENSE.txt` covers the Unicode Character Database 17.0.0 data behind the character tables. The source archives and the crates.io package carry the same files under `data/`. Keep these files with the commands when you copy or redistribute them.
- `NOTICE` is corrected. It names every licence file the archives carry and records the licences of the third-party crates, the Rust standard library and, in the Linux builds, musl libc 1.2.5. The character tables are now credited to the Unicode Character Database under the Unicode License v3; 1.0.0's `NOTICE` attributed that data to CPython.

## Documentation

- The 1.0.0 notes shipped in the 1.0.0 archives and crate say that 1.0.0 is not published to PyPI or crates.io. 1.0.0 is on crates.io; the copy of those notes below is corrected.
- The README gives the crates.io install command, cites this release in place of the Python 0.1.15 release, and shows a crates.io badge in place of the PyPI badge.
- `RELEASING.md` lists the archive contents, says how to regenerate and check the licence files, and records that a crates.io upload is made by hand from the signed tag after the GitHub release, once the owner approves it.

## Install

- Download the archive for your platform from the `xero-trial-balance-export/v1.0.1` GitHub release: `xero-trial-balance-export-1.0.1-<target>.tar.gz` for Linux (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) and macOS (`x86_64-apple-darwin`, `aarch64-apple-darwin`), or `xero-trial-balance-export-1.0.1-<target>.zip` for Windows (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`). Verify it as [RELEASING.md](RELEASING.md#verify-a-release) describes before extracting it, then replace both commands on your PATH. `export-tb --version` prints `export-tb 1.0.1`.
- The token cache, `.env` settings and CSV and manifest formats carry over from 1.0.0 unchanged.
- Once [crates.io](https://crates.io/crates/xero-trial-balance-export) lists 1.0.1, `cargo install --locked xero-trial-balance-export --version 1.0.1` builds and installs both commands. To build from source instead, run `cargo install --locked --path .` from `packages/xero-trial-balance-export`.
- 1.0.1 is not uploaded to PyPI. `pip install xero-trial-balance-export` installs the retired Python 0.1.15, not these commands.

# v1.0.0

Version 1.0.0 replaces the Python 0.1.x exporter with native `export-tb` and `xero-tb-auth` commands. The command names, CSV columns and token cache carry over; the Python import API and the direct `.py` entrypoints are removed.

## Security

- The token request, which exchanges the sign-in authorisation code and each refresh token, no longer follows redirects. Any 3xx answer stops the command, so the authorisation code or refresh token is sent only to Xero's token endpoint. Earlier versions, including the Python releases 0.1.5 to 0.1.15, re-sent that sign-in form to the address a 307 or 308 answer named.
- A connection error names its URL with any password and every query and fragment value replaced by `[REDACTED credential]`, so a token or authorisation code in a redirect's query cannot reach stderr; the URL's path and parameter names are shown as sent. The OAuth callback's `Debug` output hides its code, and `Debug` output of a parsed JSON value shows its shape only, never a key or string, so a token cannot reach a debug message.
- TLS CA overrides (`REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`) and proxy variables are read only from the process environment. A `.env` in the working directory can no longer replace the bundled Xero roots or route the Basic-authenticated token request through a proxy; 0.1.15 honoured both through its `.env` loader. Move any such settings from `.env` into the environment of the shell, scheduled task or service that starts the command.

## Install

- Download the archive for your platform from the `xero-trial-balance-export/v1.0.0` GitHub release: `xero-trial-balance-export-1.0.0-<target>.tar.gz` for Linux (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) and macOS (`x86_64-apple-darwin`, `aarch64-apple-darwin`), or `xero-trial-balance-export-1.0.0-<target>.zip` for Windows (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`). Verify it as [RELEASING.md](RELEASING.md#verify-a-release) describes before extracting it, then put `export-tb` and `xero-tb-auth` on your PATH.
- Each archive holds both commands with `LICENSE`, `NOTICE` and `README.md`. It also holds `cacert.pem` (the unmodified certifi 2026.11.20 CA bundle the commands embed, under MPL-2.0) with its licence `certifi-LICENSE`, and `Python-LICENSE.txt`, which covers the CPython code and data the commands adapt. Keep these files with the commands when you copy or redistribute them.
- Version 0.1.15 installed Python commands with the same 2 names through pip. Remove them with `pip uninstall xero-trial-balance-export`, or put the folder holding the native commands first on your PATH, then check that `export-tb --version` prints `export-tb 1.0.0`, which the Python commands never print.
- To build from source instead, run `cargo install --locked --path .` from `packages/xero-trial-balance-export`.
- 1.0.0 is published to crates.io but not to PyPI. `cargo install --locked xero-trial-balance-export --version 1.0.0` builds and installs both commands; `pip install xero-trial-balance-export` still installs the retired Python 0.1.15.

## Changes from 0.1.15

- Licensed under AGPL-3.0-or-later with additional attribution terms under section 7(b); see `LICENSE` and `NOTICE`. 0.1.15 was released under the MIT licence, and released versions keep the licences they were released with.
- Keep the CSV and token-cache formats, exact balance controls, current-user Windows DPAPI protection and the POSIX mode-0600 fallback. The compatibility oracle is the 0.1.15 source at `1af8a855578afaec97bd2e56836a8aa8fb15e729` on CPython 3.15.
- Use `XERO_TOKEN_FILE` to select an earlier Python cache. Automatic legacy selection now checks beside the executable. Authorisation guidance names `xero-tb-auth` and `export-tb`.
- Require `HOME` on Unix or `USERPROFILE` on Windows for home-directory resolution. Expand `~` for the current user; named-user forms remain literal paths.
- Replace the offline Python evaluation and proof scripts with the `tools` feature's `xero-tb-evaluate` and `xero-tb-proof` commands.
- Report unexpected HTTP statuses and UTF-8 encoding refusals on one line. OS diagnostics use Rust's platform messages. JSON documents deeper than 1,000 containers are refused; the command runs with a bounded 32 MiB parser stack. Custom TLS CA overrides accept PEM bundle files; OpenSSL CA directories are unsupported.
- Request `accounting.settings.read` as well as `accounting.reports.trialbalance.read`, and read Xero's Organisation endpoint once per export to record `organisation.base_currency`, `gst_basis` and `country_code` in the manifest; no other organisation detail is kept. Re-run `xero-tb-auth` once to grant the scope; the README's [Scope and disclaimer](README.md#scope-and-disclaimer) says what it reaches. Until then an export with a manifest stops with a message naming it, and `--no-manifest` runs as before. An Organisation reply missing one of those fields, or with an undocumented `SalesTaxBasis`, stops the export.
- Releases are native archives with signed provenance on GitHub Releases, built by the root `release-xero-trial-balance-export-native.yml` caller. The Python release caller and PyPI publication are retired.
- Add `--version` to both commands: `export-tb --version` prints `export-tb 1.0.0` and `xero-tb-auth --version` prints `xero-tb-auth 1.0.0`; both then exit 0 without reading `.env`, the environment, the token cache or the network.

# v0.1.15

- Requires Python 3.11 or newer; Python 3.10 is no longer supported (#318).
- On a Python that uses the pure-Python `decimal` module, a report cell over 4,300 digits now exits with the existing "not a ledger balance" error instead of an uncaught `ValueError` (#350).
- Temporary output names are drawn from `secrets` instead of `random` (#342).
- `export_tb.main` is split into four private helpers; new characterisation tests hold the command's failure order unchanged (#352).
- The hash-locked install (`requirements.lock`) moves charset-normalizer from 3.5.1 to 3.5.2 (#351).

# v0.1.14

- The exporter no longer overwrites an unrelated `.manifest.json.previous` recovery file. It refuses inspection errors, checks for an occupied path and reserves it exclusively before parking the current manifest, and a failed park removes only its own reservation. A `--no-manifest` rerun checks the existing manifest and recovery paths against the checkout's ignore rules.
- Quiet failures no longer repeat a withheld output filename through exception text. Structured OS codes and messages remain, and recovery instructions still name staged files.
- The README says what Xero's developer terms allow for exported API data and documents the recovery limits.
- The hash-locked install (`requirements.lock`) and the component lock move urllib3 from 2.7.0 to 2.8.0.
- The internal `load_tokens` helper, which only the tests called, is removed; the token-cache path guard is one helper. The supported interface is the `export-tb` and `xero-tb-auth` commands.

# v0.1.13

- `xero-tb-auth --help` prints usage and exits 0 before reading the
  environment. It ignored the argument, read the credentials and started OAuth,
  opening a browser.
- `requirements.lock` is exported from this component's own `uv.lock`, and CI
  fails when the two differ; the hash-locked install and the component lock can
  no longer drift apart.

# v0.1.12

- Refuse a Trial Balance response whose report identity, reporting period,
  account IDs or supplied control totals are inconsistent, before any existing
  export is replaced.
- Refuse a trial-balance record whose width does not match the header.
- Report a refused callback bind, such as port 80 from a portless redirect URI,
  as a permission problem rather than a busy port.
- Stop `DEFAULT_TOKEN_FILE` raising `SystemExit` at import when a component of
  the default state path is a link.
- Document the duplicate-column refusal.

# v0.1.11

- Withhold the output filenames from the checkout guard under `--quiet`. The
  refusal named every unignored basename, and the two `git check-ignore`
  failures named the path outright. The post-fetch call names the real
  destination, so a default filename put the organisation's name in the log the
  flag exists to keep it out of. The refusal now gives the count and the
  checkout path, and both git failures route through `shown_path`.
- Correct two v0.1.10 notes below. The unbalanced warning prints the difference,
  not no amounts, and `--quiet` did not reach the checkout refusal until this
  release. Neither correction changes what 0.1.10 does.

# v0.1.10

- Refuse a report whose header repeats a column title instead of exporting
  whichever cell came last. A header carrying `Debit` twice named 2 columns
  one record key, so the later amount silently won; the run now exits with the
  repeated titles named, before a row is read.
- Stop printing the client's debit and credit totals with the unbalanced
  WARNING. It names the difference and, where the caller supplies it, the number
  of accounts the totals were taken over. Tenant refusals name tenant ids and
  counts rather than tenant names.
- Add `--quiet`, which withholds the tenant line, the totals and the
  client-named default filename from the messages that pass through
  `shown_path`, including its failure paths. The containing directory is still
  shown, and the staged `tmp*` names are printed in full so a recovery
  instruction can be followed. The checkout refusal is not covered until
  v0.1.11.
- Refuse to write inside a git working tree unless the CSV, its manifest, the
  `.previous` file and the staged `.tmp` names are all ignored. The check runs
  before any credential is read.

# v0.1.9

- Write `<out>.manifest.json` beside the CSV once it is on disk: tenant id and name, as-at
  date, basis, the CSV filename, the SHA-256 of the bytes written and a UTC `generated_at`.
  A manifest an earlier run left at the same path is set aside before the write,
  removed once the new CSV is on disk and restored if the write fails; `--no-manifest`
  suppresses the file.
- Render the export in memory and write it whole, so the digest is of the payload itself.

# v0.1.8

- Apply both bounded retry policies when an HTTP 401 is followed by an HTTP 429.
- Reject C1 control characters in tenant metadata.
- Tighten money-property, inline-comment and release-workflow checks.

# v0.1.7

- Publish the wheel and source distribution to PyPI from the monorepo through
  the shared attested Python release policy, so `pip install
  xero-trial-balance-export` installs the maintained source and the PyPI page
  points here rather than at the archived source repository.
- Declare the version statically in `pyproject.toml` with a locked `dev` extra
  for the policy's test and build steps; `VERSION` is retired.
- Preserve the v0.1.6 source, OAuth, token-cache, export and command behaviour.

# v0.1.6

- Add the complete pinned `requirements-test.txt` manifest expected by the
  shared source-archive release policy.
- Supersede the protected v0.1.5 tag, whose workflow stopped before creating a
  draft or release because the clean test runner had no runtime dependencies.
- Preserve the v0.1.5 source, OAuth, token-cache, export and command behaviour.

# v0.1.5

- Move the maintained source into `packages/xero-trial-balance-export` in the
  Accounting Review Pipeline.
- Prepare source archives through the monorepo's namespaced, attested release
  workflow.
- Include the canonical `xero-tb-csv.v1` contract and its fabricated integrity
  evaluation in the release.
- Preserve the v0.1.4 OAuth, token-cache, export and command behaviour.

# v0.1.4

Changes since published `v0.1.3`:

- move the Xero token cache out of site-packages to a user-owned location and validate its path through one guard
- exercise the DPAPI token round-trip on the Windows CI leg
- let an explicit `--token-file` beat the `XERO_TOKEN_FILE` environment variable so scripts can pin their credentials source
- documentation corrections: the fact-check fixes, the sample organisation name, a DISCLAIMER linked from the README, the provisional-member CA ANZ designation, and retirement of the last codename from user-facing docs.

The annotated `v0.1.2` tag is protected and permanently records commit `bd4cd417b06fb9dba3d6b36fbedbe544b1e0fec7`. Workflow run 31832080223, in the former standalone xero-trial-balance-export repository, passed its tests, archives, checksums and attestations, then stopped before draft creation because one step lacked `GH_TOKEN`. No v0.1.2 GitHub release or draft was created. The protected tag must never be moved, deleted or reused; v0.1.3 is the recovery release.

## Security boundary

The release contains source and fabricated samples only: no Xero credentials, tokens or client exports, and it remains read-only against Xero.

Carried from v0.1.3: the complete Windows token cache is protected at rest with current-user DPAPI; a valid legacy plaintext cache is migrated atomically, under the existing cross-process lock, before any Xero request; corrupt, malformed or unknown-version cache envelopes are rejected without a network call or rewrite; the explicit non-Windows compatibility fallback remains plaintext JSON with owner-only `0600` permissions. Current-user DPAPI is a same-user, same-machine control: it does not protect tokens from code already running as that user, an administrator controlling the machine, or a compromised user session.
