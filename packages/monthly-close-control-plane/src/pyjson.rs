//! CPython's `json` module as the gateway uses it: `json.loads` with a
//! duplicate-key hook, `json.dumps(sort_keys=True)` in its canonical and
//! `indent=2` forms, and Python equality over the parsed values.
//!
//! Strings are code point sequences so a lone surrogate from a `\uD800`
//! escape survives parsing and re-serialisation, as it does in Python.

use num_bigint::BigInt;
use num_traits::FromPrimitive;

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

    /// The text with credential-shaped values replaced. Text holding a lone
    /// surrogate (half of an emoji cut at a UTF-16 boundary) has no UTF-8
    /// form, so it is redacted in its carried form and read back.
    pub fn redacted(&self) -> PyStr {
        PyStr::from_os_text(&crate::redact::credentials(&self.os_text()))
    }

    pub fn is(&self, text: &str) -> bool {
        self.0.iter().copied().eq(text.chars().map(|ch| ch as u32))
    }
}

pub fn encode_utf8(value: &PyStr) -> Result<String, String> {
    if let Some(text) = value.to_utf8() {
        return Ok(text);
    }
    let start = value
        .0
        .iter()
        .position(|&cp| (0xd800..=0xdfff).contains(&cp))
        .unwrap();
    let length = value.0[start..]
        .iter()
        .take_while(|&&cp| (0xd800..=0xdfff).contains(&cp))
        .count();
    if length == 1 {
        Err(format!(
            "'utf-8' codec can't encode character {} in position {start}: surrogates not allowed",
            crate::pytext::repr_code_points(&value.0[start..start + 1])
        ))
    } else {
        Err(format!(
            "'utf-8' codec can't encode characters in position {start}-{}: surrogates not allowed",
            start + length - 1
        ))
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
        self.get(key)
            .unwrap_or_else(|| panic!("key {key} checked present"))
    }

    pub fn set(&mut self, key: &str, value: Json) {
        let Json::Object(pairs) = self else {
            panic!("set requires an object");
        };
        if let Some((_, old)) = pairs.iter_mut().find(|(name, _)| name.is(key)) {
            *old = value;
        } else {
            pairs.push((PyStr::from(key), value));
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_pystr(&self) -> Option<&PyStr> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(PyStr, Json)]> {
        match self {
            Json::Object(pairs) => Some(pairs),
            _ => None,
        }
    }

    pub fn keys(&self) -> Option<Vec<&PyStr>> {
        self.as_object()
            .map(|pairs| pairs.iter().map(|(k, _)| k).collect())
    }

    /// `set(obj) == required` for a dict; false for anything else.
    pub fn has_exact_keys(&self, required: &[&str]) -> bool {
        self.as_object().is_some_and(|members| {
            members.len() == required.len()
                && required
                    .iter()
                    .all(|required| members.iter().any(|(key, _)| key.is(required)))
        })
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
        (Array(x), Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q, true))
        }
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

/// Why `json.loads` with the gateway's hook did not return a value.
#[derive(Debug, PartialEq)]
pub enum LoadError {
    /// `json.JSONDecodeError`.
    Invalid,
    /// The object_pairs_hook refused a key spelt twice.
    DuplicateKey(PyStr),
    /// An uncaught exception in CPython (integer digit limit, recursion), which exits 1.
    Crash(String),
}

const MAX_INT_DIGITS: usize = 4300;
// shortcut: recursive decoding stops at 1,000 containers; deeper inputs need an iterative decoder.
const MAX_DEPTH: usize = 1_000;

type Step<'a> = fn(&mut Parser<'a>, usize) -> Result<(Json, usize), LoadError>;

struct Parser<'a> {
    text: &'a [u32],
    depth: usize,
    diagnostic: std::cell::Cell<Option<(&'static str, usize)>>,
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
    loads_detailed(text).map_err(|(error, _)| error)
}

