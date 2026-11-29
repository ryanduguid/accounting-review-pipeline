// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The hook's number reader; README.md 'How the hook reads numbers' states its rule.
//! The text is read once into digit groups and the gaps between them. Escapes and
//! character references count as the characters they stand for, every space-like
//! character as one space, and every script's decimal digits as ASCII digits; each
//! group keeps its byte range in the original text, which is what a placeholder cuts.
use crate::{
    entities,
    patterns::{self, Result},
    pytext, redact,
};
use std::borrow::Cow;

/// Each kind's usual printed groupings, as digit counts. One space-like character,
/// tab, hyphen or wrapped line break joins the groups.
pub const GROUPINGS: [(&str, &[usize]); 4] = [
    ("tfn", &[3, 3, 3]),
    ("acn", &[3, 3, 3]),
    ("abn", &[2, 3, 3, 3]),
    ("medicare", &[4, 5, 1]),
];

/// Each kind written as an amount, with a comma every 3 digits.
pub const COMMA_FORMS: [(&str, &[usize]); 4] = [
    ("tfn", &[3, 3, 3]),
    ("acn", &[3, 3, 3]),
    ("abn", &[2, 3, 3, 3]),
    ("medicare", &[1, 3, 3, 3]),
];

/// The 10 classes a character between digits falls into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Space,
    Tab,
    Hyphen,
    Comma,
    Dot,
    Break,
    Quote,
    Tag,
    Pipe,
    Other,
}

enum Atom {
    Digit(u32),
    Class(Class),
    /// A carriage return: a line break, and one with the line feed after it.
    Cr,
    /// A zero-width character or soft hyphen, read as nothing.
    Skip,
}

/// How a gap joins the groups either side of it, when it does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Join {
    Space,
    Tab,
    Hyphen,
    Comma,
    Dot,
    Wrap,
}

/// What lies between 2 digit groups, counted by class, with the first and last
/// class other than a space.
#[derive(Clone, Copy, Default)]
struct Gap {
    counts: [u32; 10],
    first: Option<Class>,
    last: Option<Class>,
}

impl Gap {
    fn add(&mut self, class: Class) {
        self.counts[class as usize] += 1;
        if class != Class::Space {
            self.first.get_or_insert(class);
            self.last = Some(class);
        }
    }

    fn count(&self, class: Class) -> u32 {
        self.counts[class as usize]
    }

    /// One separator joins; so does one line break with spaces, tabs and at most
    /// one hyphen around it. Markup joins only with one space beside it.
    fn join(&self) -> Option<Join> {
        let tags = self.count(Class::Tag);
        let total = self.counts.iter().sum::<u32>() - tags;
        if tags > 0 {
            return (total == 1 && self.count(Class::Space) == 1).then_some(Join::Space);
        }
        let blank = self.count(Class::Space) + self.count(Class::Tab) + self.count(Class::Hyphen);
        if self.count(Class::Break) == 1 && self.count(Class::Hyphen) <= 1 && total == blank + 1 {
            return Some(Join::Wrap);
        }
        let single = [
            (Class::Space, Join::Space),
            (Class::Tab, Join::Tab),
            (Class::Hyphen, Join::Hyphen),
            (Class::Comma, Join::Comma),
            (Class::Dot, Join::Dot),
        ];
        single
            .into_iter()
            .find(|&(class, _)| total == 1 && self.count(class) == 1)
            .map(|(_, join)| join)
    }

    /// Whether this side of a run is a quoted, markup or table cell's edge.
    fn cell_edge(class: Option<Class>) -> bool {
        matches!(class, Some(Class::Quote | Class::Tag | Class::Pipe))
    }
}

fn classify(c: char) -> Atom {
    if let Some(value) = pytext::decimal_value(c as u32) {
        return Atom::Digit(value);
    }
    Atom::Class(match c {
        ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => Class::Space,
        '\t' => Class::Tab,
        '-' | '\u{2010}'..='\u{2015}' | '\u{2212}' => Class::Hyphen,
        ',' => Class::Comma,
        '.' => Class::Dot,
        '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => Class::Break,
        '\r' => return Atom::Cr,
        '"' | '\'' => Class::Quote,
        '|' => Class::Pipe,
        '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}' => return Atom::Skip,
        _ => Class::Other,
    })
}

