// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Render a verified pack's summary as an internal or client copy: the
//! Markdown for that audience and a PDF whose text is that Markdown, every
//! page stamped DRAFT unless the pack's overall status is PASS. It reads
//! only a pack `view` verifies, whose text the review already passed through
//! the shared credential redaction, and redacts nothing again: a second pass
//! would re-mark that redaction's own markers.
use crate::{Result, publication, pyjson::Json, viewer};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use std::path::{Path, PathBuf};

pub const AUDIENCES: [&str; 2] = ["internal", "client"];
/// The only section a client copy keeps after the opening lines. Every other
/// heading, known or not, starts internal-only text.
const CLIENT_SECTIONS: [&str; 1] = ["## Client queries"];
/// A4 landscape, in points, with Courier at 7 points: 183 columns, 56 lines
/// below the stamp on each page.
const PAGE: (f32, f32) = (842.0, 595.0);
const MARGIN: f32 = 36.0;
const SIZE: f32 = 7.0;
const LEADING: f32 = 9.0;
const COLUMNS: usize = 183;
const ROWS: usize = 56;

/// FINAL only for a pack whose `overall_status` is PASS; a verified pack can
/// only be PASS with every required control run. Anything else is DRAFT.
pub fn stamp(document: &Json) -> &'static str {
    if document
        .get("overall_status")
        .is_some_and(|status| status.is_str("PASS"))
    {
        "FINAL"
    } else {
        "DRAFT"
    }
}

/// The summary lines `audience` may read. The client copy keeps the opening
/// lines and the client-query section; it drops everything else, so a section
/// added later stays internal until it is listed here.
pub fn audience_markdown(summary: &str, client: bool) -> String {
    let mut keep = true;
    let mut lines = Vec::new();
    for (index, line) in summary.lines().enumerate() {
        if index > 0 && line.starts_with('#') {
            keep = !client || CLIENT_SECTIONS.contains(&line);
        }
        if keep {
            lines.push(line);
        }
    }
    lines.join("\n") + "\n"
}

/// `line` in the font's WinAnsi encoding; Latin-1 is the shared subset.
fn latin1(line: &str) -> Result<Vec<u8>> {
    line.chars()
        .map(|c| {
            u8::try_from(u32::from(c))
                .ok()
                .filter(|&byte| byte >= 0x20 && byte != 0x7f && !(0x80..0xa0).contains(&byte))
                .ok_or_else(|| {
                    format!("the summary holds {c:?}, which the PDF's built-in font cannot show")
                })
        })
        .collect()
}

/// `line` broken at spaces into rows of at most `COLUMNS` characters; a
/// word longer than a row stays whole, so the text never gains a break
/// inside a word.
fn wrap(line: &[u8]) -> Vec<&[u8]> {
    let mut rows = Vec::new();
    let mut rest = line;
    while rest.len() > COLUMNS {
        let Some(at) = rest[..=COLUMNS]
            .iter()
            .rposition(|&b| b == b' ')
            .or_else(|| rest.iter().position(|&b| b == b' '))
        else {
            break;
        };
        rows.push(&rest[..at]);
        rest = &rest[at + 1..];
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
    let stamp = stamp(&pack.document);
    let markdown = audience_markdown(&pack.summary_text, audience == "client");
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