/// Keep Python's line/column diagnostics where a command exposes JSONDecodeError.
pub fn loads_detailed(text: &str) -> Result<Json, (LoadError, Option<String>)> {
    let cps: Vec<u32> = text.chars().map(|ch| ch as u32).collect();
    let mut parser = Parser {
        text: &cps,
        depth: 0,
        diagnostic: std::cell::Cell::new(None),
    };
    let result = (|| {
        if cps.first() == Some(&0xFEFF) {
            return Err(parser.invalid("Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
        }
        let start = parser.skip_ws(0);
        let (value, end) = parser.value(start)?;
        let end = parser.skip_ws(end);
        if end != cps.len() {
            return Err(parser.invalid("Extra data", end));
        }
        Ok(value)
    })();
    result.map_err(|error| {
        let diagnostic = parser.diagnostic.get().map(|(message, pos)| {
            let line = cps[..pos].iter().filter(|&&c| c == 10).count() + 1;
            let column = pos
                - cps[..pos]
                    .iter()
                    .rposition(|&c| c == 10)
                    .map_or(0, |p| p + 1)
                + 1;
            format!("{message}: line {line} column {column} (char {pos})")
        });
        (error, diagnostic)
    })
}

impl<'a> Parser<'a> {
    fn invalid(&self, message: &'static str, position: usize) -> LoadError {
        self.diagnostic.set(Some((message, position)));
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
        let c = self
            .at(idx)
            .ok_or_else(|| self.invalid("Expecting value", idx))?;
        match char::from_u32(c) {
            Some('"') => self.string(idx + 1).map(|(s, end)| (Json::Str(s), end)),
            Some('{') => self.nested(idx, Self::object),
            Some('[') => self.nested(idx, Self::array),
            Some('n') if self.literal(idx, "null") => Ok((Json::Null, idx + 4)),
            Some('t') if self.literal(idx, "true") => Ok((Json::Bool(true), idx + 4)),
            Some('f') if self.literal(idx, "false") => Ok((Json::Bool(false), idx + 5)),
            Some('N') if self.literal(idx, "NaN") => Ok((Json::Float(f64::NAN), idx + 3)),
            Some('I') if self.literal(idx, "Infinity") => Ok((Json::Float(f64::INFINITY), idx + 8)),
            Some('-') if self.literal(idx, "-Infinity") => {
                Ok((Json::Float(f64::NEG_INFINITY), idx + 9))
            }
            _ => self.number(idx),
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
            return Ok((
                Json::Float(numstr.parse().expect("JSON float grammar")),
                idx,
            ));
        }
        let digits = numstr.trim_start_matches('-').len();
        if digits > MAX_INT_DIGITS {
            return Err(LoadError::Crash(format!(
                "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: value has {digits} digits"
            )));
        }
        Ok((
            Json::Int(numstr.parse().expect("JSON integer grammar")),
            idx,
        ))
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
            _ => return Err(self.invalid("Expecting value", start)),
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
                .ok_or_else(|| self.invalid("Unterminated string starting at", begin - 1))?;
            idx += 1;
            match c {
                0x22 => return Ok((PyStr(out), idx)),
                0x5C => {}
                c if c <= 0x1F => return Err(self.invalid("Invalid control character at", idx - 1)),
                c => {
                    out.push(c);
                    continue;
                }
            }
            let escape = self
                .at(idx)
                .ok_or_else(|| self.invalid("Unterminated string starting at", begin - 1))?;
            let (unit, next) = if escape == 'u' as u32 {
                self.unicode_escape(idx)?
            } else {
                (
                    simple_escape(escape).map_err(|_| self.invalid("Invalid \\escape", idx - 1))?,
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
            return Err(self.invalid("Invalid \\uXXXX escape", idx));
        }
        let mut unit = self
            .hex4(idx + 1)
            .map_err(|_| self.invalid("Invalid \\uXXXX escape", idx))?;
        let mut next = end;
        if (0xD800..=0xDBFF).contains(&unit)
            && end + 6 < len
            && self.at(end) == Some(0x5C)
            && self.at(end + 1) == Some('u' as u32)
        {
            let low = self
                .hex4(end + 2)
                .map_err(|_| self.invalid("Invalid \\uXXXX escape", end + 1))?;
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
            let digit = self
                .at(idx + i)
                .and_then(char::from_u32)
                .and_then(|c| c.to_digit(16));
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
            let delimiter = idx;
            match self.at(idx).and_then(char::from_u32) {
                Some(']') => return Ok((Json::Array(items), idx + 1)),
                Some(',') => idx = self.skip_ws(idx + 1),
                _ => return Err(self.invalid("Expecting ',' delimiter", idx)),
            }
            if self.at(idx) == Some(']' as u32) {
                return Err(self.invalid("Illegal trailing comma before end of array", delimiter));
            }
        }
    }

    fn object(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        let mut pairs: Vec<(PyStr, Json)> = Vec::new();
        let mut idx = self.skip_ws(idx);
        if self.at(idx) != Some('}' as u32) {
            loop {
                if self.at(idx) != Some('"' as u32) {
                    return Err(
                        self.invalid("Expecting property name enclosed in double quotes", idx)
                    );
                }
                let (key, next) = self.string(idx + 1)?;
                idx = self.skip_ws(next);
                if self.at(idx) != Some(':' as u32) {
                    return Err(self.invalid("Expecting ':' delimiter", idx));
                }
                idx = self.skip_ws(idx + 1);
                let (value, next) = self.value(idx)?;
                pairs.push((key, value));
                idx = self.skip_ws(next);
                let delimiter = idx;
                match self.at(idx).and_then(char::from_u32) {
                    Some('}') => break,
                    Some(',') => idx = self.skip_ws(idx + 1),
                    _ => return Err(self.invalid("Expecting ',' delimiter", idx)),
                }
                if self.at(idx) == Some('}' as u32) {
                    return Err(
                        self.invalid("Illegal trailing comma before end of object", delimiter)
                    );
                }
            }
        }
        // The hook runs once the object is complete, before parsing continues.
        let mut seen = std::collections::HashSet::new();
        for (key, _) in &pairs {
            if !seen.insert(key) {
                return Err(LoadError::DuplicateKey(key.clone()));
            }
        }
        Ok((Json::Object(pairs), idx + 1))
    }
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
        let exp_sign = if exponent < 0 { '-' } else { '+' };
        return format!("{sign}{first}{rest}e{exp_sign}{:02}", exponent.abs());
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

pub fn repr(value: &Json) -> String {
    match value {
        Json::Null => "None".into(),
        Json::Bool(b) => if *b { "True" } else { "False" }.into(),
        Json::Int(n) => n.to_string(),
        Json::Float(n) if n.is_nan() => "nan".into(),
        Json::Float(n) if n.is_infinite() => {
            if n.is_sign_negative() { "-inf" } else { "inf" }.into()
        }
        Json::Float(n) => float_repr(*n),
        Json::Str(s) => crate::pytext::repr_code_points(&s.0),
        Json::Array(items) => format!(
            "[{}]",
            items.iter().map(repr).collect::<Vec<_>>().join(", ")
        ),
        Json::Object(pairs) => format!(
            "{{{}}}",
            pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", crate::pytext::repr_code_points(&k.0), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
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
                out.push_str(&format!(
                    "\\u{:04x}\\u{:04x}",
                    0xD800 + (v >> 10),
                    0xDC00 + (v & 0x3FF)
                ));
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
        Json::Float(f) if f.is_infinite() => {
            out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" })
        }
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

/// Canonical calculation evidence uses UTF-8 strings and refuses non-finite numbers.
#[expect(
    clippy::too_many_lines,
    reason = "encoder with its nested writer functions"
)]
pub fn canonical_utf8(value: &Json) -> Result<String, &'static str> {
    fn string(out: &mut String, text: &PyStr) -> Result<(), &'static str> {
        out.push('"');
        for &cp in &text.0 {
            match cp {
                8 => out.push_str("\\b"),
                9 => out.push_str("\\t"),
                10 => out.push_str("\\n"),
                12 => out.push_str("\\f"),
                13 => out.push_str("\\r"),
                0..=31 => out.push_str(&format!("\\u{cp:04x}")),
                34 => out.push_str("\\\""),
                92 => out.push_str("\\\\"),
                _ => out.push(char::from_u32(cp).ok_or("JSON string cannot be encoded as UTF-8")?),
            }
        }
        out.push('"');
        Ok(())
    }
    fn go(out: &mut String, value: &Json) -> Result<(), &'static str> {
        match value {
            Json::Str(text) => string(out, text)?,
            Json::Float(value) if !value.is_finite() => return Err("non-finite JSON number"),
            Json::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        out.push(',');
                    }
                    go(out, item)?;
                }
                out.push(']');
            }
            Json::Object(pairs) => {
                out.push('{');
                for (index, (key, item)) in sorted_pairs(pairs).into_iter().enumerate() {
                    if index != 0 {
                        out.push(',');
                    }
                    string(out, key)?;
                    out.push(':');
                    go(out, item)?;
                }
                out.push('}');
            }
            scalar => write_canonical(out, scalar),
        }
        Ok(())
    }
    let mut out = String::new();
    go(&mut out, value)?;
    Ok(out)
}

