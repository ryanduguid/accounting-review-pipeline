// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Render a verified pack as an internal or client copy: Markdown for that
//! audience and a PDF whose text is that Markdown, every page stamped DRAFT
//! unless the pack's exceptions leave nothing to review. The internal copy is
//! the pack's summary; the client copy is built from the fields a client may
//! read. Either is refused when the review's credential redaction would still
//! replace any of its text, as in a pack from a version that did not redact.
use crate::{Result, equity, publication, pyjson::Json, queries, redact, report, viewer};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use std::path::{Path, PathBuf};

pub const AUDIENCES: [&str; 2] = ["internal", "client"];
/// A4 landscape, in points, with Courier at 7 points: 183 columns, 56 lines
/// below the stamp on each page.
const PAGE: (f32, f32) = (842.0, 595.0);
const MARGIN: f32 = 36.0;
const SIZE: f32 = 7.0;
const LEADING: f32 = 9.0;
const COLUMNS: usize = 183;
const ROWS: usize = 56;

/// FINAL only when no exception is REVIEW or BLOCKED. An unmet required
/// control is a REVIEW exception the verifier matched to the pack's required
/// controls, so FINAL also means none is unmet. The overall status must be
/// the one the review derives from those exceptions; a pack that says
/// otherwise was edited and renders nothing.
fn stamp(document: &Json) -> Result<&'static str> {
    let exceptions = document.at("exceptions").as_array().unwrap();
    let derived = ["BLOCKED", "REVIEW"]
        .into_iter()
        .find(|status| {
            exceptions
                .iter()
                .any(|item| item.at("status").is_str(status))
        })
        .unwrap_or("PASS");
    let stated = viewer::field(document, "overall_status");
    if stated != derived {
        return Err(format!(
            "the pack's overall status is {stated}, but its exceptions make it {derived}: the pack was edited after its review, so run the review again"
        ));
    }
    Ok(if derived == "PASS" { "FINAL" } else { "DRAFT" })
}

