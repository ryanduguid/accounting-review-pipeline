# evatt

| Binary | Version | Command |
| --- | --- | --- |
| `evatt` | `1.0.0` (unreleased) | `evatt` |

This checkout builds a standalone Rust binary. It needs no installed Python.
The Python import API and map-writing facility have been removed. Version
0.2.0 remains the prior Python release; nothing is published to PyPI.
There is no 1.0.0 release until a Rust release path is approved. See
[RELEASING.md](RELEASING.md) and [RELEASE_NOTES.md](RELEASE_NOTES.md).

## Scope and assurance boundary

evatt performs **pseudonymisation with local key retention**. It replaces
Australian structured identifiers and known named entities in markdown with
placeholders, so that a document can be handed to an external model without the
model receiving the identifiers.

Entity placeholders are stable across documents, because they come from the
map: `CLIENT_01` means the same client in every file redacted against it.
Structured placeholders are not. They are numbered per document, so `TFN_01` in
one workpaper and `TFN_01` in the next are 2 different tax file numbers.
Putting 2 redacted documents in front of one model is putting 2 meanings of
`TFN_01` in front of it.

**Evatt reads the map locally and has no step that sends it anywhere.**
Dependencies, FFI, subprocesses and transfers by other tools have not been fully
excluded. The entity map is a gitignored file on disk. `tests/no_network.rs` is a
denylist, not a proof: it fails CI if the normal dependency tree lists one of its
named crates or `src` holds one of its socket spellings. An unlisted crate, a foreign
function or a program started through a subprocess passes it.
The recipient does not receive the map needed to reverse the entity substitutions.

The **residual risk is contextual re-identification**. A document can identify
a client through surviving detail alone, such as an industry, a location, a
balance date and a turnover figure appearing together. evatt does not solve
this. A human check before sending is the only mitigation.

evatt is a control that makes a policy enforceable.

Firms deciding where client data may go usually compare a model running inside
their Microsoft 365 tenant, a model hosted in Australian data centres and a
model running on their own hardware. evatt sits in front of any of these: it
reduces what leaves the machine whichever model receives the document, and it
does not decide which destination the firm's policy permits.

**No client data passes through evatt until the policy governing it is signed
off, and that includes testing.** A trial run is a disclosure of the document to
whatever the operator does with the output, and a control being evaluated is not
yet a control anyone has agreed to rely on. Use the fabricated files under
`evatt/samples/` until the sign-off exists.

