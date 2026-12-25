//! CPython's `json` module as this crate uses it: `json.loads` with a
//! duplicate-key hook, `json.dumps(sort_keys=True)` in its canonical and
//! `indent=2` forms, and Python equality over the parsed values.
//!
//! Strings are code point sequences so a lone surrogate from a `\uD800`
//! escape survives parsing and re-serialisation, as it does in Python.

//! Copied from elizabeth-anne-alexander/src/pyjson.rs; adapted for evatt
//! plain map loads versus strict disclosure loads, retaining lone surrogates.

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

/// A Python `str`: Unicode code points, possibly including lone surrogates.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PyStr(pub Vec<u32>);

impl From<&str> for PyStr {
    fn from(text: &str) -> PyStr {
        PyStr(text.chars().map(|ch| ch as u32).collect())
    }
}

impl PyStr {
    /// A str from an OS string's text, with carried code points back as the
    /// lone surrogates Python held (see `pytext::push_code_point`).
    pub fn from_os_text(text: &str) -> PyStr {
        PyStr(crate::pytext::code_points(text).collect())
    }

    /// The reverse of `from_os_text`: lone surrogates as carried code points.
    pub fn os_text(&self) -> String {
        let mut out = String::new();
        self.0
            .iter()
            .for_each(|&cp| crate::pytext::push_code_point(&mut out, cp));
        out
    }

    /// The text, or `None` when it holds a lone surrogate (not encodable as UTF-8).
    pub fn to_utf8(&self) -> Option<String> {
        self.0.iter().map(|&cp| char::from_u32(cp)).collect()
    }

    pub fn is(&self, text: &str) -> bool {
        self.0.iter().copied().eq(text.chars().map(|ch| ch as u32))
    }
}

#[derive(Clone, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    Str(PyStr),
    Array(Vec<Json>),
    Object(Vec<(PyStr, Json)>),
}

impl Json {
    pub fn str(text: &str) -> Json {
        Json::Str(PyStr::from(text))
    }

    pub fn int(value: i64) -> Json {
        Json::Int(BigInt::from(value))
    }

    pub fn object<const N: usize>(pairs: [(&str, Json); N]) -> Json {
        Json::Object(
            pairs
                .into_iter()
                .map(|(key, value)| (PyStr::from(key), value))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(pairs) => pairs.iter().find(|(k, _)| k.is(key)).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `obj[key]` for a key the caller has already proved present.
    pub fn at(&self, key: &str) -> &Json {
        self.get(key).unwrap_or_else(|| panic!("key {key} checked present"))
    }

    pub fn as_pystr(&self) -> Option<&PyStr> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn keys(&self) -> Option<Vec<&PyStr>> {
        match self {
            Json::Object(pairs) => Some(pairs.iter().map(|(k, _)| k).collect()),
            _ => None,
        }
    }

    /// `set(obj) == required` for a dict; false for anything else.
    pub fn has_exact_keys(&self, required: &[&str]) -> bool {
        match self.keys() {
            Some(keys) => keys.len() == required.len() && required.iter().all(|r| keys.iter().any(|k| k.is(r))),
            None => false,
        }
    }

    pub fn is_str(&self, text: &str) -> bool {
        matches!(self, Json::Str(s) if s.is(text))
    }

    /// `isinstance(value, int) and not isinstance(value, bool)`, as an i64 when it fits.
    pub fn as_plain_int(&self) -> Option<&BigInt> {
        match self {
            Json::Int(i) => Some(i),
            _ => None,
        }
    }
}

/// Python `==` between two parsed values. `nested` applies the identity
/// shortcut that container comparison uses: every NaN json.loads produces is
/// the same float object, so `[NaN] == [NaN]` while `NaN != NaN`.
pub fn py_eq(a: &Json, b: &Json, nested: bool) -> bool {
    use Json::*;
    fn number(value: &Json) -> Option<Result<BigInt, f64>> {
        match value {
            Bool(b) => Some(Ok(BigInt::from(*b as u8))),
            Int(i) => Some(Ok(i.clone())),
            Float(f) => Some(Err(*f)),
            _ => None,
        }
    }
    match (a, b) {
        (Null, Null) => true,
        (Str(x), Str(y)) => x == y,
        (Array(x), Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q, true)),
        (Object(x), Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.iter().any(|(k2, v2)| k == k2 && py_eq(v, v2, true)))
        }
        _ => match (number(a), number(b)) {
            (Some(Ok(x)), Some(Ok(y))) => x == y,
            (Some(Err(x)), Some(Err(y))) => x == y || (nested && x.is_nan() && y.is_nan()),
            (Some(Ok(i)), Some(Err(f))) | (Some(Err(f)), Some(Ok(i))) => {
                f.is_finite() && f.fract() == 0.0 && BigInt::from_f64(f).is_some_and(|g| g == i)
            }
            _ => false,
        },
    }
}