/// The client copy, built only from fields a client may read: a heading
/// carrying `stamp`, the report dates compared and, for each drafted query,
/// its tenant, account, difference, question and evidence requested. Query
/// ids, controls, statuses, the preparer's notes and the year-reset caveat
/// stay internal.
fn client_markdown(document: &Json, stamp: &str) -> Result<String> {
    let queries = document
        .get("client_queries")
        .and_then(Json::as_array)
        .ok_or("the pack carries no client-query register, so it holds nothing for a client; run the review again with this version")?;
    let dates = |member| {
        let dates = document.at(member).as_array().unwrap();
        dates
            .iter()
            .map(|date| date.as_pystr().unwrap().os_text())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = vec![
        format!("# Client queries ({stamp})"),
        String::new(),
        format!(
            "Report date(s): {}, compared with {}.",
            dates("current_report_dates"),
            dates("prior_report_dates")
        ),
        String::new(),
    ];
    if queries.is_empty() {
        lines.push("There are no questions for this period.".into());
    } else {
        lines.push("| Tenant | Account | Difference | Question | Evidence requested |".into());
        lines.push("| --- | --- | ---: | --- | --- |".into());
    }
    for item in queries {
        let evidence = viewer::field(item, "evidence_requested");
        lines.push(format!(
            "| {} | {} | {} | {} | {} |",
            report::md_cell(viewer::absent(&viewer::field(item, "tenant"))),
            report::md_cell(&viewer::account(item)),
            viewer::absent(&viewer::field(item, "difference")),
            report::md_cell(&viewer::field(item, "question")),
            report::md_cell(
                evidence
                    .strip_suffix(queries::YEAR_RESET_CAVEAT)
                    .unwrap_or(&evidence)
            )
        ));
    }
    Ok(lines.join("\n") + "\n")
}

/// The values under keys ending `sha256` or named `commit`, where `commit`
/// says the caller is under one and which: the pack's digests and commit.
/// Each must be in the form the review writes, a digest of 64 lowercase
/// hexadecimal digits or a commit of 40 (or `unknown`, which exempts nothing),
/// so a pack cannot choose the text the redaction check ignores.
fn keyed_digests(value: &Json, commit: Option<bool>, found: &mut Vec<String>) -> Result<()> {
    match value {
        Json::Array(items) => items
            .iter()
            .try_for_each(|item| keyed_digests(item, commit, found)),
        Json::Object(members) => members.iter().try_for_each(|(key, item)| {
            let key = key.os_text();
            let here = (key.ends_with("sha256") || key == "commit").then_some(key == "commit");
            keyed_digests(item, commit.or(here), found)
        }),
        _ => {
            let Some(commit) = commit else {
                return Ok(());
            };
            let text = value
                .as_pystr()
                .map(|text| text.os_text())
                .unwrap_or_default();
            if commit && text == "unknown" {
                return Ok(());
            }
            let shape: fn(&str) -> bool = if commit {
                report::is_commit
            } else {
                viewer::is_digest
            };
            if !shape(&text) {
                return Err("the pack records a digest or commit that is not in the form the review writes (64 lowercase hexadecimal digits, or 40 for a commit), so the credential check cannot exempt it. Nothing was written".into());
            }
            found.push(text);
            Ok(())
        }
    }
}

/// `text` without each `digest` in it that stands alone, with no word
/// character, as the redaction reads words, on either side.
fn without(text: &str, digest: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut from = 0;
    for (at, _) in text.match_indices(digest) {
        let end = at + digest.len();
        if !text[..at].ends_with(redact::is_word) && !text[end..].starts_with(redact::is_word) {
            kept.push_str(&text[from..at]);
            from = end;
        }
    }
    kept + &text[from..]
}

/// The hexadecimal the review wrote, not its input, which a second redaction
/// pass would replace: the pack's digests and commit, and the digests the
/// summary computes for each calculation-evidence entry and for the equity
/// reconciliation, which the verifier recomputes from the same members.
fn digests(document: &Json) -> Result<Vec<String>> {
    let mut found = Vec::new();
    keyed_digests(document, None, &mut found)?;
    if let Some(entries) = document
        .get("calculation_evidence")
        .and_then(|block| block.get("supplied"))
        .and_then(Json::as_array)
    {
        for entry in entries {
            found.push(report::entry_digest(entry)?);
        }
    }
    found.extend(
        document
            .get("equity_reconciliation")
            .map(equity::result_digest),
    );
    Ok(found)
}

/// Refuses `markdown` when the review's credential redaction would still
/// replace any of it. A redacted pack differs from a second pass only at the
/// redaction's own markers and its digests, so the check removes each digest
/// where it stands alone, with no word character on either side, and reads
/// the text up to each marker together with the marker and the word
/// characters glued to it: the redaction may replace that marker alone.
/// Marker text in an unredacted pack is thus no cover for a value typed
/// straight after it; a value after a space or other punctuation is read as
/// separate text. Marker-like text that is not a marker is left in, and
/// refused.
fn require_redacted(markdown: &str, document: &Json) -> Result<()> {
    let text = digests(document)?
        .iter()
        .fold(markdown.to_owned(), |text, digest| without(&text, digest));
    let mut pieces = text.split(redact::MARKER);
    let mut between = vec![pieces.next().unwrap().to_owned()];
    let mut markers = Vec::new();
    for piece in pieces {
        match piece.split_once(']') {
            Some((number, after))
                if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                markers.push(format!("{}{number}]", redact::MARKER));
                between.push(after.to_owned());
            }
            _ => between
                .last_mut()
                .unwrap()
                .push_str(&format!("{}{piece}", redact::MARKER)),
        }
    }
    let redacted = between.iter().enumerate().all(|(index, piece)| {
        let marker = markers.get(index).map_or("", String::as_str);
        let glued = between.get(index + 1).map_or("", |next| {
            let end = next
                .find(|c: char| !c.is_alphanumeric() && !"-_./+=~%".contains(c))
                .unwrap_or(next.len());
            &next[..end]
        });
        redact::credentials(&format!("{piece}{marker}{glued}"))
            .strip_prefix(piece.as_str())
            .and_then(|rest| rest.strip_suffix(glued))
            .is_some_and(|rest| {
                rest == redact::credentials(marker)
                    || (!marker.is_empty() && redact::is_marker(rest))
            })
    });
    if !redacted {
        return Err("the pack holds credential-shaped text the review's redaction would replace: a version that did not redact wrote it, or it was edited since. Nothing was written; run the review again with this version, then render its pack".into());
    }
    Ok(())
}

/// The characters WinAnsiEncoding places at bytes 0x80 to 0x9F, in order; NUL
/// stands for the 5 bytes it leaves undefined.
const WIN_ANSI_HIGH: [char; 32] = [
    '\u{20ac}', '\0', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\0', '\u{17d}', '\0', '\0',
    '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}',
    '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\0', '\u{17e}', '\u{178}',
];

