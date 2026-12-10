# Data flow and network boundary

## 1. Purpose

evatt performs pseudonymisation with local key retention over markdown files.
This does not take the data outside the Privacy Act. It reduces what a recipient
receives; it does not change the character of the data.

## 2. Network boundary

- evatt has no step that calls a network. `tests/no_network.rs` checks a fixed list
  of crate names and socket spellings, which an unlisted crate, a foreign function
  or a program started through a subprocess would pass. No audit of those backs this.
- evatt has no step that calls a cloud model. Its own processing is in memory, locally.
- evatt reads the entity map from disk, never writes it and has no step that sends
  it anywhere. Dependencies, FFI, subprocesses and transfers by other tools have not
  been fully excluded.
- The one subprocess this package runs is `git`, asked locally whether it
  ignores and does not track the map. It is a question about the working
  directory, not a network call.

## 3. Flow

```mermaid
flowchart LR
%%{init: {"theme": "base", "look": "classic", "themeVariables": {"background": "#000000", "primaryColor": "#66023C", "primaryTextColor": "#E5E4E2", "primaryBorderColor": "#E5E4E2", "lineColor": "#FFD32A", "textColor": "#E5E4E2", "edgeLabelBackground": "#000000", "clusterBkg": "#000000", "clusterBorder": "#9B7735", "titleColor": "#E5E4E2"}}}%%
    Raw["raw .md"] --> Structured["pass 1: structured identifiers, labelled or check digit confirmed"]
    Structured --> Entities["pass 2: known entities from the local map"]
    Entities --> Residual{"pass 3: residual sweep"}
    Residual -->|unknown found| Halt["triage .md, nothing written, exit 2"]
    Residual -->|clean| Out["sanitised .md + manifest.json"]
    Out --> Model["external model, operator's choice"]
    Model --> Answer["answer carrying placeholders"]
    Answer --> Restore["restore, local, entity map only"]
    style Halt fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Out fill:#0F4B32,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    style Restore fill:#990024,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    classDef external fill:#23297A,stroke:#E5E4E2,stroke-width:2px,color:#E5E4E2
    class Raw,Model external
    classDef decision fill:#000000,stroke:#E7162F,stroke-width:2px,color:#E5E4E2
    class Residual decision
```

The operator carries the sanitised file to the model and the answer back. evatt
does not make that journey and cannot see it.

## 4. What the manifest holds

Counts by kind. No values. A manifest that carried the values would defeat the
purpose of the file it accompanies.

The optional disclosure commands keep a separate local record. They read the
sanitised file once as immutable bytes and run the existing verifier over the
decoded text with its documented normalisation. They bind the unchanged bytes'
SHA-256 digest to the loaded map's digest, evatt version, destination ID and
external decision reference. They do not alter the replacement-count manifest.

`disclosure-check` reports local consistency only. Both commands inspect one
immutable snapshot of the exact payload bytes. The CLI authenticates neither
the unsigned record nor the human decision.
A sender must independently authenticate the external decision, bind it to the
actual destination and exact bytes, and account for any added message content.
evatt has no sender and does not prevent copying, later edits or manual disclosure.

## 5. What stays on the local disk

The entity map and any triage file. Both name real values or real candidates.
evatt never writes the map. Every command refuses to read a map
git would let you commit, and a halt refuses to write a triage file at a path
git would let you commit.

Disclosure records contain no document text or map entries, but their metadata
and map digest must also stay local. Both disclosure commands require ignored,
untracked records at the time they run.

The rules covering these files live in this repository's `.gitignore`.
That file is not part of the binary, so an installed user has none of them and has to write the equivalent rules in the repository
their map and their runs live in. The guards are what enforce the rule; the
shipped file only satisfies it here.

`restore --out` is not guarded. It writes real names to an operator-chosen path
that can be anywhere, so no rule the package could name would cover it. Keeping
that path out of a commit is the operator's responsibility.

`hook post-tool` writes each identifier it masks, in clear, to the session map
named by `--session`; evatt refuses a map git does not ignore, a symlinked or
hard-linked map and, on Unix, one that is not owner-only. `hook pre-tool --out` writes restored identifiers and,
like `restore --out`, is not guarded.

The hook masks TFNs, ABNs, ACNs and Medicare numbers reversibly into its session
map, and replaces recognised credential-shaped values one-way with
`[REDACTED credential 1]` onwards before reversible masking so credentials never
enter the session map. Detection is pattern-based, not a universal secret
detector, so unrecognised credential forms may still pass through. Names,
addresses, dates of birth, email addresses, phone numbers, BSBs, bank account
numbers and anything in an image or binary output reach the model in clear; the
package README's 'What reaches the model in clear' gives the full list. On a
non-zero exit the hook writes nothing to standard output, and the wrapper must
withhold the tool result: a host that keeps the result when a hook fails or times
out, as Claude Code does for a `PostToolUse` hook, passes it to the model
unmasked (the README's 'Hook mode').

## 6. Limits

Detection is by regular expression and check digit for structured identifiers,
by pattern matching for recognised credential-shaped values, and by an
operator-maintained map for named entities. None of these understands context,
and unrecognised credential forms may still pass through. Contextual
re-identification is not addressed here.

`verify` re-runs that same detection over the output. It catches redaction
applied wrongly; it does not catch a detection bug, because it uses the
detector whose bug it would have to see past.

There is no ATO client reference detector. No single fixed published format
exists for one, so a pattern would be guesswork. That gap is a named limit, not
an oversight, and a document carrying a client reference has to be triaged by
the human check.