/// A character reference (`&nbsp;`, `&#160;`, `&#xA0;`) as the character it stands
/// for; any other named one as `Other`.
fn reference(rest: &str) -> Option<(Atom, usize)> {
    let end = rest.bytes().take(12).position(|b| b == b';')?;
    let body = &rest[1..end];
    let (number, radix) = match body.strip_prefix('#') {
        Some(hex) if hex.starts_with(['x', 'X']) => (&hex[1..], 16),
        Some(decimal) => (decimal, 10),
        None => {
            let named = match body {
                "nbsp" | "ensp" | "emsp" | "thinsp" => Class::Space,
                "quot" | "apos" => Class::Quote,
                _ if !body.is_empty() && body.bytes().all(|b| b.is_ascii_alphanumeric()) => Class::Other,
                _ => return None,
            };
            return Some((Atom::Class(named), end + 1));
        }
    };
    let c = (!number.is_empty() && number.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(number, radix).ok())
        .flatten()
        .and_then(char::from_u32)?;
    Some((classify(c), end + 1))
}

/// A JSON escape, behind any number of backslashes so a string escaped twice reads
/// the same: `\n`, `\r`, `\t`, `\"` and `\uXXXX`. Other backslashes are `Other`.
fn escape(rest: &str) -> (Atom, usize) {
    let slashes = rest.bytes().take_while(|&b| b == b'\\').count();
    let tail = &rest[slashes..];
    let decoded = match tail.bytes().next() {
        Some(b'n') => Some((Atom::Class(Class::Break), 1)),
        Some(b'r') => Some((Atom::Cr, 1)),
        Some(b't') => Some((Atom::Class(Class::Tab), 1)),
        Some(b'"') => Some((Atom::Class(Class::Quote), 1)),
        Some(b'u') => tail
            .get(1..5)
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| char::from_u32(u32::from_str_radix(hex, 16).ok()?))
            .map(|c| (classify(c), 5)),
        _ => None,
    };
    match decoded {
        Some((atom, length)) => (atom, slashes + length),
        None => (Atom::Class(Class::Other), slashes),
    }
}

struct Group {
    start: usize,
    end: usize,
    digits: String,
}

/// The atom at the start of `rest` and its length in bytes; `in_tag` tracks
/// whether a `<name` has opened a tag that a `>` closes.
fn atom_at(rest: &str, in_tag: &mut bool) -> (Atom, usize) {
    let tag_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'/';
    match rest.as_bytes()[0] {
        b'<' if rest
            .as_bytes()
            .get(1)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/') =>
        {
            *in_tag = true;
            (
                Atom::Class(Class::Tag),
                1 + rest[1..].bytes().take_while(tag_name).count(),
            )
        }
        b'>' if *in_tag => {
            *in_tag = false;
            (Atom::Class(Class::Tag), 1)
        }
        b'&' => reference(rest).unwrap_or((Atom::Class(Class::Other), 1)),
        b'\\' => escape(rest),
        _ => {
            let c = rest.chars().next().expect("a character boundary");
            (classify(c), c.len_utf8())
        }
    }
}

/// The digit groups of a text and the gaps around them: `gaps[i]` precedes
/// `groups[i]` and the last gap follows the last group.
struct Reading {
    groups: Vec<Group>,
    gaps: Vec<Gap>,
}

impl Reading {
    /// Reads `text` once. Each placeholder range in `held` (sorted) reads as one
    /// `Other` character.
    fn new(text: &str, held: &[(usize, usize)]) -> Self {
        let mut reading = Self {
            groups: Vec::new(),
            gaps: vec![Gap::default()],
        };
        let (mut at, mut held) = (0, held.iter().peekable());
        let (mut open, mut in_tag, mut after_cr) = (false, false, false);
        while at < text.len() {
            while held.next_if(|&&(start, _)| start < at).is_some() {}
            let (atom, length) = match held.next_if(|&&(start, _)| start == at) {
                Some(&(_, end)) => (Atom::Class(Class::Other), end - at),
                None => atom_at(&text[at..], &mut in_tag),
            };
            let class = match atom {
                Atom::Digit(value) => {
                    reading.digit(value, (at, at + length), open);
                    open = true;
                    None
                }
                Atom::Skip => None,
                Atom::Class(Class::Break) if after_cr => None,
                Atom::Class(class) => Some(class),
                Atom::Cr => Some(Class::Break),
            };
            after_cr = matches!(atom, Atom::Cr);
            if let Some(class) = class {
                in_tag &= class != Class::Break;
                reading.gaps.last_mut().expect("one gap at least").add(class);
                open = false;
            }
            at += length;
        }
        reading
    }