/// Why `json.loads` with this crate's hook did not return a value.
#[derive(Debug, PartialEq)]
pub enum LoadError {
    /// `json.JSONDecodeError`.
    Invalid,
    Decode(String),
    /// The object_pairs_hook refused a key spelt twice.
    DuplicateKey(PyStr),
    /// An uncaught exception in CPython (integer digit limit, recursion), which exits 1.
    Crash(String),
}

const MAX_INT_DIGITS: usize = 4300;
const MAX_DEPTH: usize = 10_000;

type Step<'a> = fn(&mut Parser<'a>, usize) -> Result<(Json, usize), LoadError>;

struct Parser<'a> {
    text: &'a [u32],
    depth: usize,
    unique: bool,
    reject_constants: bool,
    error: std::cell::Cell<Option<(&'static str, usize)>>,
}

/// A backslash escape other than `\u`.
fn simple_escape(escape: u32) -> Result<u32, LoadError> {
    match char::from_u32(escape) {
        Some('"') => Ok(0x22),
        Some('\\') => Ok(0x5C),
        Some('/') => Ok(0x2F),
        Some('b') => Ok(0x08),
        Some('f') => Ok(0x0C),
        Some('n') => Ok(0x0A),
        Some('r') => Ok(0x0D),
        Some('t') => Ok(0x09),
        _ => Err(LoadError::Invalid),
    }
}

fn is_ws(cp: u32) -> bool {
    matches!(cp, 0x20 | 0x09 | 0x0A | 0x0D)
}

/// `json.loads(text, object_pairs_hook=<refuse duplicates>)`.
pub fn loads(text: &str) -> Result<Json, LoadError> {
    loads_with(text, true, false)
}

pub fn loads_plain(text: &str) -> Result<Json, LoadError> {
    loads_with(text, false, false)
}

pub fn loads_record(text: &str) -> Result<Json, LoadError> {
    loads_with(text, true, true)
}

fn loads_with(text: &str, unique: bool, reject_constants: bool) -> Result<Json, LoadError> {
    let cps: Vec<u32> = text.chars().map(|ch| ch as u32).collect();
    if cps.first() == Some(&0xFEFF) {
        return Err(if unique {
            LoadError::Invalid
        } else {
            LoadError::Decode("Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)".into())
        });
    }
    let mut parser = Parser {
        text: &cps,
        depth: 0,
        unique,
        reject_constants,
        error: std::cell::Cell::new(None),
    };
    let start = parser.skip_ws(0);
    let (value, end) = match parser.value(start) {
        Err(LoadError::Invalid) if !unique => {
            let (message, pos) = parser.error.get().unwrap_or(("Expecting value", start));
            return Err(LoadError::Decode(decode_message(&cps, message, pos)));
        }
        other => other?,
    };
    if parser.skip_ws(end) != cps.len() {
        return Err(if unique {
            LoadError::Invalid
        } else {
            LoadError::Decode(decode_message(&cps, "Extra data", parser.skip_ws(end)))
        });
    }
    Ok(value)
}

fn decode_message(text: &[u32], message: &str, pos: usize) -> String {
    let line = text[..pos].iter().filter(|&&c| c == 10).count() + 1;
    let last = text[..pos].iter().rposition(|&c| c == 10).map_or(0, |i| i + 1);
    format!("{message}: line {line} column {} (char {pos})", pos - last + 1)
}

impl<'a> Parser<'a> {
    fn fail(&self, message: &'static str, pos: usize) -> LoadError {
        self.error.set(Some((message, pos)));
        LoadError::Invalid
    }

    fn at(&self, idx: usize) -> Option<u32> {
        self.text.get(idx).copied()
    }

    fn skip_ws(&self, mut idx: usize) -> usize {
        while self.at(idx).is_some_and(is_ws) {
            idx += 1;
        }
        idx
    }