/// `line` in the font's WinAnsi encoding: Latin-1 less the soft hyphen, which
/// WinAnsi shows as a visible one, and the dashes, curly quotes, euro sign and
/// other characters it places at 0x80 to 0x9F.
fn win_ansi(line: &str) -> Result<Vec<u8>> {
    line.chars()
        .map(|c| {
            WIN_ANSI_HIGH
                .iter()
                .position(|&high| high == c && c != '\0')
                .and_then(|at| u8::try_from(0x80 + at).ok())
                .or_else(|| {
                    u8::try_from(u32::from(c)).ok().filter(|&byte| {
                        byte >= 0x20
                            && byte != 0x7f
                            && byte != 0xad
                            && !(0x80..0xa0).contains(&byte)
                    })
                })
                .ok_or_else(|| {
                    format!("the text holds {c:?}, which the PDF's built-in font cannot show")
                })
        })
        .collect()
}

/// `line` broken into rows of at most `COLUMNS` characters, at the last space
/// that fits, or inside a word longer than a row, so every character stays
/// on the page.
fn wrap(line: &[u8]) -> Vec<&[u8]> {
    let mut rows = Vec::new();
    let mut rest = line;
    while rest.len() > COLUMNS {
        let (row, next) = match rest[..=COLUMNS].iter().rposition(|&b| b == b' ') {
            Some(at) => (&rest[..at], &rest[at + 1..]),
            None => rest.split_at(COLUMNS),
        };
        rows.push(row);
        rest = next;
    }
    rows.push(rest);
    rows
}

/// A PDF of `markdown`, one row per wrapped line under `stamp` on each page.
/// It holds no date or random identifier, so equal inputs give equal bytes.
pub fn pdf(stamp: &str, markdown: &str) -> Result<Vec<u8>> {
    let lines = markdown.lines().map(win_ansi).collect::<Result<Vec<_>>>()?;
    let rows: Vec<&[u8]> = lines.iter().flat_map(|line| wrap(line)).collect();
    let pages: Vec<_> = rows.chunks(ROWS).collect();
    let (catalog, tree, font) = (Ref::new(1), Ref::new(2), Ref::new(3));
    let page_ref = |index: usize| Ref::new(4 + 2 * i32::try_from(index).unwrap());
    let mut pdf = Pdf::new();
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree)
        .kids((0..pages.len()).map(page_ref))
        .count(i32::try_from(pages.len()).unwrap());
    pdf.type1_font(font)
        .base_font(Name(b"Courier"))
        .encoding_predefined(Name(b"WinAnsiEncoding"));
    for (index, page_rows) in pages.into_iter().enumerate() {
        let id = page_ref(index);
        let contents = Ref::new(id.get() + 1);
        let mut page = pdf.page(id);
        page.media_box(Rect::new(0.0, 0.0, PAGE.0, PAGE.1))
            .parent(tree)
            .contents(contents);
        page.resources().fonts().pair(Name(b"F1"), font);
        page.finish();
        let mut content = Content::new();
        content
            .begin_text()
            .set_font(Name(b"F1"), SIZE)
            .set_leading(LEADING)
            .next_line(MARGIN, PAGE.1 - MARGIN)
            .show(Str(stamp.as_bytes()));
        for row in page_rows {
            content.next_line_using_leading().show(Str(row));
        }
        content.end_text();
        pdf.stream(contents, &content.finish());
    }
    Ok(pdf.finish())
}

/// Verify the pack at `pack_dir` as `view` does, then write the Markdown for
/// `audience` and the PDF rendered from it into the new directory `output`:
/// `close-summary.md` and `.pdf` for `internal`, `client-queries.md` and
/// `.pdf` for `client`. Returns the PDF's path and its stamp.
pub fn render(pack_dir: &Path, audience: &str, output: &Path) -> Result<(PathBuf, &'static str)> {
    let name = match audience {
        "internal" => "close-summary",
        "client" => "client-queries",
        _ => {
            return Err(format!(
                "unknown audience {audience:?}: choose from internal, client"
            ));
        }
    };
    let pack = viewer::verify_pack(pack_dir)?;
    let stamp = stamp(&pack.document)?;
    let markdown = if audience == "client" {
        client_markdown(&pack.document, stamp)?
    } else {
        pack.summary_text
    };
    require_redacted(&markdown, &pack.document)?;
    let pdf = pdf(stamp, &markdown)?;
    let written = publication::write_new_files(output, || {
        Ok(vec![
            (format!("{name}.md"), markdown.into_bytes()),
            (format!("{name}.pdf"), pdf),
        ])
    })?;
    Ok((written.join(format!("{name}.pdf")), stamp))
}

#[cfg(test)]
mod tests;
