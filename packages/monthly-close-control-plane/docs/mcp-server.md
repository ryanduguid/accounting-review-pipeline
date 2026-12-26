# Assistant access over MCP

`close-control mcp DIRECTORY` serves the commands that only
read local files to an assistant, over standard input and output with the Model
Context Protocol. It writes no file, opens no network connection and approves
nothing. It runs until the assistant closes its input, then exits `0`; it exits
`1` when a directory does not exist or is not a directory.

## Tools

| Tool | Runs | Arguments |
| --- | --- | --- |
| `view` | `close-control view` | `pack_dir` |
| `queue` | `close-control queue` | `pack_dirs`, optional `period`, `status`, `reviewer`, `summary` |
| `compare` | `close-control compare` | `previous_pack`, `current_pack`, `previous_tb`, `current_tb`, optional `responses` |
| `classify` | `close-control classify` | `original_transactions`, `current_transactions`, `coding_evidence`, `currency` |
| `schedule` | `close-control schedule` | `kind`, `input` |
| `jet` | [`close-control jet`](journal-entry-tests.md) | `transactions`, `currency`, `period_end` |
| `duplicates` | `close-control duplicates` | `documents`, `currency`, `period_start`, `period_end` |
| `fixed-assets` | `close-control fixed-assets` | `register`, `trial_balance`, `currency` |
| `coding` | `close-control coding` | `lines`, `currency`, `period_start`, `period_end` |
| `scorecard` | `close-control scorecard` | `results` |
| `payroll` | `close-control payroll` | `register` |
| `statement` | `close-control statement` | `statement`, `currency` |
| `bas` | `close-control bas` | `ledger`, `tax_codes`, optional `payroll`, `currency`, `period_start`, `period_end`, `basis` |
| `prepost` | `close-control prepost` | `drafts`, `posted`, `currency`, `period_start`, `period_end` |
| `overdue` | `close-control overdue` | `invoices`, `currency`, `as_at` |
| `rules` | `close-control rules list` | none |
| `health-check` | `close-control health-check` | optional `contacts`, `transactions`, `trial_balance`, `account_classes`, `bank_summary`, `as_of`, `period_start`, `period_end`, `stale_days`, `duplicate_window_days`, `concentration_pct` |
| `schedule-tieout` | `close-control schedule-tieout` | `schedule`, `trial_balance` |
| `bank-prep` | `close-control bank-prep` | `statement`, `ledger`, `opening_statement`, `closing_statement`, `opening_ledger`, `closing_ledger` |
| `clearing-tieout` | `close-control clearing-tieout` | `input` |
| `inter-entity-tieout` | `close-control inter-entity-tieout` | `input` |
| `entity-register` | `close-control entity-register` | `input` |
| `payment-check` | `close-control payment-check` | `aba`, `baseline`, optional `callbacks`, `as_of`, `verify_artifact` |
| `query-digest` | `close-control query-digest` | `inputs` |

Each tool returns the text its command prints: the review sheet, the queue or
the JSON result. A tool that cannot run, such as one given a file that does not
exist, returns its error text with `isError` set. A `REVIEW` result is not an
error. `review`, `workbench`, `reconcile`, `drivers`, `render`, `demo`,
`exceptions` and `signoff` write files or maintain state and signing journals,
so they are not tools: run them yourself, then let the assistant read the
result.

The server refuses an argument the tool does not declare and names it, so a
misspelt optional file is never left out: `bas` called with `payrol` returns
`"payrol" is not an argument of bas.`

`payment-check` masks the BSB and shows only the last 3 characters of an account
number. Its digests of the bank details, the ABA file and the callback file use
HMAC-SHA256 with the `digest_key` in the baseline, so an account number cannot be
recovered by trying each one without the key. The baseline needs that key: 64 lowercase hex
characters from a random source, such as `openssl rand -hex 32`. Keep the
baseline private and do not show it to an assistant. A callback's `batch_sha256`
is the `aba_sha256` that `payment-check` prints, not a plain SHA-256 of the file.
`close-control payment-check --help` lists the steps to update files made for
version 1.9.0 or earlier.