    fn literal(&self, idx: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(i, ch)| self.at(idx + i) == Some(ch as u32))
    }

    fn value(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        let c = self.at(idx).ok_or_else(|| self.fail("Expecting value", idx))?;
        match char::from_u32(c) {
            Some('"') => self.string(idx + 1).map(|(s, end)| (Json::Str(s), end)),
            Some('{') => self.nested(idx, Self::object),
            Some('[') => self.nested(idx, Self::array),
            Some('n') if self.literal(idx, "null") => Ok((Json::Null, idx + 4)),
            Some('t') if self.literal(idx, "true") => Ok((Json::Bool(true), idx + 4)),
            Some('f') if self.literal(idx, "false") => Ok((Json::Bool(false), idx + 5)),
            Some('N') if self.literal(idx, "NaN") => self.constant(f64::NAN, idx + 3),
            Some('I') if self.literal(idx, "Infinity") => self.constant(f64::INFINITY, idx + 8),
            Some('-') if self.literal(idx, "-Infinity") => self.constant(f64::NEG_INFINITY, idx + 9),
            _ => self.number(idx),
        }
    }

    fn constant(&self, value: f64, end: usize) -> Result<(Json, usize), LoadError> {
        if self.reject_constants {
            Err(LoadError::Invalid)
        } else {
            Ok((Json::Float(value), end))
        }
    }

    fn nested(&mut self, idx: usize, parse: Step<'a>) -> Result<(Json, usize), LoadError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(LoadError::Crash(
                "maximum recursion depth exceeded while decoding a JSON document".into(),
            ));
        }
        let result = parse(self, idx + 1);
        self.depth -= 1;
        result
    }

    fn number(&self, start: usize) -> Result<(Json, usize), LoadError> {
        let (idx, is_float) = self.scan_number(start)?;
        let numstr: String = self.text[start..idx]
            .iter()
            .map(|&c| char::from_u32(c).unwrap())
            .collect();
        if is_float {
            return Ok((Json::Float(numstr.parse().expect("JSON float grammar")), idx));
        }
        let digits = numstr.trim_start_matches('-').len();
        if digits > MAX_INT_DIGITS {
            return Err(LoadError::Crash(format!(
                "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
            )));
        }
        Ok((Json::Int(numstr.parse().expect("JSON integer grammar")), idx))
    }

    /// The scanner's NUMBER_RE: where the number ends and whether it is a float.
    fn scan_number(&self, start: usize) -> Result<(usize, bool), LoadError> {
        let digit = |idx: usize| self.at(idx).is_some_and(|c| (0x30..=0x39).contains(&c));
        let mut idx = start;
        if self.at(idx) == Some('-' as u32) {
            idx += 1;
        }
        match self.at(idx) {
            Some(c) if (0x31..=0x39).contains(&c) => {
                idx += 1;
                while digit(idx) {
                    idx += 1;
                }
            }
            Some(0x30) => idx += 1,
            _ => return Err(self.fail("Expecting value", idx)),
        }
        let mut is_float = false;
        if self.at(idx) == Some('.' as u32) && digit(idx + 1) {
            is_float = true;
            idx += 2;
            while digit(idx) {
                idx += 1;
            }
        }
        if matches!(self.at(idx), Some(0x65 | 0x45)) && idx + 1 < self.text.len() {
            let e_start = idx;
            idx += 1;
            if matches!(self.at(idx), Some(0x2B | 0x2D)) && idx + 1 < self.text.len() {
                idx += 1;
            }
            while digit(idx) {
                idx += 1;
            }
            if digit(idx - 1) {
                is_float = true;
            } else {
                idx = e_start;
            }
        }
        Ok((idx, is_float))
    }

    fn string(&self, begin: usize) -> Result<(PyStr, usize), LoadError> {
        let mut out = Vec::new();
        let mut idx = begin;
        loop {
            let c = self
                .at(idx)
                .ok_or_else(|| self.fail("Unterminated string starting at", begin - 1))?;
            idx += 1;
            match c {
                0x22 => return Ok((PyStr(out), idx)),
                0x5C => {}
                c if c <= 0x1F => return Err(self.fail("Invalid control character at", idx - 1)),
                c => {
                    out.push(c);
                    continue;
                }
            }
            let escape = self
                .at(idx)
                .ok_or_else(|| self.fail("Unterminated string starting at", begin - 1))?;
            let (unit, next) = if escape == 'u' as u32 {
                self.unicode_escape(idx)?
            } else {
                (
                    simple_escape(escape).map_err(|_| self.fail("Invalid \\escape", idx - 1))?,
                    idx + 1,
                )
            };
            out.push(unit);
            idx = next;
        }
    }

    /// `\uXXXX` with the `u` at `idx`, joining a following low surrogate escape.
    fn unicode_escape(&self, idx: usize) -> Result<(u32, usize), LoadError> {
        let len = self.text.len();
        // A complete escape may end at EOF; string() then reports the missing quote.
        let end = idx + 5;
        if end > len {
            return Err(self.fail("Invalid \\uXXXX escape", idx));
        }
        let mut unit = self
            .hex4(idx + 1)
            .map_err(|_| self.fail("Invalid \\uXXXX escape", idx))?;
        let mut next = end;
        if (0xD800..=0xDBFF).contains(&unit)
            && end + 6 < len
            && self.at(end) == Some(0x5C)
            && self.at(end + 1) == Some('u' as u32)
        {
            let low = self
                .hex4(end + 2)
                .map_err(|_| self.fail("Invalid \\uXXXX escape", end + 1))?;
            if (0xDC00..=0xDFFF).contains(&low) {
                unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                next = end + 6;
            }
        }
        Ok((unit, next))
    }

    fn hex4(&self, idx: usize) -> Result<u32, LoadError> {
        let mut value = 0;
        for i in 0..4 {
            let digit = self.at(idx + i).and_then(char::from_u32).and_then(|c| c.to_digit(16));
            value = value * 16 + digit.ok_or(LoadError::Invalid)?;
        }
        Ok(value)
    }

    fn array(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        let mut items = Vec::new();
        let mut idx = self.skip_ws(idx);
        if self.at(idx) == Some(']' as u32) {
            return Ok((Json::Array(items), idx + 1));
        }
        loop {
            let (item, next) = self.value(idx)?;
            items.push(item);
            idx = self.skip_ws(next);
            match self.at(idx).and_then(char::from_u32) {
                Some(']') => return Ok((Json::Array(items), idx + 1)),
                Some(',') => idx = self.skip_ws(idx + 1),
                _ => return Err(self.fail("Expecting ',' delimiter", idx)),
            }
        }
    }

    fn object(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        let mut pairs: Vec<(PyStr, Json)> = Vec::new();
        let mut idx = self.skip_ws(idx);
        if self.at(idx) != Some('}' as u32) {
            loop {
                if self.at(idx) != Some('"' as u32) {
                    return Err(self.fail("Expecting property name enclosed in double quotes", idx));
                }
                let (key, next) = self.string(idx + 1)?;
                idx = self.skip_ws(next);
                if self.at(idx) != Some(':' as u32) {
                    return Err(self.fail("Expecting ':' delimiter", idx));
                }
                idx = self.skip_ws(idx + 1);
                let (value, next) = self.value(idx)?;
                pairs.push((key, value));
                idx = self.skip_ws(next);
                match self.at(idx).and_then(char::from_u32) {
                    Some('}') => break,
                    Some(',') => idx = self.skip_ws(idx + 1),
                    _ => return Err(self.fail("Expecting ',' delimiter", idx)),
                }
            }
        }
        // The hook runs once the object is complete, before parsing continues.
        if self.unique {
            let mut seen = std::collections::HashSet::with_capacity(pairs.len());
            for (key, _) in &pairs {
                if !seen.insert(key) {
                    return Err(LoadError::DuplicateKey(key.clone()));
                }
            }
        } else {
            pairs = dedupe_pairs(pairs);
        }
        Ok((Json::Object(pairs), idx + 1))
    }
}