    /// Adds a digit at `range`, to the last group when `open`, else to a new one.
    fn digit(&mut self, value: u32, range: (usize, usize), open: bool) {
        let digit = char::from_digit(value, 10).expect("a decimal digit's value");
        match self.groups.last_mut() {
            Some(group) if open => {
                group.end = range.1;
                group.digits.push(digit);
            }
            _ => {
                self.groups.push(Group {
                    start: range.0,
                    end: range.1,
                    digits: digit.into(),
                });
                self.gaps.push(Gap::default());
            }
        }
    }

    /// How group `i` joins group `i + 1`, if it does.
    fn join(&self, i: usize) -> Option<Join> {
        self.gaps
            .get(i + 1)
            .filter(|_| i + 1 < self.groups.len())
            .and_then(Gap::join)
    }

    /// Whether group `i` is the digits after a decimal point.
    fn fraction(&self, i: usize) -> bool {
        i > 0 && self.join(i - 1) == Some(Join::Dot)
    }

    fn digits(&self, first: usize, last: usize) -> String {
        self.groups[first..=last].iter().map(|g| g.digits.as_str()).collect()
    }

    /// For each group, the first and last group of the run it sits in, where
    /// `joins` says which joins link a run.
    fn runs(&self, joins: &[Join]) -> Vec<(usize, usize)> {
        let count = self.groups.len();
        let mut bounds = vec![(0, 0); count];
        let mut first = 0;
        for i in 0..count {
            if !self.join(i).is_some_and(|j| joins.contains(&j)) {
                bounds[first..=i].fill((first, i));
                first = i + 1;
            }
        }
        bounds
    }