Anyone who can add files to `DIRECTORY` and run `payment-check` can test guesses
against the baseline, so give that access only to someone who may see bank details.

## Which files a tool may read

The server opens `DIRECTORY` once when it starts and reads every file through
that open directory, never by a full path. A path a tool is given is relative
to it, written as names separated by `/`, such as `acme/2026-10/pack`. A path
that is absolute or empty, or has an empty name, `.`, `..`, `\` or `:` in it,
is refused, so no spelling can name a drive, a share, a device or a parent
folder. Each name is opened inside the folder opened before it, and a link,
junction or other reparse point at any step is refused rather than followed.
A file must be a regular file, not a pipe or device; this holds for the files
a command reads inside a pack directory too.

A link someone creates in the folder whilst a command runs can be followed, but
only to a place inside the folder, never outside it. A hard link to an outside
file placed in the folder can still have that file read. Give the server only
the folder the assistant needs, keep client folders outside any checkout, and
do not share it with people or programs you would not let read the files
directly.

## Protocol

Messages are JSON-RPC 2.0, one per line. The server answers `initialize` for
protocol versions 2025-06-18 and 2025-11-25, and `server/discover` and
per-request `_meta` versions for 2026-07-28. It also answers `ping`,
`tools/list` and `tools/call`; other requests get `Method not found`, and
notifications get no reply.

## Claude Desktop and other clients

A client that starts local servers takes the executable and the directories:

```json
{
  "mcpServers": {
    "close-control": {
      "command": "/path/to/close-control",
      "args": ["mcp", "/path/to/client-files"]
    }
  }
}
```

[`mcpb/manifest.json`](../mcpb/manifest.json) describes the same server as an
MCP Bundle (`.mcpb`), which asks for the folder when it is installed.

## Install the MCP Bundle

Each release from 1.7.1 carries `monthly-close-control-plane.mcpb`. It holds
the manifest, `close-control` for x86_64 Linux (`server/close-control`) and
x86_64 Windows (`server/close-control.exe`), and the licence files each release
archive carries: `LICENSE`, `NOTICE`, `Python-LICENSE.txt`,
`Rust-COPYRIGHT-library.html`, `THIRD-PARTY-LICENSES.txt` and
`Unicode-LICENSE.txt`. Download it from an explicit release tag, never
`latest`, check it against that release's `SHA256SUMS` and verify its
provenance as [RELEASING.md](../RELEASING.md#verify-a-release) describes. Then
open it in a client that installs MCP Bundles. On macOS or arm64, configure the
release executable for your platform as shown above.

The release workflow builds the bundle's executables from the tagged commit in
jobs of its own, in the same run as the release archives, and packs them with
`zip` in a fixed order with fixed times, so the same 9 files give the same
bundle with the same `zip`. `SHA256SUMS` lists the bundle and the release's
provenance attestation covers it, but that attestation shows only that the
release workflow received the bundle from that run, not that the bundle's
executables equal the archived ones. The maintainer checks before tagging
that the Linux `server/close-control` is byte-identical to the archived x86_64
Linux executable from the same commit. The Windows `server/close-control.exe`
differs from the archived one at least in its PE timestamp and is not
compared. The bundle has no SBOM, and its executables did not pass the audit
and linkage checks that the archived executables did.

## MCP Registry

[`server.json`](../server.json) describes the server for the Official MCP
Registry as `io.github.ryanduguid/monthly-close-control-plane`. A manually
dispatched workflow,
[publish-mcp.yml](../../../.github/workflows/publish-mcp.yml), publishes a
version only from `main`'s head and only after that version's immutable
release lists the MCP Bundle in its `SHA256SUMS`, then reads the entry back
from the registry. The registry accepts a bundle only from a release tag
without a `/`, so the workflow copies the same file to a second release, tagged
`monthly-close-control-plane-vMAJOR.MINOR.PATCH`, and lists it with its SHA-256
as the entry's package. Versions 1.7.1 and 1.7.2 were listed without a package,
so a client cannot install those from the registry. The
registry's public API returns each published version at
`https://registry.modelcontextprotocol.io/v0.1/servers/io.github.ryanduguid%2Fmonthly-close-control-plane/versions/VERSION`.
