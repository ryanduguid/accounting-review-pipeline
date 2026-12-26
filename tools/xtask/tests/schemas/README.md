# Vendored MCP Bundle manifest schema

`mcpb-manifest-v0.3.schema.json` is taken verbatim from
[modelcontextprotocol/mcpb](https://github.com/modelcontextprotocol/mcpb) at commit
`257af308122753c311825523d19e8c939aeaccc5` under the MIT licence in `LICENSE`.
Its bytes match the upstream Git blob.

`tests/mcpb_manifest.rs` validates `packages/monthly-close-control-plane/mcpb/manifest.json`
against it offline during CI. When the bundle moves to a new manifest version, copy that
schema from the same repository and record the new commit here.