Redaction does not settle confidentiality. Code item 6 covers any information
relating to a client's affairs, not only identifiers, and the Tax Practitioners
Board says practitioners must obtain each client's permission before divulging
client information to a third party, which can include entering it into AI
models and tools ([TPB(GS) 55/2026](https://www.tpb.gov.au/tpbgs-552026-use-artificial-intelligence-and-code-professional-conduct),
issued 22 July 2026; [Confidentiality of client information](https://www.tpb.gov.au/confidentiality-client-information)).
evatt reduces what a disclosure contains; it does not replace that permission.

Build and run from `packages/evatt/`:

```bash
cargo build --locked --release
./target/release/evatt --version
```

On Windows the binary is `target\release\evatt.exe`. Either put the binary
on `PATH` or use its full path in the examples below. Rust 1.99.0 builds the
crate; `git` on `PATH` is the only runtime program it calls.

```
evatt redact  --in notes.md --map entities.json --out build/notes.md
evatt verify  --in build/notes.md --map entities.json
evatt restore --in answer.md --map entities.json --out build/answer.md
```

## Worked example: a question for an outside research tool

A tax research question usually names the client. Redact it before it goes to
any outside AI research tool, and restore the reply on your own machine. Run the
fabricated samples from `packages/evatt/` in a checkout, where this repository's
`.gitignore` already covers the map and `build/`:

```
cp evatt/samples/entities.sample.json entities.json
evatt redact  --in evatt/samples/research-question.md --map entities.json --out build/question.md
evatt verify  --in build/question.md --map entities.json
evatt restore --in evatt/samples/research-answer.md --map entities.json --out build/answer.md
```

The fabricated samples stay at `evatt/samples/` in the source checkout. Copy
that folder into your scratch repository when running an installed binary,
and write the ignore rules below before trying a command.

`build/question.md` carries `CLIENT_01`, `ENTITY_01` and `PERSON_01` in place of
the names and `TFN_01` and `ABN_01` in place of the identifiers. That file, not
the original, is what the tool receives. `research-answer.md` stands in for the
tool's reply: `restore` puts the names back, and the identifiers stay as
placeholders because they are one-way. Read `build/question.md` before you send
it, because a year, an industry and an amount together can still identify a
client. The tool's own terms decide what happens to what you send, and evatt
cannot change them.

## Requirements

The standalone binary and `git` on `PATH`. Every command asks git whether it
would let you commit the map, and refuses to run when the answer is yes or
unclear. A halt asks the same question about the triage path before it writes
one. That question has no answer outside a work tree, so the map, and therefore
the run, must live inside a repository that ignores it.

The rules covering `entities.json`, `*.entities.json`, `*.triage.md` and
`*.disclosure.json` live in this repository's own `.gitignore`. That file
is not part of the binary. **If you installed evatt, you must write your own**
rules in the repository your map and your run live in.
Three kinds of path are guarded, and a rule has to cover every one of them:

```
entities.json
*.entities.json
*.triage.md
*.disclosure.json
```

The first 2 are the map itself, under whichever of the 2 names you use.
The triage rule covers the worklist a halt writes beside `--out`. The
disclosure rule covers local evidence records, whose metadata and map digest
must also stay local. evatt reads the map and never writes it.

Leave any of them out and the run fails closed, naming the path and the rule it
wants, rather than writing the file.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Clean |
| 2 | Halted on candidates, verify found something, disclosure evidence was refused, or `hook pre-tool` met an unmapped placeholder |
| 1 | Malformed input |

A usage error from the command line is a 1, not argparse's usual 2, so a
mistyped option is never mistaken for a document that needs triage.

## Halting

The residual sweep stops the run when it finds a candidate neither earlier pass
recognised. Nothing is written, and a triage file lists each candidate with its
line and context. Classify each candidate, then run again. To clear a
false positive, map that phrase as an `entity`; it will also be replaced and
restored. There is no separate noise allowlist or command-line bypass.

An unclassified numeric token with 8 or more digits halts with kind `number`.
Rewrite a TFN, ABN, ACN or Medicare number in a recognised spelling so pass one
replaces it one-way. Map any other number, such as an account or invoice
reference, as an `entity` using its workpaper spelling. Numeric-only map values
are accepted; restore writes the spelling held in the map. An entity match must
cover every suspicious numeric token it overlaps in full. Mapping just `456`
does not clear `123.456.782`; the complete number still halts.

The number sweep classifies whole tokens, joining digits across at most 2
spaces, tabs, hyphens, Unicode dashes, slashes, dots or commas, within one line.
It removes a leading calendar-valid `yyyy-mm-dd` or `d/m/yyyy` date before
classifying the remainder. A token with exactly one dot and no other separator,
or comma thousands groups with an optional decimal part, is treated as an
amount. Such an amount halts only if its 9, 10 or 11 digits pass a TFN, ACN,
Medicare or ABN check. Other tokens of 8 or more digits halt, including dotted
identifiers, IPv4 addresses and long version strings. A 6 or 7 digit token halts
only straight after an account label: `account`, `acct`, `acc` or `a/c` in any case,
optionally followed by `number`, `num` or `no` and punctuation, as in
`Account number: 123456`. Map it as an `entity`. Other shorter runs, including
unlabelled account numbers, remain outside this sweep. Ordinary long
references can halt too; this policy has no established false positive rate on
real workpapers, and [Detection benchmark](#detection-benchmark) measures fabricated
ones only. The fabricated `negatives.md` sample now halts on its 8-digit statutory
reference.

Digit groups further apart than that are joined only to test them, across any
same-line gap that holds no letter, digit or `#`: wider spacing, a spaced dash, `|`,
`;`, `:`, brackets, emphasis marks, a soft hyphen, a zero-width or other format
character, `&nbsp;` or a tag such as `<td>`. Every 9, 10 and 11 digit stretch is
tested against the TFN, ACN, Medicare and ABN checks, so a digit touching the number
does not hide it, and a pass halts on the whole span. A line wrap, within a blockquote
or not, joins whole groups only. An amount with cents, as in `1,234.56`, ends a
stretch unless an identifier label sits near it; other numbers sharing a line do
not, so a column of whole dollars nearly always halts.

This is the point of the tool. A detector that silently passes what it does not
understand is the failure that leaks.

A halt also deletes any output and manifest already sitting at `--out` from an
earlier run, and a clean run deletes any triage file left there by an earlier
one. What the operator sees is a directory, not one run's exit code, and a
sanitised document sitting beside a worklist that names a real person is what
gets sent.

The triage path is checked against git before it is written, the same question
every command asks about the map. It quotes whole residual lines about a real
document at a path `--out` derived rather than one you typed, so a halt that
cannot write it safely writes nothing and exits 1.

## Structured identifiers are one-way

`restore` reverses named entities only. A TFN, ABN, ACN, BSB or Medicare number
replaced by `redact` is gone, and nothing records its value. Hook mode, below, is
the one place evatt records structured identifiers, and only in its own session map.

## Hook mode

`evatt hook` sits at an agent's tool seam: it masks a tool result before the
model reads it and restores placeholders in the model's tool arguments before
the tool runs. Input is `--in` or standard input; output is `--out` or standard output.

```
evatt hook post-tool --session .evatt/session.json --in result.txt --out masked.txt
evatt hook pre-tool  --session .evatt/session.json --in args.json --out restored.json
```

- `post-tool` replaces TFNs, ABNs, ACNs and Medicare numbers with
  `HOOK_<generation>_TFN_01`, `HOOK_<generation>_ABN_01` and so on, where the
  generation is 8 hex digits chosen when the map is created. Masking is
  reversible, so doubt masks. It masks:
  - every number after an identifier's label, whatever its check digit says,
    including an 8-digit TFN (the ATO calls a TFN 'usually 9 digits' and
    publishes no check for 8);
  - every bare number that passes its check digit, wherever it sits: beside
    other numbers or an amount in a CSV or TSV row or a JSON array, in a path, a
    file name, a URL or an email address, glued to a word, beside a JSON escape
    such as `\n`, or split by spaces, hyphens, dashes, dots, no-break, thin or
    zero-width spaces, in full-width digits too;
  - a number wrapped across a line break, even where a full stop after it reads
    as a list marker (`123 456` then `782.`), the break written as `\n` included;
  - a number of 10 or more digits holding a TFN or an ABN that starts or ends
    inside one of its digit groups, such as an ATO payment reference number,
    which holds the file number: the whole number, as `HOOK_<generation>_NUMBER_01`;
  - any other number of 8 or more digits on the line within 40 bytes of an
    identifier's label, as `HOOK_<generation>_NUMBER_01` when no check names it.

  How the hook reads numbers: an amount is 1 to 3 digits then comma groups of
  exactly 3, with any decimals (`5,928,990`, `1,450.00`), or digits, a point and
  more digits (`450.00`). An amount or a valid date is never cut or joined to
  the digits beside it, and is masked only whole, when its ungrouped whole part
  passes a check (`123456782.15`); an identifier in its usual grouping keeps the
  leading digits an amount would take, so `123 456 782,450.00` masks
  `123 456 782`. Other digit groups join across any gap on one line holding no
  letter, digit or `#`, and across a wrapped line break; markup and the JSON
  escapes `\n`, `\r`, `\t` and `\uXXXX` count as the characters they stand for.
  Overlapping matches merge into one placeholder, so a number beside an
  identifier may be masked with it (`TFN 123456789 2026` becomes
  `TFN HOOK_<generation>_NUMBER_01`), one placeholder can replace several cells
  of a row (`| 123 | 456 | 782 |`), and ordinary numbers that pass a check by
  chance are masked too. A number the scan reads as an identifier is keyed on
  its digits, so its spellings share a placeholder; any other masked text is
  keyed on its exact text. 2 Medicare reference numbers on one card get 2
  placeholders. `redact`'s own placeholders, such as `TFN_01`, pass through
  untouched and are never restored, and so does a `HOOK_` placeholder already
  in the text.
- `pre-tool` puts the first spelling seen back for every `HOOK_` placeholder,
  including one glued to other text (`CHOOK_..._TFN_01`), so only a second
  spelling of a number the scan read comes back in the first one's form. If any placeholder has
  no entry it writes nothing, names the placeholders and exits 2 with 're-read the
  source'. A placeholder from a lost or deleted map carries the old generation,
  so it refuses rather than restoring the identifier a new map numbered the same.
- The session map holds each identifier in clear. It must be a regular file with
  one link that git ignores inside a work tree; evatt checks the file it opened and
  refuses a symlink, a hard link, a directory, a tracked file and, on Unix, any
  mode but owner-only (it writes `0600`). Windows keeps the folder's access
  control; evatt does not check it. `--out` may not name the map. A map is refused
  when it is not in the hook's own encoding (byte for byte, as a write cut short
  leaves it), when an entry's key does not match its value, or when it repeats a
  placeholder or an identifier: delete it and re-read the sources. The map is not
  authenticated: an edit kept in that encoding loads, so swapping 2 entries'
  placeholders restores each to the other's number.
- On any non-zero exit nothing is written to standard output; the wrapper must
  withhold the tool result or the tool call.

What reaches the model in clear:

- names, addresses, dates of birth, email addresses, phone numbers, BSBs and bank
  account numbers, and every other kind `redact` covers but the hook does not;
- a bare number that fails every check digit and has no label within 40 bytes
  on its line, including an 8-digit TFN written without a label;
- an identifier written as an amount, with commas every 3 digits
  (`123,456,782`), unless the scan's labelled match takes it; and an identifier
  whose first or last digit group an amount's comma groups take, other than in
  its usual grouping (`123456,782,450.00`, or `12,345,123 456 782` in an
  unquoted CSV row);
- an ACN or Medicare number inside a longer digit run: only a TFN or ABN window
  makes the hook mask a long number;
- digits glued to the end of a `HOOK_` placeholder already in the text, which
  read as its number (`HOOK_12345678_TFN_01123456782`);
- an escaped digit (`&#49;23456782`) or any encoding other than the JSON
  escapes and markup named above: the hook reads the text as given otherwise;
- an identifier whose digits a non-digit character other than a separator cuts,
  such as a letter or `#`, or a gap a number cannot span (a run of punctuation
  across 2 line breaks);
- identifiers in images, PDFs or other binary output: the hook reads text only;
- an identifier a tool re-encodes after `pre-tool` restored it, for example
  when the model asks a tool to reverse, space out or spell a number.

Hook mode changes text only. Wiring it into a particular agent's hooks, and
deciding which tools pass through it, is the operator's job.

## What the operator has to know

Detection is regular expressions and check digits. It has no idea what a
document is about, and the trade-offs below all favour over-detection, because
an extra placeholder costs a triage decision whilst a miss leaks.

- **`BSB` fires on any hyphenated pair of 3-digit groups**, and accepts a space or
  tab between the groups when labelled, as in `BSB 062 000`. There is no check
  digit for a BSB. An Australian
  general ledger account code written `410-100` is therefore replaced with a
  BSB placeholder, and a real workpaper contains a great many of them. The
  manifest counts will look wrong until you read them that way.
- **`verify` prints finding kinds and locations, without detected values.**
  Inspect the source document privately to review each finding.
- **`verify` re-runs the same detection over the output.** It is not a second,
  independent detector. It catches redaction applied wrongly, a file redacted
  against a different map, a half-redacted file and an output edited by hand.
  It cannot catch a detection bug: what the detector could not see going in it
  cannot see coming out. A clean `verify` says the output agrees with the
  detector, not that the output is clean.
- **Replacement can add a space at a touching junction.** A punctuation-starting
  phone beside a name becomes `PERSON_01 PHONE_01`; 2 touching mapped values
  become separate placeholders. Restore retains that space. Existing emphasis
  between accepted matches keeps its spacing.
- **Some mapped junctions remain unsupported.** A punctuation-edged value after
  a word character, such as `(John Smith)` after `0412 345 678`, can be missed.
  Different mapped values sharing an emphasis delimiter can overlap, leaving
  the later value unmatched, as in `*(Jane Roe)*(John Smith)`. A placeholder-like
  map value such as `XTFN_01` can also rewrite structured output inside a longer
  word. Avoid such map values and inspect the whole output before sending;
  `verify` shares these detection limits.
- **Unmapped names can escape the residual sweep.** It looks for 2 or
  3 capitalised Latin-1 tokens and filters statutory vocabulary. Lower-case
  names, single names, other scripts and names containing statutory words can
  pass unnoticed, and so can a name whose words are split by markup rather than
  spaces, such as `__John__ __Smith__`, `John<br>Smith` or a blockquote wrap.
  Dates and addresses also have limited format coverage.
  Seed known values in the map and inspect the whole output before sending.
- **evatt does not detect an ATO client reference.** No single fixed published
  format exists for one, so a pattern would be guesswork producing either noise
  or false confidence, and a detector nobody can calibrate is worse than a
  documented gap. A document carrying a client reference is the human check's
  job, not the tool's.
- **`restore --out` is not gitignore-guarded.** It writes real names to a path
  you choose, anywhere, so the tool cannot know what rule would cover it. The
  map, the disclosure record and the triage path are guarded,
  because those are either the key or a path evatt derived rather than one you
  typed. Where the restored answer lands is yours to keep out of a commit.
- **A labelled identifier is admitted on the label alone**, with no check
  digit, because something wrote 'TFN' next to those digits and a typo in a
  real tax file number is still a real tax file number. Only a bare digit run
  has to pass a check digit to be replaced. A labelled TFN may have 8 digits,
  as older ones do. The ATO gives its TFN algorithm only on request, so a bare
  8-digit run is never checked as a TFN; it halts as an unclassified number.
- **The triage file carries whole source lines** as context, taken from the
  redacted text rather than the input. It still names every candidate it wants
  classified, so it is gitignored as `*.triage.md` and is not a file to attach
  to anything.
- **`--out` refuses to equal the map or the input**, including the manifest and
  triage paths it derives from `--out`. The map is the only copy of the key,
  and one mistyped path used to overwrite it with redacted markdown.
  The redacted document, manifest and triage paths must also refer to separate
  files, including through symbolic or hard links. A collision returns exit 1
  before any file is written or removed, preserving the previous files.
- **CRLF input is normalised to LF for detection.** The CLI writes the file
  back with the ending its source carried. Restoration uses the map's spelling
  and whitespace, so case variants and wrapped names do not round trip byte
  for byte. A file that mixes endings is normalised to its dominant one.
- **Input is composed to Unicode NFC for detection**, and the sanitised file
  is written composed. A name the map holds as one code point and a document
  spells with a combining mark are one name to both `redact` and `verify`.
- **Markdown between a label and its digits does not break the label.**
  `**TFN**: 123 456 783`, `__TFN__: 123 456 783`, `**ABN no.**: 51 824 753 557`,
  `TFN: **123 456 783**`, `` TFN: `123 456 783` `` and a table cell
  `| TFN | 123 456 783 |` are all labelled identifiers. Emphasis around a
  qualifier alone, as in `Medicare __card__ number:`, breaks the label.
- **Labelled TFNs, ABNs, ACNs and Medicare numbers accept dots, commas and
  Unicode dashes between digits**, as well as up to 2 spaces, tabs or hyphens.
  Existing wrapped identifiers still work. Labels include `tax file no.`,
  `tax file number (TFN)`, `tax file no. (TFN)`, `Australian business number
  (ABN)` and `Australian company number (ACN)`, with `no.` also accepted in the
  last 2. An optional `is`, `was` or `of` can precede the digits.
  Bare identifiers retain space/hyphen grouping; dotted and comma-grouped
  fragments are never removed as bare TFNs, ABNs, ACNs, Medicare numbers or BSBs.
  Slash and Unicode-dash numeric continuations likewise prevent a partial
  one-way replacement; `123456782/00` reaches numeric triage as a whole token.
- **TFN, ABN, ACN and Medicare digit continuations that look like numbered
  list markers halt.** `TFN: 12345678` followed by `1. Next item`, or
  `TFN: 1234567` followed by `82) next`, reaches numeric triage. Longer list
  indices and Unicode spaces around the marker also reach triage. The ambiguity
  halts when each line has fewer than 8 digits or an entity map targets
  the label or digits. Genuine hard wraps such as `TFN: 123` followed by
  `456 782` still replace. This guard covers these 4 identifier families;
  phone numbers retain their existing detection rules.
- **Medicare replaces the card and an optional individual reference number
  together on the same line.** A reference from 1 to 9 joined by up to 2 spaces,
  tabs, slashes or hyphens is consumed, as in `2123 45670 1/1`. The 10-digit card
  core determines its check digit and placeholder, so the same card with and
  without a reference gets one placeholder. A malformed reference reaches triage.
  **Accepted limit:** an individual reference written alone on the next line
  remains in the output. `Medicare: 2123456701` followed by a line containing `1`
  becomes `Medicare: MEDICARE_01` followed by that same `1`. The 10-digit card
  is replaced; the reference alone is below the number sweep's 8-digit floor.
  Ryan accepted this limit on 11 October 2026 (DECISIONS.md ruling 47).
- **A valid identifier that looks like money can pass with no halt.** `1234.56   782`
  holds the valid TFN digits `123456782`, and nothing flags it unless `TFN`, `ABN`,
  `ACN`, `Medicare`, `tax file`, `business number` or `company number` sits within
  40 bytes of it on the same line. Tags inside a label count, as in
  `T<span>F</span>N`, within those 40 bytes; a label on the line above or spelled
  with a character reference, as in `T&#70;N`, does not. A labelled one halts; it is
  never replaced. An unlabelled one stays in the output, so read the output for
  figures that look wrong.
- **Digit groups split wider than a token gap are caught only by their check
  digit.** `123   456   782` halts because its digits pass a TFN check. These are
  known limits, not an exhaustive list, and each passes without a halt in
  `tests/redaction_property.rs`: groups that pass no
  check, including any 8 digit number such as `12   345   678`; a gap holding a
  letter, a digit or `#`, as in `123 and 456 and 782`; a digit in a tag between
  groups; a digit touching a number that also wraps across lines, as in `9123   456`
  above `782`; and a gap holding a blank line, as in `123   456` then a blank line
  then `782`. Groups written alone on their own paragraphs, `123`, `456`, `782`, and
  the ABN equivalent are different: the structured pattern replaces them. A labelled
  number with
  another digit group up to 2 spaces after it, as in `TFN: 123456783 2026`, can fail
  structured detection and now reaches the number halt when the full token
  meets its rules. `Client TFN is 123 456 789` replaces the TFN but still halts
  on the name candidate `Client TFN`; `Tax File Number (TFN)` can likewise
  report `File Number`, and `Net GST`, `Fund ABN` and `Director's TFN` are reported
  the same way. A name candidate can run across a blank line, so 2 headings can
  come back as one value. These name false positives need a mapped entity.
- **A mapped name is matched through the markdown most documents put in it.**
  `_Jane Roe_`, `**Jane Roe**`, `Jane<br>Roe` in a table cell, a name wrapped
  inside a blockquote, `Jane_Roe` and a zero-width joiner between the words are
  all replaced, in upper, lower or mixed case, and the placeholder keeps the
  emphasis around it. These shapes are not reliably redacted, and most pass
  without a halt: first and last names in separate table columns, initials such as
  `J. Roe`, `Jane&nbsp;Roe`, `Jane <em>Roe</em>`, a backslash hard break between
  the words, a name split across code spans and a zero-width character inside a
  word. Read the whole output for them. Matching through markup also reaches
  text that is not a name: a mapped `Net Profit` replaces `` `net*profit` `` in
  a code span, and a name split by a blank line or a `***` rule is replaced as
  one.

Contextual re-identification is not addressed by any of this. Read the
document before you send it.

## Detection benchmark

`tests/benchmark.rs` fills the fabricated workpapers in `evaluation/workpapers`
from one seed, 100 documents each: half with every name, address and date in the
entity map, half with only the client and other entities mapped. A planted value is
an identifier, name, address or date that must be replaced or named by a halt, and
each occurrence is scored at its own position in the document. A candidate covers
each place the sweep saw its value, though triage lists a value once a line. A miss
is an occurrence left in the output whole with no candidate covering it. A residual
fragment counts an occurrence that leaves any of a word or digit group of 3 or more
characters in the output with no candidate covering it; a miss counts here too. A blind-spot value
comes from the limits above and is expected to pass unnoticed: a 7 digit
reference with no account label, an initial or a name in lower case. A false halt is a fully mapped
document that halts on a false candidate. A false candidate covers no planted value.
Halt rate is the share of documents that halt. The counts measure these fabricated
documents only, not accuracy on real workpapers. `cargo test --test benchmark` fails
when this table, its header or its totals drift from the corpus.

| Workpaper | Documents | Planted values | Misses | Residual fragments | Blind-spot values missed | False halts | False candidates | Halt rate |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `bank-reconciliation` | 100 | 700 | 0 | 0 | 0 of 0 | 50 | 200 | 100.0% |
| `client-queries` | 100 | 600 | 0 | 0 | 0 of 0 | 50 | 300 | 100.0% |
| `close-review` | 100 | 300 | 0 | 0 | 0 of 0 | 50 | 546 | 100.0% |
| `columnar-balances` | 100 | 0 | 0 | 0 | 0 of 0 | 0 | 0 | 0.0% |
| `columnar-whole-dollars` | 100 | 0 | 0 | 0 | 0 of 0 | 50 | 637 | 100.0% |
| `director-loan` | 100 | 1000 | 0 | 0 | 199 of 200 | 50 | 100 | 100.0% |
| `gst-tie-out` | 100 | 800 | 0 | 0 | 100 of 100 | 50 | 200 | 100.0% |
| `payroll-tie-out` | 100 | 1300 | 0 | 0 | 0 of 0 | 50 | 200 | 100.0% |
| `split-identifiers` | 100 | 400 | 0 | 0 | 0 of 0 | 0 | 0 | 100.0% |
| Total | 900 | 5100 | 0 | 0 | 299 of 300 | 350 | 2183 | 88.9% |

0 misses does not mean nothing gets through. Planted values are the shapes the sweep
was built for; the hard cases are the blind-spot values, and 299 of 300 passed. Each row repeats one
template with fixed prose and only its slots varying, so the sample behaves like 9
templates, not 900 independent documents, and a halt rate mostly reports that prose.

The miss counts are circular in the same way. The generator that plants each value
and the sweep that must find it were written by the same author from the same list
of shapes, so a miss count of 0 shows the sweep meets its own contract; it is not
recall on workpapers nobody built for it. Recall on real workpapers needs values
labelled by someone other than the author and has not been measured.

`split-identifiers` spells each identifier with one of 7 gaps no structured pattern
takes, and every document halts as it should. `columnar-balances` holds only amounts
with cents, in aligned columns, one per line and in a table, and none halts.
`columnar-whole-dollars` is the same layout without cents, and all 100 halt: joining
every stretch of digits costs that. Inference, not a measurement of real files: expect
to triage any workpaper holding capitalised phrases or a column of whole numbers.

The other false candidates here are capitalised phrases such as
`Business Bank Account`, `Trade Debtors`, `Net GST`, `Fund ABN` and `Director's TFN`,
month names, and runs of 8 or more digits inside SHA-256 digests. Mapping a phrase or
a whole-number span as an `entity` clears it. A map cannot clear a run inside a
digest, because an entry does not match inside a longer word.

## The entity map

One JSON file, `schema_version` and `entries`, each entry holding a real value,
its placeholder, a kind (`client`, `person`, `staff` or `entity`) and the date
it was added. Keep the map append-only: never delete an entry or change what
its placeholder means. Allocate a new ordinal above the highest one ever used
for that kind; deleting the highest entry can lead to its placeholder being reissued.
`evatt/samples/entities.sample.json` is a fabricated map of the right shape.

## Disclosure evidence

`disclosure-record` records local evidence for an intended disclosure.
`disclosure-check` checks that evidence against independently supplied context.
Neither command authenticates a human decision or grants permission to send.

```bash
evatt disclosure-record --in build/notes.md --map entities.json \
  --destination model:sample-tenant:sample-project --decision-ref sample-decision:42 \
  --out build/notes.disclosure.json
evatt disclosure-check --in build/notes.md --map entities.json \
  --destination model:sample-tenant:sample-project --decision-ref sample-decision:42 \
  --record build/notes.disclosure.json
```

Both commands read the file once as immutable bytes and require UTF-8 without
a byte order mark, including empty input. The existing verifier scans decoded
text using its documented CRLF and Unicode NFC normalisation. The payload digest
hashes the original bytes unchanged, including line endings, Unicode composition
and trailing whitespace. Detection retains its documented limits.
The existing replacement-count manifest stays unchanged.

The separate JSON record has exactly `schema`, `output_sha256`,
`entity_map_sha256`, `tool_version`, `destination` and `decision_ref`.
The schema is `evatt.disclosure-evidence/v1`. Its map digest hashes
`evatt.entity-map/v1` followed by a zero byte and the loaded map's JSON: ASCII
escapes, sorted object keys, separators `,` and `:`, `schema_version`, and every
entry's `value`, `placeholder`, `kind` and `added`. Entry order is retained;
map-file formatting is ignored. Only the digest is stored. Candidate maps can
be hashed and compared, so this record remains sensitive metadata.

Destination IDs use 1 to 128 lower case ASCII letters, digits, dots, underscores,
colons or hyphens, starting with a letter or digit. Decision references use the
same form but also permit upper case letters. Inputs are compared exactly;
evatt does not trim them, resolve them or convert them to URLs. Use opaque IDs
that distinguish the actual tenant, account and resource. Never put names,
credentials or bearer tokens in either field.
Use non-secret IDs: command-line arguments can appear in local shell history
and process inspection.

Checking rejects changed bytes, map entries, destination, decision reference or
tool version. It also rejects unknown schemas, duplicate or unknown fields,
incorrect types and hashes, and records larger than 4,096 bytes. Both identifiers
are required on each invocation; do not copy the expected context from the record.

Creation refuses existing paths, including links, and the input's reserved
manifest and triage paths. Checking refuses linked or non-regular record files.
Record paths must not contain links. Both commands require ignored, untracked
records at the time they run. Use a trusted local worktree: these checks do not
confine a process that can change its directories concurrently. Failed writes
can leave an incomplete record, which checking rejects. On Windows, directory
permissions control access; POSIX creation uses owner-only file permissions.

The CLI operates on one immutable snapshot of the supplied payload bytes.
The Python library API is removed in 1.0.0; use the 2 commands above.

**Matching evidence is not permission.** The record is unsigned and can be edited
consistently. An outer sender must independently authenticate the external human
decision for the exact payload and actual destination, then send only the checked
bytes. Reopening the file, re-encoding it, adding message text or attaching another
file needs separate validation. evatt has no send step and cannot prevent manual
copying or authenticate the external decision.

## Documents

- `DATA-FLOW.md`, the network boundary and the 3 passes.
- `DISCLAIMER.md`, what this package does not decide.
- `CONTRIBUTING.md`, the checks, the fixture rule and the claim rule.
- `SECURITY.md`, the security boundary and how to report a vulnerability.

## Licence

Ryan Duguid's code is licensed under [AGPL-3.0-or-later](LICENSE) with [section 7(b) attribution terms](NOTICE). If you redistribute this work or build on it, keep the copyright notices in [NOTICE](NOTICE).

Versions released before this change keep the licences they were released with, including any future grants under those terms.

<sub>This does not take the data outside the Privacy Act: pseudonymised data remains personal information in the hands of anyone holding the key. evatt is not authority to disclose anything. See [DISCLAIMER.md](DISCLAIMER.md).</sub>
