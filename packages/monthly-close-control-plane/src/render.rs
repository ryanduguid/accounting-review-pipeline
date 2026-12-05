// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Render a verified pack as an internal or client copy: Markdown for that
//! audience and a PDF whose text is that Markdown, every page stamped DRAFT
//! unless the pack's exceptions leave nothing to review. The internal copy is
//! the pack's summary; the client copy is built from the fields a client may
//! read. Either is refused when the review's credential redaction would still
//! replace any of its text, as in a pack from a version that did not redact.
use crate::{Result, publication, pyjson::Json, queries, redact, report, viewer};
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

/// The client copy, built only from fields a client may read: the report
/// dates compared and, for each drafted query, its tenant, account,
/// difference, question and evidence requested. Query ids, controls,
/// statuses, the preparer's notes and the year-reset caveat stay internal.
fn client_markdown(document: &Json) -> Result<String> {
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
        "# Client queries".to_owned(),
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

/// The pack's digests and commit: hexadecimal the review wrote, not its
/// input, which a second redaction pass would replace.
fn digests(value: &Json, inside: bool, found: &mut Vec<String>) {
    match value {
        Json::Str(text) if inside => found.extend(
            Some(text.os_text())
                .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_hexdigit())),
        ),
        Json::Array(items) => items.iter().for_each(|item| digests(item, inside, found)),
        Json::Object(members) => {
            for (key, item) in members {
                let key = key.os_text();
                digests(
                    item,
                    inside || key.ends_with("sha256") || key == "commit",
                    found,
                );
            }
        }
        _ => {}
    }
}

/// Refuses `markdown` when the review's credential redaction would still
/// replace any of it. A redacted pack differs from a second pass only at the
/// redaction's own markers and the pack's digests, so the check reads the
/// text between markers with the digests removed; marker-like text that is
/// not a marker is left in, and refused.
fn require_redacted(markdown: &str, document: &Json) -> Result<()> {
    let mut found = Vec::new();
    digests(document, false, &mut found);
    let text = found.iter().fold(markdown.to_owned(), |text, digest| {
        text.replace(digest.as_str(), "")
    });
    let mut pieces = text.split(redact::MARKER);
    let mut between = vec![pieces.next().unwrap().to_owned()];
    for piece in pieces {
        between.push(match piece.split_once(']') {
            Some((number, after))
                if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                after.to_owned()
            }
            _ => format!("{}{piece}", redact::MARKER),
        });
    }
    if between
        .iter()
        .any(|text| redact::credentials(text) != *text)
    {
        return Err("the pack holds credential-shaped text the review's redaction would replace: a version that did not redact wrote it, or it was edited since. Nothing was written; run the review again with this version, then render its pack".into());
    }
    Ok(())
}

/// `line` in the font's WinAnsi encoding; Latin-1 is the shared subset, less
/// the soft hyphen, which WinAnsi shows as a visible one.
fn latin1(line: &str) -> Result<Vec<u8>> {
    line.chars()
        .map(|c| {
            u8::try_from(u32::from(c))
                .ok()
                .filter(|&byte| {
                    byte >= 0x20 && byte != 0x7f && byte != 0xad && !(0x80..0xa0).contains(&byte)
                })
                .ok_or_else(|| {
                    format!("the summary holds {c:?}, which the PDF's built-in font cannot show")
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
    let lines = markdown.lines().map(latin1).collect::<Result<Vec<_>>>()?;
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

/// Verify the pack at `pack_dir` as `view` does, then write
/// `close-summary.md` for `audience` and the PDF rendered from it into the
/// new directory `output`. Returns the PDF's path and its stamp.
pub fn render(pack_dir: &Path, audience: &str, output: &Path) -> Result<(PathBuf, &'static str)> {
    let pack = viewer::verify_pack(pack_dir)?;
    let stamp = stamp(&pack.document)?;
    let markdown = if audience == "client" {
        client_markdown(&pack.document)?
    } else {
        pack.summary_text
    };
    require_redacted(&markdown, &pack.document)?;
    let pdf = pdf(stamp, &markdown)?;
    let written = publication::write_new_files(output, || {
        Ok(vec![
            ("close-summary.md".into(), markdown.into_bytes()),
            ("close-summary.pdf".into(), pdf),
        ])
    })?;
    Ok((written.join("close-summary.pdf"), stamp))
}

#[cfg(test)]
mod tests;