/// Keeps each key's first position and last value, matching Python `dict`.
fn dedupe_pairs(mut pairs: Vec<(PyStr, Json)>) -> Vec<(PyStr, Json)> {
    let mut positions = std::collections::HashMap::with_capacity(pairs.len());
    let mut updates = Vec::new();
    for (index, (key, _)) in pairs.iter().enumerate() {
        if let Some(&first) = positions.get(key) {
            updates.push((first, index));
        } else {
            positions.insert(key, index);
        }
    }
    if updates.is_empty() {
        return pairs;
    }
    drop(positions);
    let mut keep = vec![true; pairs.len()];
    for (first, later) in updates {
        let value = std::mem::replace(&mut pairs[later].1, Json::Null);
        pairs[first].1 = value;
        keep[later] = false;
    }
    let mut keep = keep.into_iter();
    pairs.retain(|_| keep.next() == Some(true));
    pairs
}

fn shortest_half_even(value: f64, digits: String, scale: i32) -> String {
    if (digits.as_bytes().last().unwrap() - b'0').is_multiple_of(2) {
        return digits;
    }
    // Resolve shortest-decimal ties with Python's even choice.
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (significand, binary_scale) = if exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), exponent - 1023 - 52)
    };
    let mut exact = BigInt::from(significand) * 2;
    let mut unit = BigInt::from(1);
    if binary_scale >= 0 {
        exact <<= binary_scale as usize;
    } else {
        unit <<= (-binary_scale) as usize;
    }
    if scale >= 0 {
        unit *= BigInt::from(10).pow(scale as u32);
    } else {
        exact *= BigInt::from(10).pow((-scale) as u32);
    }
    let coefficient = BigInt::parse_bytes(digits.as_bytes(), 10).unwrap();
    let centre = &coefficient * 2 * &unit;
    let candidate = if exact == &centre - &unit {
        (coefficient - 1u32).to_string()
    } else if exact == centre + unit {
        (coefficient + 1u32).to_string()
    } else {
        return digits;
    };
    if format!("{candidate}e{scale}").parse::<f64>().ok() == Some(value.abs()) {
        candidate
    } else {
        digits
    }
}

