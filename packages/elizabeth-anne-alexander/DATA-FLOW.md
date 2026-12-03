# Data flow and network restrictions

## 1. Purpose and scope

Xero Ledger Review Gate is a **synthetic-only** local design demonstration for
reviewing Xero-shaped trial-balance fixtures. It does not process client exports
or establish that input came from Xero.

## 2. Zero-network contract
- The engine has no HTTP, socket or cloud telemetry libraries.
- It processes data locally in memory and makes no cloud LLM calls.
- It removes or pseudonymises account display names, entity names and identifying metadata before generating any artefact for a downstream agent.

## 3. Data flow model

```mermaid
flowchart LR
%%{init: {"theme": "base", "look": "classic", "themeVariables": {"background": "#000000", "primaryColor": "#66023C", "primaryTextColor": "#E5E4E2", "primaryBorderColor": "#E5E4E2", "lineColor": "#FFD32A", "textColor": "#E5E4E2", "edgeLabelBackground": "#000000", "clusterBkg": "#000000", "clusterBorder": "#9B7735", "titleColor": "#E5E4E2"}}}%%
    Source["Synthetic Xero-Shaped Trial Balance CSV"] --> Ingestion["Schema & Hash Validation"]
    Ingestion --> Sandbox["In-Memory Decimal Math Engine"]
    Sandbox --> Split{"Artefact Splitter"}
    
    Split -->|Redacted Values Only| ModelArtifact["model-result.json<br/><i>(Bounded Review Values)</i>"]
    Split -->|Local Evidence Only| HumanArtifact["reviewer-evidence.json<br/><i>(For Human Review)</i>"]
    Split -->|Local Checksum Binding| Receipt["receipt.json<br/><i>(Unkeyed SHA-256 Digests)</i>"]
    style ModelArtifact fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style HumanArtifact fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Receipt fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    classDef external fill:#745EB1,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2,font-size:20px,font-weight:bold
    class Source external
    classDef decision fill:#E7162F,stroke:#E5E4E2,stroke-width:2px,color:#000000
    class Split decision
```

## 4. Receipt limitation

`receipt.json` is an adjacent, unkeyed local SHA-256 checksum binding. Anyone
who can replace the artefacts can replace the receipt. It detects mismatched
local files, but it does not prove authorship, source system, origin, time, or
immutability.

## 5. Account reference limitation

`account_ref` is an unkeyed, truncated SHA-256 digest of
`<entity_ref>:<account_id>`, and it is stable so one account keeps one reference
across runs. Stability is all it offers. There is no key, so anyone holding the
artefacts can confirm a guessed `account_id` by computing the same digest. A Xero
account GUID is too large a space to enumerate that way. A short account code
such as `200` is not, so a pack whose `account_id` values are codes rather than
GUIDs names its accounts to whoever reads it.