    /// The windows starting at group `i` that are written in a form the table in
    /// README.md lists and pass that kind's check.
    fn written_forms(&self, i: usize, found: &mut Vec<(usize, usize, &'static str)>) -> Result<()> {
        let spaced = &[Join::Space, Join::Tab, Join::Hyphen, Join::Wrap][..];
        // The usual groupings; the same joined by points, as a whole dotted
        // number; and each kind's comma form.
        for (forms, joins) in [
            (GROUPINGS, spaced),
            (GROUPINGS, &[Join::Dot]),
            (COMMA_FORMS, &[Join::Comma]),
        ] {
            for (kind, sizes) in forms {
                let last = i + sizes.len() - 1;
                let fits = last < self.groups.len()
                    && sizes
                        .iter()
                        .enumerate()
                        .all(|(k, &size)| self.groups[i + k].digits.len() == size)
                    && (i..last).all(|k| self.join(k).is_some_and(|j| joins.contains(&j)))
                    && (joins != [Join::Dot] || self.join(last) != Some(Join::Dot));
                if fits && patterns::valid(kind, &self.digits(i, last))? {
                    found.push((i, last, kind));
                }
            }
        }
        Ok(())
    }

    /// Every window the rule masks, as group index ranges with their kind.
    fn windows(&self, label_text: &str) -> Result<Vec<(usize, usize, &'static str)>> {
        let spaced_runs = self.runs(&[Join::Space, Join::Hyphen]);
        let mut found = Vec::new();
        for (i, group) in self.groups.iter().enumerate() {
            // Digits after a decimal point start no identifier.
            if self.fraction(i) {
                continue;
            }
            let length = group.digits.len();
            let kind = if (9..=11).contains(&length) {
                redact::checked_kind(&group.digits)?
            } else {
                None
            };
            if let Some(kind) = kind {
                found.push((i, i, kind));
            } else if length >= 10 && embeds_identifier(&group.digits)? {
                found.push((i, i, "number"));
            }
            self.written_forms(i, &mut found)?;
            let (first, last) = spaced_runs[i];
            if first == i {
                let digits = self.digits(first, last);
                let cell = Gap::cell_edge(self.gaps[first].last) && Gap::cell_edge(self.gaps[last + 1].first);
                if last > first && cell && (9..=11).contains(&digits.len()) {
                    found.extend(redact::checked_kind(&digits)?.map(|kind| (first, last, kind)));
                }
                let span = (self.groups[first].start, self.groups[last].end);
                if digits.len() >= 8 && redact::label_near(label_text, span) {
                    found.push((first, last, redact::checked_kind(&digits)?.unwrap_or("number")));
                }
            }
        }
        Ok(found)
    }

    /// The phone number group `i` sits in, if any: 4 3 3 groups led by 0, 1300 or
    /// 1800, or 2 3 3 3 led by 61, joined by single spaces and to no digits before.
    fn phone(&self, i: usize) -> Option<(usize, usize)> {
        let shapes = [
            (&[4, 3, 3][..], &["0", "1300", "1800"][..]),
            (&[2, 3, 3, 3][..], &["61"][..]),
        ];
        shapes.into_iter().find_map(|(sizes, leads)| {
            (i.saturating_sub(sizes.len() - 1)..=i).find_map(|first| {
                let last = first + sizes.len() - 1;
                let fits = last < self.groups.len()
                    && (first == 0 || self.join(first - 1).is_none())
                    && leads.iter().any(|lead| self.groups[first].digits.starts_with(lead))
                    && sizes
                        .iter()
                        .enumerate()
                        .all(|(k, &size)| self.groups[first + k].digits.len() == size)
                    && (first..last).all(|k| self.join(k) == Some(Join::Space));
                fits.then_some((first, last))
            })
        })
    }

    /// `found` as byte spans, each widened so it cuts no date, comma-grouped amount,
    /// phone number or decimals: one taken in makes the span NUMBER. A comma run
    /// whose first group joins the digits before it belongs to them, not an amount.
    fn widen(&self, found: Vec<(usize, usize, &'static str)>) -> Vec<(usize, usize, &'static str)> {
        let dates = self.runs(&[Join::Hyphen]);
        let amounts = self.runs(&[Join::Comma]);
        let whole = |i: usize| {
            let (first, last) = dates[i];
            let date = (last == first + 2 && is_date(&self.groups[first..=last])).then_some((first, last));
            let (first, last) = amounts[i];
            let amount = last > first
                && (first == 0 || self.join(first - 1).is_none())
                && (1..=3).contains(&self.groups[first].digits.len())
                && self.groups[first + 1..=last].iter().all(|g| g.digits.len() == 3);
            [date, amount.then_some((first, last)), self.phone(i)]
                .into_iter()
                .flatten()
                .reduce(|x, y| (x.0.min(y.0), x.1.max(y.1)))
        };
        found
            .into_iter()
            .map(|(a, b, kind)| {
                let first = whole(a).map_or(a, |(first, _)| first);
                let mut last = whole(b).map_or(b, |(_, last)| last);
                let kind = if (first, last) == (a, b) { kind } else { "number" };
                if self.join(last) == Some(Join::Dot) {
                    last += 1;
                }
                (self.groups[first].start, self.groups[last].end, kind)
            })
            .collect()
    }
}

/// Whether a 9-digit window of a longer run passes the TFN check, or an 11-digit
/// one the ABN check, as in an ATO payment reference number.
fn embeds_identifier(digits: &str) -> Result<bool> {
    for (width, kind) in [(9, "tfn"), (11, "abn")] {
        for start in 0..digits.len().saturating_sub(width - 1) {
            if patterns::valid(kind, &digits[start..start + width])? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The identifiers the hook reads in `text` as byte spans with their kind; README.md
/// 'How the hook reads numbers' states the rule. `held` are the `HOOK_` placeholders
/// already in the text, sorted: read as `Other`, never as a label.
pub fn identifiers(text: &str, held: &[(usize, usize)]) -> Result<Vec<(usize, usize, &'static str)>> {
    let mut label_text = Cow::Borrowed(text);
    if !held.is_empty() {
        let mut bytes = text.as_bytes().to_vec();
        for &(start, end) in held {
            bytes[start..end].fill(b'#');
        }
        label_text = Cow::Owned(String::from_utf8(bytes).expect("whole ASCII placeholders were blanked"));
    }
    let reading = Reading::new(text, held);
    let found = reading.windows(&label_text)?;
    Ok(reading.widen(found))
}

/// Whether 3 hyphen-joined groups are a valid `yyyy-mm-dd` or `dd-mm-yyyy` date.
fn is_date(groups: &[Group]) -> bool {
    let value = |k: usize| groups[k].digits.parse::<u32>().unwrap_or(0);
    let lengths: Vec<usize> = groups.iter().map(|g| g.digits.len()).collect();
    match lengths.as_slice() {
        [4, 2, 2] => entities::date_valid(value(0), value(1), value(2)),
        [1 | 2, 1 | 2, 4] => entities::date_valid(value(2), value(1), value(0)),
        _ => false,
    }
}