/// `float.__repr__`, the shortest round-tripping form in Python's layout.
pub fn float_repr(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let sci = format!("{value:e}");
    let (mantissa, exponent) = sci.split_once('e').expect("Rust {:e} has an exponent");
    let exponent: i32 = exponent.parse().expect("integer exponent");
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let scale = exponent - digits.len() as i32 + 1;
    let digits = shortest_half_even(value, digits, scale);
    let decpt = exponent + 1;
    let sign = if negative { "-" } else { "" };
    if !(-4 < decpt && decpt <= 16) {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        return format!("{sign}{first}{rest}e{exponent:+03}");
    }
    let n = digits.len() as i32;
    if decpt <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-decpt) as usize))
    } else if decpt >= n {
        format!("{sign}{digits}{}.0", "0".repeat((decpt - n) as usize))
    } else {
        let (int, frac) = digits.split_at(decpt as usize);
        format!("{sign}{int}.{frac}")
    }
}

fn write_str(out: &mut String, s: &PyStr) {
    out.push('"');
    for &cp in &s.0 {
        match cp {
            0x22 => out.push_str("\\\""),
            0x5C => out.push_str("\\\\"),
            0x0A => out.push_str("\\n"),
            0x0D => out.push_str("\\r"),
            0x09 => out.push_str("\\t"),
            0x08 => out.push_str("\\b"),
            0x0C => out.push_str("\\f"),
            0x20..=0x7E => out.push(char::from_u32(cp).unwrap()),
            0x10000.. => {
                let v = cp - 0x10000;
                out.push_str(&format!("\\u{:04x}\\u{:04x}", 0xD800 + (v >> 10), 0xDC00 + (v & 0x3FF)));
            }
            _ => out.push_str(&format!("\\u{cp:04x}")),
        }
    }
    out.push('"');
}

fn sorted_pairs(pairs: &[(PyStr, Json)]) -> Vec<&(PyStr, Json)> {
    let mut sorted: Vec<_> = pairs.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted
}

fn write_canonical(out: &mut String, value: &Json) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(i) => out.push_str(&i.to_string()),
        Json::Float(f) if f.is_nan() => out.push_str("NaN"),
        Json::Float(f) if f.is_infinite() => out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Json::Float(f) => out.push_str(&float_repr(*f)),
        Json::Str(s) => write_str(out, s),
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(out, item);
            }
            out.push(']');
        }
        Json::Object(pairs) => {
            out.push('{');
            for (i, (key, item)) in sorted_pairs(pairs).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_str(out, key);
                out.push(':');
                write_canonical(out, item);
            }
            out.push('}');
        }
    }
}

/// `json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)`.
pub fn canonical(value: &Json) -> String {
    let mut out = String::new();
    write_canonical(&mut out, value);
    out
}

/// `json.dumps(value, indent=2, sort_keys=True)`.
pub fn pretty(value: &Json) -> String {
    pretty_with(value, true)
}

pub fn pretty_ordered(value: &Json) -> String {
    pretty_with(value, false)
}

