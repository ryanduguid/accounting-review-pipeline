# Vendored Power BI project schemas

`fabric/` holds the JSON Schemas that the project's `$schema` URLs name, and every
schema they reference, taken from
[microsoft/json-schemas](https://github.com/microsoft/json-schemas) at commit
`1abf6c62414eb5e9acc5acd2a6a93ebf0ab19964` under its MIT licence (`LICENSE`); each file has the same Git blob as the source. The
website serves the same text with CRLF line endings, so a digest of a download does not match until
the carriage returns are removed. Each file keeps its path below
`https://developer.microsoft.com/json-schemas/fabric/`.

`tests/pbip_schemas.rs` validates the report and model documents against them offline.
When a document moves to a new schema version, copy that version and its references
from the same repository and record the new commit here.
