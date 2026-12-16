//! CPython's `json` module as the gateway uses it: `json.loads` with a
//! duplicate-key hook, `json.dumps(sort_keys=True)` in its canonical and
//! `indent=2` forms, and Python equality over the parsed values.
//!
//! Strings are code point sequences so a lone surrogate from a `\uD800`
//! escape survives parsing and re-serialisation, as it does in Python.

mod compare;
mod encode;
#[cfg(test)]
mod tests;

pub use compare::py_eq;
#[cfg(any(test, feature = "probe"))]
pub use encode::canonical;
pub use encode::{dumps, pretty};
use num_bigint::BigInt;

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

    #[cfg(any(test, feature = "probe"))]
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        match self {
            Json::Object(pairs) => pairs.iter_mut().find(|(k, _)| k.is(key)).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `obj[key]` for a key the caller has already proved present.
    pub fn at(&self, key: &str) -> &Json {
        self.get(key)
            .unwrap_or_else(|| panic!("key {key} checked present"))
    }

    pub fn as_pystr(&self) -> Option<&PyStr> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }

    #[cfg(any(test, feature = "probe"))]
    pub fn as_array_mut(&mut self) -> Option<&mut [Json]> {
        match self {
            Json::Array(items) => Some(items),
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
            .map(|pairs| pairs.iter().map(|(key, _)| key).collect())
    }

    /// `set(obj) == required` for a dict; false for anything else.
    pub fn has_exact_keys(&self, required: &[&str]) -> bool {
        self.as_object().is_some_and(|pairs| {
            pairs.len() == required.len()
                && required
                    .iter()
                    .all(|name| pairs.iter().any(|(key, _)| key.is(name)))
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
    text: &'a str,
    depth: usize,
}

/// A backslash escape other than `\u`.
fn simple_escape(escape: u8) -> Result<u32, LoadError> {
    let byte = match escape {
        b'"' | b'\\' | b'/' => escape,
        b'b' => 8,
        b'f' => 12,
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        _ => return Err(LoadError::Invalid),
    };
    Ok(u32::from(byte))
}

/// `json.loads(text, object_pairs_hook=<refuse duplicates>)`.
pub fn loads(text: &str) -> Result<Json, LoadError> {
    let mut parser = Parser { text, depth: 0 };
    let start = parser.skip_ws(0);
    let (value, end) = parser.value(start)?;
    if parser.skip_ws(end) != text.len() {
        return Err(LoadError::Invalid);
    }
    Ok(value)
}

impl<'a> Parser<'a> {
    fn at(&self, idx: usize) -> Option<u8> {
        self.text.as_bytes().get(idx).copied()
    }

    fn skip_ws(&self, mut idx: usize) -> usize {
        while matches!(self.at(idx), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            idx += 1;
        }
        idx
    }

    fn literal(&self, idx: usize, word: &str, value: Json) -> Result<(Json, usize), LoadError> {
        let end = idx + word.len();
        if self.text.get(idx..end) == Some(word) {
            Ok((value, end))
        } else {
            Err(LoadError::Invalid)
        }
    }

    fn value(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        match self.at(idx).ok_or(LoadError::Invalid)? {
            b'"' => self.string(idx + 1).map(|(s, end)| (Json::Str(s), end)),
            b'{' => self.nested(idx, Self::object),
            b'[' => self.nested(idx, Self::array),
            b'n' => self.literal(idx, "null", Json::Null),
            b't' => self.literal(idx, "true", Json::Bool(true)),
            b'f' => self.literal(idx, "false", Json::Bool(false)),
            b'N' => self.literal(idx, "NaN", Json::Float(f64::NAN)),
            b'I' => self.literal(idx, "Infinity", Json::Float(f64::INFINITY)),
            b'-' if self.at(idx + 1) == Some(b'I') => {
                self.literal(idx, "-Infinity", Json::Float(f64::NEG_INFINITY))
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
        let numstr = &self.text[start..idx];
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
        let digit = |idx: usize| self.at(idx).is_some_and(|c| c.is_ascii_digit());
        let mut idx = start;
        if self.at(idx) == Some(b'-') {
            idx += 1;
        }
        match self.at(idx) {
            Some(b'1'..=b'9') => {
                idx += 1;
                while digit(idx) {
                    idx += 1;
                }
            }
            Some(b'0') => idx += 1,
            _ => return Err(LoadError::Invalid),
        }
        let mut is_float = false;
        if self.at(idx) == Some(b'.') && digit(idx + 1) {
            is_float = true;
            idx += 2;
            while digit(idx) {
                idx += 1;
            }
        }
        if matches!(self.at(idx), Some(b'e' | b'E')) && idx + 1 < self.text.len() {
            let e_start = idx;
            idx += 1;
            if matches!(self.at(idx), Some(b'+' | b'-')) && idx + 1 < self.text.len() {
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

    fn string(&self, mut start: usize) -> Result<(PyStr, usize), LoadError> {
        let mut out = Vec::new();
        loop {
            // Every delimiter is ASCII, so it also ends a complete UTF-8 span.
            let offset = self.text.as_bytes()[start..]
                .iter()
                .position(|&b| matches!(b, b'"' | b'\\' | 0..=0x1f))
                .ok_or(LoadError::Invalid)?;
            let end = start + offset;
            let plain = &self.text[start..end];
            if plain.is_ascii() {
                out.extend(plain.bytes().map(u32::from));
            } else {
                out.extend(plain.chars().map(u32::from));
            }
            match self.text.as_bytes()[end] {
                b'"' => return Ok((PyStr(out), end + 1)),
                b'\\' => {
                    let escape = self.at(end + 1).ok_or(LoadError::Invalid)?;
                    let (unit, next) = if escape == b'u' {
                        self.unicode_escape(end + 1)?
                    } else {
                        (simple_escape(escape)?, end + 2)
                    };
                    out.push(unit);
                    start = next;
                }
                _ => return Err(LoadError::Invalid),
            }
        }
    }

    /// `\uXXXX` with the `u` at `idx`, joining a following low surrogate escape.
    fn unicode_escape(&self, idx: usize) -> Result<(u32, usize), LoadError> {
        let len = self.text.len();
        // CPython requires a character after the 4 hex digits.
        let end = idx + 5;
        if end >= len {
            return Err(LoadError::Invalid);
        }
        let mut unit = self.hex4(idx + 1)?;
        let mut next = end;
        if (0xD800..=0xDBFF).contains(&unit)
            && end + 6 < len
            && self.text.as_bytes()[end..].starts_with(b"\\u")
        {
            let low = self.hex4(end + 2)?;
            if (0xDC00..=0xDFFF).contains(&low) {
                unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                next = end + 6;
            }
        }
        Ok((unit, next))
    }

    fn hex4(&self, idx: usize) -> Result<u32, LoadError> {
        let mut value = 0;
        for &byte in &self.text.as_bytes()[idx..idx + 4] {
            let digit = char::from(byte).to_digit(16).ok_or(LoadError::Invalid)?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn array(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        let mut items = Vec::new();
        let mut idx = self.skip_ws(idx);
        if self.at(idx) == Some(b']') {
            return Ok((Json::Array(items), idx + 1));
        }
        loop {
            let (item, next) = self.value(idx)?;
            items.push(item);
            idx = self.skip_ws(next);
            match self.at(idx) {
                Some(b']') => return Ok((Json::Array(items), idx + 1)),
                Some(b',') => idx = self.skip_ws(idx + 1),
                _ => return Err(LoadError::Invalid),
            }
            if self.at(idx) == Some(b']') {
                return Err(LoadError::Invalid);
            }
        }
    }

    fn object(&mut self, idx: usize) -> Result<(Json, usize), LoadError> {
        let mut pairs: Vec<(PyStr, Json)> = Vec::new();
        let mut idx = self.skip_ws(idx);
        if self.at(idx) != Some(b'}') {
            loop {
                if self.at(idx) != Some(b'"') {
                    return Err(LoadError::Invalid);
                }
                let (key, next) = self.string(idx + 1)?;
                idx = self.skip_ws(next);
                if self.at(idx) != Some(b':') {
                    return Err(LoadError::Invalid);
                }
                idx = self.skip_ws(idx + 1);
                let (value, next) = self.value(idx)?;
                pairs.push((key, value));
                idx = self.skip_ws(next);
                match self.at(idx) {
                    Some(b'}') => break,
                    Some(b',') => idx = self.skip_ws(idx + 1),
                    _ => return Err(LoadError::Invalid),
                }
                if self.at(idx) == Some(b'}') {
                    return Err(LoadError::Invalid);
                }
            }
        }
        // The hook runs once the object is complete, before parsing continues.
        let mut seen = std::collections::HashSet::with_capacity(pairs.len());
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