fn pretty_with(value: &Json, sort: bool) -> String {
    fn indent(out: &mut String, level: usize) {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', level * 2));
    }

    fn go(out: &mut String, value: &Json, level: usize, sort: bool) {
        match value {
            Json::Array(items) if items.is_empty() => out.push_str("[]"),
            Json::Object(pairs) if pairs.is_empty() => out.push_str("{}"),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    out.push_str(if i > 0 { "," } else { "" });
                    indent(out, level + 1);
                    go(out, item, level + 1, sort);
                }
                indent(out, level);
                out.push(']');
            }
            Json::Object(pairs) => {
                out.push('{');
                let pairs = if sort {
                    sorted_pairs(pairs)
                } else {
                    pairs.iter().collect()
                };
                for (i, (key, item)) in pairs.into_iter().enumerate() {
                    out.push_str(if i > 0 { "," } else { "" });
                    indent(out, level + 1);
                    write_str(out, key);
                    out.push_str(": ");
                    go(out, item, level + 1, sort);
                }
                indent(out, level);
                out.push('}');
            }
            scalar => write_canonical(out, scalar),
        }
    }
    let mut out = String::new();
    go(&mut out, value, 0, sort);
    out
}

/// Ordering for `max_results` style bounds on a parsed integer.
pub fn int_cmp(value: &BigInt, bound: i64) -> Ordering {
    value.to_i64().map_or_else(
        || {
            if value.sign() == num_bigint::Sign::Minus {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        },
        |v| v.cmp(&bound),
    )
}

#[cfg(test)]
mod tests {

    #[test]
    fn integer_bounds_preserve_precision_beyond_i64() {
        for (source, bound, expected) in [
            ("-9223372036854775809", i64::MIN, Ordering::Less),
            ("-9223372036854775808", i64::MIN, Ordering::Equal),
            ("9223372036854775807", i64::MAX, Ordering::Equal),
            ("9223372036854775808", i64::MAX, Ordering::Greater),
            ("-1", 0, Ordering::Less),
            ("0", 0, Ordering::Equal),
            ("1", 0, Ordering::Greater),
        ] {
            let value = loads(source).unwrap();
            assert_eq!(int_cmp(value.as_plain_int().unwrap(), bound), expected, "{source}");
        }
    }

    #[test]
    fn object_lookup_preserves_present_null_and_rejects_nonobjects() {
        for source in ["null", "false", "0", r#""text""#, "[]"] {
            let value = loads(source).unwrap();
            assert!(value.get("field").is_none(), "{source}");
        }
        let object = loads(r#"{"field":null}"#).unwrap();
        assert!(matches!(object.get("field"), Some(Json::Null)));
        assert!(object.get("missing").is_none());
    }

    #[test]
    fn equality_keeps_different_json_types_distinct() {
        for (left, right) in [
            ("1", r#""1""#),
            ("null", "false"),
            ("[]", "{}"),
            ("[1]", r#"["1"]"#),
            (r#"{"x":1}"#, r#"{"x":"1"}"#),
        ] {
            let left = loads(left).unwrap();
            let right = loads(right).unwrap();
            assert!(!py_eq(&left, &right, false));
            assert!(!py_eq(&right, &left, false));
        }
    }

    #[test]
    fn excessive_nesting_preserves_controlled_refusals_for_both_loaders() {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(|| {
                let accepted = format!("{}null{}", "[".repeat(500), "]".repeat(500));
                let excessive = format!("{}null{}", "[".repeat(10_001), "]".repeat(10_001));
                for load in [loads as fn(&str) -> Result<Json, LoadError>, loads_plain] {
                    assert!(load(&accepted).is_ok());
                    assert_eq!(
                        load(&excessive).unwrap_err(),
                        LoadError::Crash("maximum recursion depth exceeded while decoding a JSON document".into())
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    use super::*;

    #[test]
    fn float_repr_matches_python() {
        for (value, text) in [
            (1.0, "1.0"),
            (f64::from_bits(0x3e60_0000_0000_0000), "2.9802322387695312e-08"),
            (f64::from_bits(0xbe60_0000_0000_0000), "-2.9802322387695312e-08"),
            (f64::from_bits(0x3e70_0000_0000_0000), "5.960464477539063e-08"),
            (f64::from_bits(0xbe70_0000_0000_0000), "-5.960464477539063e-08"),
            (1e16, "1e+16"),
            (9999999999999998.0, "9999999999999998.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-5, "1.5e-05"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (-0.0, "-0.0"),
            (0.0, "0.0"),
            (0.1, "0.1"),
            (1e22, "1e+22"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ] {
            assert_eq!(float_repr(value), text);
        }
    }

    #[test]
    fn duplicate_keys_are_found_among_many_and_the_first_repeat_is_reported() {
        let members: Vec<String> = (0..200_000).map(|i| format!("\"k{i}\":0")).collect();
        let text = format!("{{{}}}", members.join(","));
        assert!(matches!(loads(&text), Ok(Json::Object(pairs)) if pairs.len() == 200_000));
        assert_eq!(
            loads(r#"{"a":1,"b":2,"b":3,"a":4}"#).unwrap_err(),
            LoadError::DuplicateKey(PyStr::from("b"))
        );
    }

    #[test]
    fn loads_follows_cpython() {
        assert!(loads("{\"a\": NaN}").is_ok());
        assert_eq!(loads("\u{feff}{}").unwrap_err(), LoadError::Invalid);
        assert_eq!(loads("{\"a\":1,}").unwrap_err(), LoadError::Invalid);
        assert_eq!(loads("[1,]").unwrap_err(), LoadError::Invalid);
        assert_eq!(loads("\"\u{1}\"").unwrap_err(), LoadError::Invalid);
        assert_eq!(
            loads("{\"a\":{\"b\":1,\"b\":2}, x}").unwrap_err(),
            LoadError::DuplicateKey(PyStr::from("b"))
        );
        assert_eq!(loads("{\"a\":1,\"a\":2, x}").unwrap_err(), LoadError::Invalid);
        let lone = loads("\"\\ud800x\"").unwrap();
        assert_eq!(lone.as_pystr().unwrap().0, vec![0xD800, 'x' as u32]);
        let pair = loads("\"\\ud83d\\ude00\"").unwrap();
        assert_eq!(pair.as_pystr().unwrap().0, vec![0x1F600]);
        assert!(matches!(
            loads(&format!("[{}]", "1".repeat(4301))),
            Err(LoadError::Crash(_))
        ));
        assert!(matches!(loads("1e5"), Ok(Json::Float(f)) if f == 100000.0));
        assert!(matches!(loads("1.5E+2"), Ok(Json::Float(_))));
        assert_eq!(loads("01").unwrap_err(), LoadError::Invalid);
        assert_eq!(loads("1.").unwrap_err(), LoadError::Invalid);
    }

    #[test]
    fn plain_map_diagnostics_preserve_cpython_positions() {
        for (text, expected) in [
            (
                "\u{feff}{}",
                "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)",
            ),
            ("{}\n null", "Extra data: line 2 column 2 (char 4)"),
            ("x", "Expecting value: line 1 column 1 (char 0)"),
            ("1e+x", "Extra data: line 1 column 2 (char 1)"),
            (r#"{"a":1 "b":2}"#, "Expecting ',' delimiter: line 1 column 8 (char 7)"),
            (
                r#""\u1234"#,
                "Unterminated string starting at: line 1 column 1 (char 0)",
            ),
            ("[1 2]", "Expecting ',' delimiter: line 1 column 4 (char 3)"),
            ("{\"a\" 1}", "Expecting ':' delimiter: line 1 column 6 (char 5)"),
            (
                "{1}",
                "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            ),
            ("\"a\\x\"", "Invalid \\escape: line 1 column 3 (char 2)"),
            ("\"\\u123\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            (r#""\u123"#, "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            (r#""\ud800\u12g4""#, "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            (r#""abc\"#, "Unterminated string starting at: line 1 column 1 (char 0)"),
            (
                "\"unterminated",
                "Unterminated string starting at: line 1 column 1 (char 0)",
            ),
            ("\"a\u{1}\"", "Invalid control character at: line 1 column 3 (char 2)"),
        ] {
            assert_eq!(loads_plain(text).unwrap_err(), LoadError::Decode(expected.into()));
            assert_eq!(loads(text).unwrap_err(), LoadError::Invalid);
        }
    }

    #[test]
    fn plain_maps_replace_duplicate_values_without_reordering_keys() {
        for text in [
            r#"{"a":1,"b":2,"a":3}"#,
            r#"{"a":1,"b":2,"\u0061":3}"#,
            r#"{"a":1,"b":2,"a":9,"\u0061":3}"#,
        ] {
            let value = loads_plain(text).unwrap();
            assert_eq!(pretty_ordered(&value), "{\n  \"a\": 3,\n  \"b\": 2\n}");
            assert_eq!(
                loads_record(text).unwrap_err(),
                LoadError::DuplicateKey(PyStr::from("a"))
            );
        }
        let mut members: Vec<String> = (0..20_000).map(|i| format!("\"k{i}\":{i}")).collect();
        let unique = format!("{{{}}}", members.join(","));
        assert!(matches!(loads_plain(&unique), Ok(Json::Object(pairs)) if pairs.len() == 20_000));
        members.push("\"k0\":99999".into());
        let with_dup = format!("{{{}}}", members.join(","));
        assert!(matches!(
            loads_plain(&with_dup),
            Ok(Json::Object(pairs))
                if pairs.len() == 20_000
                    && pairs[0].0.is("k0")
                    && pairs[0].1.as_plain_int() == Some(&BigInt::from(99_999))
        ));
    }

    #[test]
    fn canonical_json_preserves_escaped_control_characters() {
        let value = loads(r#""\"\\\/\b\t\n\f\r""#).unwrap();
        assert_eq!(value.as_pystr().unwrap().0, vec![0x22, 0x5c, 0x2f, 8, 9, 10, 12, 13]);
        assert_eq!(canonical(&value), r#""\"\\/\b\t\n\f\r""#);
    }

    #[test]
    fn numeric_arrays_round_trip_with_python_float_spelling() {
        let value = loads("[-12.50,0.0,Infinity,-Infinity,null]").unwrap();
        let expected = "[-12.5,0.0,Infinity,-Infinity,null]";
        assert_eq!(canonical(&value), expected);
        assert!(py_eq(&value, &loads(expected).unwrap(), false));
    }

    #[test]
    fn dumps_follows_cpython() {
        let value = loads("{\"b\":[1,2.5,\"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"],\"a\":{},\"c\":[]}").unwrap();
        assert_eq!(
            canonical(&value),
            "{\"a\":{},\"b\":[1,2.5,\"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"],\"c\":[]}"
        );
        assert_eq!(
            pretty(&value),
            "{\n  \"a\": {},\n  \"b\": [\n    1,\n    2.5,\n    \"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"\n  ],\n  \"c\": []\n}"
        );
    }

    #[test]
    fn equality_follows_python() {
        let nan = loads("[NaN]").unwrap();
        assert!(py_eq(&nan, &nan.clone(), false));
        assert!(!py_eq(&Json::Float(f64::NAN), &Json::Float(f64::NAN), false));
        assert!(py_eq(&loads("[1, true]").unwrap(), &loads("[1.0, 1]").unwrap(), false));
        assert!(!py_eq(
            &loads("9007199254740993").unwrap(),
            &Json::Float(9007199254740992.0),
            false
        ));
        assert!(py_eq(
            &loads("{\"a\":1,\"b\":2}").unwrap(),
            &loads("{\"b\":2,\"a\":1}").unwrap(),
            false
        ));
    }

    #[test]
    fn equally_short_float_spellings_use_the_even_upper_candidate() {
        let value = 1.0 + 3.0 * 2f64.powi(-17);
        let lower = "10000228881835937";
        assert_eq!(format!("{lower}e-16").parse::<f64>().unwrap(), value);
        assert_eq!(shortest_half_even(value, lower.to_owned(), -16), "10000228881835938");
        assert_eq!(float_repr(value), "1.0000228881835938");
    }

    #[test]
    fn float_repr_matches_cpython_corpus() {
        // CPython 3.15's repr for doubles chosen to exercise ties between two
        // equally short spellings: bits in hex, then the repr.
        assert_eq!(float_repr(1.0 + 2f64.powi(-17)), "1.0000076293945312");
        let wrong: Vec<String> = include_str!("../tests/data/float_repr.txt")
            .lines()
            .filter_map(|line| {
                let (bits, expected) = line.split_once(' ').expect("bits and repr");
                let actual = float_repr(f64::from_bits(u64::from_str_radix(bits, 16).unwrap()));
                (actual != expected).then(|| format!("{bits}: python {expected}, rust {actual}"))
            })
            .collect();
        let mismatch_count = wrong.len();
        let examples = &wrong[..mismatch_count.min(10)];
        assert!(examples.is_empty(), "{mismatch_count} wrong: {examples:?}");
    }
}
