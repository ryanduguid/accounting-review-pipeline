# Security policy

## Supported versions

Security fixes are applied to the latest version on the default branch.

## Reporting a vulnerability

Please use this repository's private vulnerability-reporting feature. Do not
open a public issue for a suspected security vulnerability. Include a clear
description, reproduction steps, impact, and any suggested mitigation.
Make the reproduction a fabricated one: name the component directory, the
command, the synthetic input it ran against, the observed output and the
expected output. Never attach a client trial balance, subledger, review note
or screenshot of client data.

We will acknowledge a valid report within 7 days and will coordinate a fix
and disclosure timeline with the reporter.

## Data boundary

This repository ships fabricated fixtures only. It deliberately has no Xero credential, API client, LLM client, journal-posting path, payment path, BAS/lodgment path, email path, or period-locking path. Its [MCP server](docs/mcp-server.md) runs on your machine over standard input and output, reads files only in the folder you name and opens no network connection. The assistant that calls it receives the results.

Do not commit client trial balances, subledgers, workpapers, credentials, `.env` files, or generated review packs. The `examples/` folder (fabricated fixtures) and the `schemas/` folder (header-only schema references) are the only places CSVs belong in this source tree. Use a separate access-controlled working location for real data.

The optional review note records a human acknowledgement only. It does not approve a close or replace professional judgement.