/// `json.dumps(value, sort_keys=sort_keys, ensure_ascii=True)`.
pub fn dumps(value: &Json, sort_keys: bool) -> String {
    fn go(out: &mut String, value: &Json, sort: bool) {
        match value {
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    go(out, item, sort);
                }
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
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_str(out, key);
                    out.push_str(": ");
                    go(out, item, sort);
                }
                out.push('}');
            }
            scalar => write_canonical(out, scalar),
        }
    }
    let mut out = String::new();
    go(&mut out, value, sort_keys);
    out
}

/// `json.dumps(value, indent=2, sort_keys=True)`.
pub fn pretty(value: &Json) -> String {
    pretty_points(value, true, true).to_utf8().unwrap()
}

/// `json.dumps(value, indent=2)` preserving insertion order and ASCII escapes.
pub fn pretty_ordered(value: &Json) -> String {
    pretty_points(value, false, true).to_utf8().unwrap()
}

/// The clearing and driver exports preserve insertion order and literal Unicode.
pub fn pretty_utf8(value: &Json) -> Result<String, String> {
    encode_utf8(&pretty_points(value, false, false))
}

#[expect(
    clippy::too_many_lines,
    reason = "printer with its nested writer functions"
)]
fn pretty_points(value: &Json, sort: bool, ascii: bool) -> PyStr {
    fn append(out: &mut Vec<u32>, text: &str) {
        out.extend(text.chars().map(u32::from));
    }
    fn indent(out: &mut Vec<u32>, level: usize) {
        out.push(u32::from('\n'));
        out.extend(std::iter::repeat_n(u32::from(' '), level * 2));
    }
    fn quoted(out: &mut Vec<u32>, text: &PyStr, ascii: bool) {
        if ascii {
            let mut raw = String::new();
            write_str(&mut raw, text);
            append(out, &raw);
            return;
        }
        out.push(34);
        for &cp in &text.0 {
            match cp {
                8 => append(out, "\\b"),
                9 => append(out, "\\t"),
                10 => append(out, "\\n"),
                12 => append(out, "\\f"),
                13 => append(out, "\\r"),
                34 => append(out, "\\\""),
                92 => append(out, "\\\\"),
                0..=31 => append(out, &format!("\\u{cp:04x}")),
                _ => out.push(cp),
            }
        }
        out.push(34);
    }
    fn go(out: &mut Vec<u32>, value: &Json, level: usize, sort: bool, ascii: bool) {
        match value {
            Json::Str(text) => quoted(out, text, ascii),
            Json::Array(items) if items.is_empty() => append(out, "[]"),
            Json::Object(pairs) if pairs.is_empty() => append(out, "{}"),
            Json::Array(items) => {
                out.push(91);
                for (i, item) in items.iter().enumerate() {
                    append(out, if i > 0 { "," } else { "" });
                    indent(out, level + 1);
                    go(out, item, level + 1, sort, ascii);
                }
                indent(out, level);
                out.push(93);
            }
            Json::Object(pairs) => {
                out.push(123);
                let pairs = if sort {
                    sorted_pairs(pairs)
                } else {
                    pairs.iter().collect()
                };
                for (i, (key, item)) in pairs.into_iter().enumerate() {
                    append(out, if i > 0 { "," } else { "" });
                    indent(out, level + 1);
                    quoted(out, key, ascii);
                    append(out, ": ");
                    go(out, item, level + 1, sort, ascii);
                }
                indent(out, level);
                out.push(125);
            }
            scalar => {
                let mut rendered = String::new();
                write_canonical(&mut rendered, scalar);
                append(out, &rendered);
            }
        }
    }
    let mut out = Vec::new();
    go(&mut out, value, 0, sort, ascii);
    PyStr(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn bounded_recursion_refuses_deep_documents_without_exhausting_the_stack() {
        std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                let deep = format!(
                    "{}null{}",
                    "[".repeat(super::MAX_DEPTH + 1),
                    "]".repeat(super::MAX_DEPTH + 1)
                );
                assert!(super::loads(&deep).is_err());
                let ordinary = format!("{}null{}", "[".repeat(500), "]".repeat(500));
                assert!(super::loads(&ordinary).is_ok());
            })
            .unwrap()
            .join()
            .unwrap();
    }
    use super::*;

    #[test]
    fn exact_keys_require_all_fields_of_an_object_in_any_order() {
        let required = ["first", "second"];
        assert!(
            loads(r#"{"second":null,"first":true}"#)
                .unwrap()
                .has_exact_keys(&required)
        );
        for text in [
            r#"["first","second"]"#,
            r#"{"first":true}"#,
            r#"{"first":true,"other":false}"#,
            r#"{"first":true,"second":null,"other":false}"#,
        ] {
            assert!(!loads(text).unwrap().has_exact_keys(&required), "{text}");
        }
    }

    #[test]
    fn float_repr_matches_python() {
        for (value, text) in [
            (1.0, "1.0"),
            (
                f64::from_bits(0x3e60_0000_0000_0000),
                "2.9802322387695312e-08",
            ),
            (
                f64::from_bits(0xbe60_0000_0000_0000),
                "-2.9802322387695312e-08",
            ),
            (
                f64::from_bits(0x3e70_0000_0000_0000),
                "5.960464477539063e-08",
            ),
            (
                f64::from_bits(0xbe70_0000_0000_0000),
                "-5.960464477539063e-08",
            ),
            (1e16, "1e+16"),
            (9999999999999998.0, "9999999999999998.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-5, "1.5e-05"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (-0.0, "-0.0"),
            (0.1, "0.1"),
            (1e22, "1e+22"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ] {
            assert_eq!(float_repr(value), text);
        }
    }

    #[test]
    fn parsed_float_representations_follow_python() {
        let value = loads("[NaN, Infinity, -Infinity, 1.25]").unwrap();
        assert_eq!(repr(&value), "[nan, inf, -inf, 1.25]");
    }

    #[test]
    fn object_representations_follow_python() {
        let value = loads(r#"{"a": [1, null], "b": {}}"#).unwrap();
        assert_eq!(repr(&value), "{'a': [1, None], 'b': {}}");
    }

    #[test]
    fn object_keys_preserve_order_and_reject_other_values() {
        let object = loads(r#"{"second":null,"first":false}"#).unwrap();
        assert_eq!(
            object.keys().unwrap(),
            vec![&PyStr::from("second"), &PyStr::from("first")]
        );
        assert!(Json::Null.keys().is_none());
        assert!(loads("[]").unwrap().keys().is_none());
    }

    #[test]
    #[should_panic(expected = "set requires an object")]
    fn setting_a_field_requires_an_object() {
        let mut value = Json::Null;
        value.set("field", Json::Null);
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
        assert_eq!(
            loads("{\"a\":1,\"a\":2, x}").unwrap_err(),
            LoadError::Invalid
        );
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
    fn malformed_documents_refuse_without_partial_values() {
        for text in [
            "1e+x",
            "[1 2]",
            r#"{"a" 1}"#,
            r#"{"a":1 "b":2}"#,
            r#""\x""#,
            r#""\u1234"#,
        ] {
            assert_eq!(loads(text).unwrap_err(), LoadError::Invalid, "{text:?}");
        }
    }

    #[test]
    fn unicode_escape_errors_distinguish_incomplete_digits_from_unclosed_strings() {
        for (text, diagnostic) in [
            (
                r#""\u123"#,
                "Invalid \\uXXXX escape: line 1 column 3 (char 2)",
            ),
            (
                r#""\u1234"#,
                "Unterminated string starting at: line 1 column 1 (char 0)",
            ),
        ] {
            assert_eq!(
                loads_detailed(text).unwrap_err(),
                (LoadError::Invalid, Some(diagnostic.into()))
            );
        }
    }

    #[test]
    #[should_panic(expected = "key absent checked present")]
    fn at_panics_for_a_key_the_caller_did_not_prove_present() {
        Json::Null.at("absent");
    }

    #[test]
    fn numeric_arrays_round_trip_with_python_float_spelling() {
        let value = loads("[-12.50,0.0,Infinity,-Infinity,null]").unwrap();
        let expected = "[-12.5,0.0,Infinity,-Infinity,null]";
        assert_eq!(canonical(&value), expected);
        assert!(py_eq(&value, &loads(expected).unwrap(), false));
    }

    #[test]
    fn canonical_json_preserves_escaped_control_characters() {
        let value = loads(r#""\"\\\/\b\t\n\f\r""#).unwrap();
        assert_eq!(
            value.as_pystr().unwrap().0,
            vec![0x22, 0x5c, 0x2f, 8, 9, 10, 12, 13]
        );
        assert_eq!(canonical(&value), r#""\"\\/\b\t\n\f\r""#);
    }

    #[test]
    fn dumps_sorts_only_when_requested_and_preserves_array_order() {
        let value = loads(r#"{"z":[2,1],"a":0}"#).unwrap();
        assert_eq!(dumps(&value, false), r#"{"z": [2, 1], "a": 0}"#);
        assert_eq!(dumps(&value, true), r#"{"a": 0, "z": [2, 1]}"#);
    }

    #[test]
    fn utf8_json_preserves_unicode_and_escapes_control_characters() {
        let value = loads(r#""é\"\\\/\b\t\n\f\r\u0001""#).unwrap();
        let expected = r#""é\"\\/\b\t\n\f\r\u0001""#;
        assert_eq!(canonical_utf8(&value).unwrap(), expected);
        assert_eq!(pretty_utf8(&value).unwrap(), expected);
        assert_eq!(canonical(&value), r#""\u00e9\"\\/\b\t\n\f\r\u0001""#);
    }

    #[test]
    fn utf8_exports_refuse_consecutive_lone_surrogates_at_their_positions() {
        let value = loads(r#""a\ud800\ud800z""#).unwrap();
        assert_eq!(
            encode_utf8(value.as_pystr().unwrap()).unwrap_err(),
            "'utf-8' codec can't encode characters in position 1-2: surrogates not allowed"
        );
        assert_eq!(
            pretty_utf8(&value).unwrap_err(),
            "'utf-8' codec can't encode characters in position 2-3: surrogates not allowed"
        );
        assert_eq!(
            canonical_utf8(&value).unwrap_err(),
            "JSON string cannot be encoded as UTF-8"
        );
    }

    #[test]
    fn dumps_follows_cpython() {
        let value =
            loads("{\"b\":[1,2.5,\"\\u00e9\\ud800\\ud83d\\ude00\\u007f\"],\"a\":{},\"c\":[]}")
                .unwrap();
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
        assert!(!py_eq(
            &Json::Float(f64::NAN),
            &Json::Float(f64::NAN),
            false
        ));
        assert!(py_eq(
            &loads("[1, true]").unwrap(),
            &loads("[1.0, 1]").unwrap(),
            false
        ));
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
        assert_eq!(
            shortest_half_even(value, lower.to_owned(), -16),
            "10000228881835938"
        );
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
