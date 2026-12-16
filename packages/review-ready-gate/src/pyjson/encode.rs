// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::fmt::Write;

use super::{Json, PyStr, float_repr};

fn write_str(out: &mut String, s: &PyStr) {
    out.push('"');
    for &cp in &s.0 {
        match cp {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from_u32(cp).unwrap()),
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0a => out.push_str("\\n"),
            0x0c => out.push_str("\\f"),
            0x0d => out.push_str("\\r"),
            0x10000.. => {
                let v = cp - 0x10000;
                let high = 0xd800 + (v >> 10);
                let low = 0xdc00 + (v & 0x3ff);
                write!(out, "\\u{high:04x}\\u{low:04x}").unwrap();
            }
            _ => write!(out, "\\u{cp:04x}").unwrap(),
        }
    }
    out.push('"');
}

struct Format {
    sort_keys: bool,
    comma: &'static str,
    colon: &'static str,
    multiline: bool,
}

impl Format {
    fn render(&self, value: &Json) -> String {
        let mut out = String::new();
        self.write(&mut out, value, 0, &mut Vec::new());
        out
    }

    fn indent(&self, out: &mut String, level: usize) {
        if self.multiline {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', level * 2));
        }
    }

    fn item(&self, out: &mut String, index: usize, level: usize) {
        if index != 0 {
            out.push_str(self.comma);
        }
        self.indent(out, level + 1);
    }

    fn write<'a>(
        &self,
        out: &mut String,
        value: &'a Json,
        level: usize,
        sorted: &mut Vec<&'a (PyStr, Json)>,
    ) {
        match value {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(i) => out.push_str(&i.to_str_radix(10)),
            Json::Float(f) if f.is_nan() => out.push_str("NaN"),
            Json::Float(f) if f.is_infinite() => {
                out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" })
            }
            Json::Float(f) => out.push_str(&float_repr(*f)),
            Json::Str(s) => write_str(out, s),
            Json::Object(pairs) => self.object(out, pairs, level, sorted),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    self.item(out, i, level);
                    self.write(out, item, level + 1, sorted);
                }
                if !items.is_empty() {
                    self.indent(out, level);
                }
                out.push(']');
            }
        }
    }

    fn object<'a>(
        &self,
        out: &mut String,
        pairs: &'a [(PyStr, Json)],
        level: usize,
        sorted: &mut Vec<&'a (PyStr, Json)>,
    ) {
        out.push('{');
        // Reuse the same buffer for siblings. Nested objects sort only their own suffix.
        let start = sorted.len();
        let sort = self.sort_keys && !pairs.is_sorted_by(|a, b| a.0 <= b.0);
        if sort {
            sorted.extend(pairs);
            sorted[start..].sort_by(|a, b| a.0.cmp(&b.0));
        }
        for (i, pair) in pairs.iter().enumerate() {
            let (key, item) = if sort { sorted[start + i] } else { pair };
            self.item(out, i, level);
            write_str(out, key);
            out.push_str(self.colon);
            self.write(out, item, level + 1, sorted);
        }
        sorted.truncate(start);
        if !pairs.is_empty() {
            self.indent(out, level);
        }
        out.push('}');
    }
}

/// `json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)`.
#[cfg(any(test, feature = "probe"))]
pub fn canonical(value: &Json) -> String {
    Format {
        sort_keys: true,
        comma: ",",
        colon: ":",
        multiline: false,
    }
    .render(value)
}

/// `json.dumps(value, sort_keys=sort_keys, ensure_ascii=True)`.
pub fn dumps(value: &Json, sort_keys: bool) -> String {
    Format {
        sort_keys,
        comma: ", ",
        colon: ": ",
        multiline: false,
    }
    .render(value)
}

/// `json.dumps(value, indent=2, sort_keys=True)`.
pub fn pretty(value: &Json) -> String {
    Format {
        sort_keys: true,
        comma: ",",
        colon: ": ",
        multiline: true,
    }
    .render(value)
}
