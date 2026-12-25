//! The subset of Python's `decimal` module the gateway uses.
//!
//! Parsing follows CPython's `Decimal(str)` (the C `_decimal` module): exact,
//! with surrounding Python whitespace, underscores and any Unicode decimal
//! digit accepted. Arithmetic ports CPython's reference `_pydecimal`
//! algorithms (`__add__`, `__mul__`, `__truediv__`, `quantize`, `_fix`,
//! `_rescale`) for a context of 28 digits, Emax 999999, Emin -999999 and
//! clamp 0. Close review uses 28 digits, reconciliation 40 and schedules 80.
//!
//! Finite coefficients of at most 38 digits live inline in a `u128` (`Repr::Small`),
//! avoiding heap allocations and `BigUint` round-trips for the common range.

use std::borrow::Cow;
use std::cmp::Ordering;

use num_bigint::BigUint;
use num_integer::Integer;
use num_traits::Zero;

use crate::pytext;

thread_local! {
    static PRECISION: std::cell::Cell<i128> = const { std::cell::Cell::new(28) };
}

fn precision() -> i128 {
    PRECISION.get()
}

fn etiny() -> i128 {
    EMIN - precision() + 1
}

fn etop() -> i128 {
    EMAX - precision() + 1
}

fn fast_prec() -> Option<i128> {
    let p = precision();
    (1..=28).contains(&p).then_some(p)
}

/// Isolate a command's arithmetic from callers and restore nested contexts.
pub fn with_precision<T>(digits: i128, action: impl FnOnce() -> T) -> T {
    assert!(matches!(digits, 28 | 40 | 80));
    struct Restore(i128);
    impl Drop for Restore {
        fn drop(&mut self) {
            PRECISION.set(self.0);
        }
    }
    let _restore = Restore(PRECISION.replace(digits));
    action()
}

const EMAX: i128 = 999_999;
const EMIN: i128 = -999_999;
const MAX_SMALL_DIGITS: usize = 38;
const BASE14: u128 = 100_000_000_000_000;

// Exact conversion runs under libmpdec's maximum context on 64-bit builds.
const MAX_EMAX: i128 = 999_999_999_999_999_999;
const MAX_PREC: i128 = 999_999_999_999_999_999;
const MAX_ETINY: i128 = -MAX_EMAX - (MAX_PREC - 1);

const POW10: [u128; 39] = {
    let mut table = [1u128; 39];
    let mut i = 1;
    while i < table.len() {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    HalfEven,
    HalfUp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Repr {
    /// Finite coefficient fitting in `u128`: `(value, digit_count)`. Zero is `(0, 1)`.
    Small(u128, u8),
    /// Finite coefficient with more than 38 digits: canonical ASCII without leading zeros.
    Big(String),
    Infinite,
    /// Payload digits without leading zeros and whether signalling.
    NaN(String, bool),
}

#[cfg(feature = "probe")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeArithmetic {
    Add,
    Subtract,
    Multiply,
    Divide,
}

/// A decimal value: `(-1)**negative * coefficient * 10**exp` for finite values.
#[derive(Clone, Debug)]
pub struct Decimal {
    negative: bool,
    exp: i128,
    repr: Repr,
}

/// A signal that CPython's default traps raise as an exception.
#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    InvalidOperation,
    Inexact,
}

/// Arithmetic result plus the `Inexact` flag, which the CSV loader traps.
pub struct Outcome {
    pub value: Decimal,
    pub inexact: bool,
}

fn digit_len_u128(v: u128) -> u8 {
    v.checked_ilog10().map_or(1, |e| e as u8 + 1)
}

fn write_u128_digits(mut v: u128, buf: &mut [u8; 39]) -> &str {
    if v == 0 {
        buf[38] = b'0';
        return std::str::from_utf8(&buf[38..]).expect("ASCII digits");
    }
    let mut i = buf.len();
    while v != 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    std::str::from_utf8(&buf[i..]).expect("ASCII digits")
}

fn big(digits: &str) -> BigUint {
    BigUint::parse_bytes(digits.as_bytes(), 10).expect("coefficient digits are ASCII")
}

fn ten_pow(n: usize) -> BigUint {
    num_traits::pow(BigUint::from(10u32), n)
}

fn finite_small(negative: bool, value: u128, exp: i128) -> Decimal {
    Decimal {
        negative,
        exp,
        repr: Repr::Small(value, digit_len_u128(value)),
    }
}

fn finite_big(negative: bool, digits: &str, exp: i128) -> Decimal {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return finite_small(negative, 0, exp);
    }
    if trimmed.len() <= MAX_SMALL_DIGITS {
        let value = trimmed
            .parse::<u128>()
            .expect("38 ASCII digits fit in u128");
        return Decimal {
            negative,
            exp,
            repr: Repr::Small(value, trimmed.len() as u8),
        };
    }
    Decimal {
        negative,
        exp,
        repr: Repr::Big(trimmed.to_string()),
    }
}

impl Decimal {
    pub fn zero() -> Decimal {
        finite_small(false, 0, 0)
    }

    fn coeff_len(&self) -> usize {
        match &self.repr {
            Repr::Small(_, len) => usize::from(*len),
            Repr::Big(s) => s.len(),
            Repr::Infinite | Repr::NaN(..) => 1,
        }
    }

    fn digits_cow(&self) -> Cow<'_, str> {
        match &self.repr {
            Repr::Small(v, _) => Cow::Owned(v.to_string()),
            Repr::Big(s) => Cow::Borrowed(s.as_str()),
            Repr::Infinite | Repr::NaN(..) => Cow::Borrowed("0"),
        }
    }

    /// `Decimal(text)` with CPython's exact string conversion.
    pub fn parse(text: &str) -> Result<Decimal, Signal> {
        let stripped = pytext::strip(text);
        if stripped.is_ascii() && !stripped.contains('_') {
            if stripped.as_bytes().contains(&0) {
                return Err(Signal::InvalidOperation);
            }
            return parse_ascii(stripped).ok_or(Signal::InvalidOperation);
        }
        let mut ascii = String::with_capacity(stripped.len());
        for ch in stripped.chars() {
            let cp = ch as u32;
            if ch == '_' {
                continue;
            }
            if cp > 0 && cp <= 127 {
                ascii.push(ch);
            } else if pytext::is_space(cp) {
                ascii.push(' ');
            } else if let Some(value) = pytext::decimal_value(cp) {
                ascii.push(char::from_digit(value, 10).expect("digit value below 10"));
            } else {
                return Err(Signal::InvalidOperation);
            }
        }
        parse_ascii(&ascii).ok_or(Signal::InvalidOperation)
    }

    pub fn is_finite(&self) -> bool {
        matches!(self.repr, Repr::Small(..) | Repr::Big(..))
    }

    pub fn is_zero(&self) -> bool {
        matches!(self.repr, Repr::Small(0, _))
    }

    pub fn exponent(&self) -> i128 {
        self.exp
    }

    /// Fixed-point formatting rounds independently of the arithmetic context.
    pub fn format_places(&self, places: i128) -> Option<String> {
        if !(0..=1 << 30).contains(&places) {
            return None;
        }
        if !self.is_finite() {
            return Some(self.to_sci_string());
        }
        let integral = if self.is_zero() {
            1
        } else {
            (self.adjusted() + 1).max(1)
        };
        // Apply the fixed-output memory ceiling before rescale allocates its padding.
        if integral + places + 2 > 1 << 30 {
            return None;
        }
        rescale(self, -places, Rounding::HalfEven).to_fixed_string()
    }

    /// Exact integer cents when finite, below `10^15` in magnitude and with at most two decimals.
    pub(crate) fn exact_cents(&self) -> Option<i128> {
        if self.is_zero() {
            return Some(0);
        }
        if self.adjusted() >= 15 {
            return None;
        }
        let (coeff, scale) = match &self.repr {
            Repr::Small(v, _) => {
                let mut v = *v;
                let mut trailing = 0i128;
                while v.is_multiple_of(10) {
                    v /= 10;
                    trailing += 1;
                }
                (i128::try_from(v).ok()?, 2 + self.exp + trailing)
            }
            Repr::Big(s) => {
                let trimmed = s.trim_end_matches('0');
                let scale = 2 + self.exp + (s.len() - trimmed.len()) as i128;
                if scale < 0 {
                    return None;
                }
                (trimmed.parse::<i128>().ok()?, scale)
            }
            Repr::Infinite | Repr::NaN(..) => return None,
        };
        if scale < 0 {
            return None;
        }
        let cents = coeff * 10i128.pow(scale as u32);
        Some(if self.negative { -cents } else { cents })
    }

    pub fn copy_abs(&self) -> Decimal {
        Decimal {
            negative: false,
            ..self.clone()
        }
    }

    pub fn adjusted(&self) -> i128 {
        self.exp + self.coeff_len() as i128 - 1
    }

    /// Whether arithmetic could overflow the context: a finite value needs one
    /// exponent of headroom below EMAX so that adding a bounded amount, which may
    /// carry into the next digit, still rounds within it.
    pub fn exceeds_context(&self) -> bool {
        self.adjusted() >= EMAX
    }

    fn negate(&self) -> Decimal {
        Decimal {
            negative: !self.negative,
            ..self.clone()
        }
    }

    pub fn add(&self, other: &Decimal) -> Outcome {
        add(self, other)
    }

    pub fn sub(&self, other: &Decimal) -> Outcome {
        add(self, &other.negate())
    }

    pub fn mul(&self, other: &Decimal) -> Decimal {
        self.mul_outcome(other).value
    }

    pub fn mul_outcome(&self, other: &Decimal) -> Outcome {
        let negative = self.negative ^ other.negative;
        let exp = self.exp + other.exp;
        if self.is_zero() || other.is_zero() {
            return fix_small(negative, 0, exp, Rounding::HalfEven);
        }
        if let (Repr::Small(av, al), Repr::Small(bv, bl)) = (&self.repr, &other.repr) {
            if usize::from(*al) + usize::from(*bl) <= MAX_SMALL_DIGITS {
                return fix_small(negative, av * bv, exp, Rounding::HalfEven);
            }
            if let Some(p) = fast_prec()
                && *al <= 28
                && *bl <= 28
            {
                let (limbs, total_len) = mul_base14(*av, *bv);
                return round_limbs4(negative, limbs, total_len, exp, p);
            }
        }
        let product = big(&self.digits_cow()) * big(&other.digits_cow());
        fix(
            finite_big(negative, &product.to_string(), exp),
            Rounding::HalfEven,
        )
    }

    #[cfg(feature = "probe")]
    pub(crate) fn probe_special_arithmetic(
        &self,
        other: &Decimal,
        operation: ProbeArithmetic,
    ) -> Option<Result<Decimal, &'static str>> {
        use ProbeArithmetic::{Add, Divide, Multiply, Subtract};

        if self.is_finite() && other.is_finite() {
            return None;
        }
        let invalid = Err("[<class 'decimal.InvalidOperation'>]");
        let operands = [self, other];
        if operands
            .iter()
            .any(|v| matches!(v.repr, Repr::NaN(_, true)))
        {
            return Some(invalid);
        }
        if let Some(nan) = operands
            .into_iter()
            .find(|v| matches!(v.repr, Repr::NaN(_, false)))
            && let Repr::NaN(payload, false) = &nan.repr
        {
            let start = payload.len().saturating_sub(precision() as usize);
            return Some(Ok(Decimal {
                negative: nan.negative,
                exp: nan.exp,
                repr: Repr::NaN(payload[start..].trim_start_matches('0').to_owned(), false),
            }));
        }
        let left_inf = matches!(self.repr, Repr::Infinite);
        let right_inf = matches!(other.repr, Repr::Infinite);
        let negative = self.negative ^ other.negative;
        let inf = |negative| Decimal {
            negative,
            exp: 0,
            repr: Repr::Infinite,
        };
        Some(match operation {
            Add | Subtract => {
                let right_negative = other.negative ^ (operation == Subtract);
                match (left_inf, right_inf) {
                    (true, true) if self.negative != right_negative => invalid,
                    (true, _) => Ok(inf(self.negative)),
                    _ => Ok(inf(right_negative)),
                }
            }
            Multiply if self.is_zero() || other.is_zero() => invalid,
            Multiply => Ok(inf(negative)),
            Divide if left_inf && right_inf => invalid,
            Divide if left_inf => Ok(inf(negative)),
            Divide => Ok(finite_small(negative, 0, etiny())),
        })
    }

    /// `self / other`; the caller guarantees a non-zero divisor.
    pub fn div(&self, other: &Decimal) -> Decimal {
        assert!(
            !other.is_zero(),
            "division by zero is guarded by the caller"
        );
        let negative = self.negative ^ other.negative;
        let ideal = self.exp - other.exp;
        if self.is_zero() {
            return fix_small(negative, 0, ideal, Rounding::HalfEven).value;
        }
        if let Some(outcome) = div_small(self, other, negative, ideal) {
            return outcome.value;
        }
        div_big(self, other, negative, ideal).value
    }

    /// `abs(self)` under the context, which also rounds.
    pub fn abs(&self) -> Decimal {
        fix(self.copy_abs(), Rounding::HalfEven).value
    }

    /// `self.quantize(Decimal(f"1E{exp}"), rounding=rounding)`.
    pub fn quantize(&self, exp: i128, rounding: Rounding) -> Result<Decimal, Signal> {
        if !(etiny()..=EMAX).contains(&exp) {
            return Err(Signal::InvalidOperation);
        }
        if self.is_zero() {
            return Ok(fix_small(self.negative, 0, exp, rounding).value);
        }
        if self.adjusted() > EMAX || self.adjusted() - exp + 1 > precision() {
            return Err(Signal::InvalidOperation);
        }
        let answer = rescale(self, exp, rounding);
        if answer.adjusted() > EMAX || answer.coeff_len() as i128 > precision() {
            return Err(Signal::InvalidOperation);
        }
        Ok(fix(answer, rounding).value)
    }

    /// `str(self)`, Python's to-sci-string with a capital `E`.
    pub fn to_sci_string(&self) -> String {
        let sign = if self.negative { "-" } else { "" };
        let mut buf = [0u8; 39];
        let digits = match &self.repr {
            Repr::Infinite => return format!("{sign}Infinity"),
            Repr::NaN(payload, signaling) => {
                let name = if *signaling { "sNaN" } else { "NaN" };
                return format!("{sign}{name}{payload}");
            }
            Repr::Small(v, _) => write_u128_digits(*v, &mut buf),
            Repr::Big(s) => s.as_str(),
        };
        let len = digits.len() as i128;
        let leftdigits = self.exp + len;
        let dotplace = if self.exp <= 0 && leftdigits > -6 {
            leftdigits
        } else {
            1
        };
        let (intpart, fracpart) = place_point(digits, dotplace, true);
        let exp = if leftdigits == dotplace {
            String::new()
        } else {
            format!("E{:+}", leftdigits - dotplace)
        };
        format!("{sign}{intpart}{fracpart}{exp}")
    }

    /// `format(self, "f")`, or `None` where CPython runs out of memory: a zero
    /// the gateway admits can carry an exponent near -10**18, whose fixed-point
    /// form has that many digits.
    pub fn to_fixed_string(&self) -> Option<String> {
        let sign = if self.negative { "-" } else { "" };
        let exponent = if self.is_zero() && self.exp > 0 {
            0
        } else {
            self.exp
        };
        let mut buf = [0u8; 39];
        let digits = match &self.repr {
            Repr::Small(v, _) => write_u128_digits(*v, &mut buf),
            Repr::Big(s) => s.as_str(),
            Repr::Infinite | Repr::NaN(..) => "0",
        };
        let len = digits.len() as i128;
        let dotplace = exponent + len;
        let length = len + dotplace.unsigned_abs() as i128;
        // shortcut: the cut-off where CPython raises MemoryError depends on the
        // machine; 1 GiB of digits is treated as out of memory here.
        // Set a measured memory budget if a legitimate input needs more digits.
        if length > 1 << 30 {
            return None;
        }
        let (intpart, fracpart) = place_point(digits, dotplace, false);
        Some(format!("{sign}{intpart}{fracpart}"))
    }

    pub fn cmp_value(&self, other: &Decimal) -> Ordering {
        debug_assert!(self.is_finite() && other.is_finite());
        self.order(other)
    }

    fn order(&self, other: &Decimal) -> Ordering {
        let (af, bf) = match (&self.repr, &other.repr) {
            (Repr::Small(av, al), Repr::Small(bv, bl)) => {
                (Finite::Small(*av, *al), Finite::Small(*bv, *bl))
            }
            (Repr::Small(av, al), Repr::Big(bs)) => (Finite::Small(*av, *al), Finite::Big(bs)),
            (Repr::Big(as_), Repr::Small(bv, bl)) => (Finite::Big(as_), Finite::Small(*bv, *bl)),
            (Repr::Big(as_), Repr::Big(bs)) => (Finite::Big(as_), Finite::Big(bs)),
            _ => {
                let rank = |d: &Decimal| match (&d.repr, d.negative) {
                    (Repr::Infinite, true) => -1,
                    (Repr::Infinite, false) => 1,
                    _ => 0,
                };
                return rank(self).cmp(&rank(other));
            }
        };
        let sign = |d: &Decimal| {
            if d.negative {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        };
        match (self.is_zero(), other.is_zero()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return sign(other).reverse(),
            (false, true) => return sign(self),
            _ => {}
        }
        if self.negative != other.negative {
            return if self.negative {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let magnitude = match self.adjusted().cmp(&other.adjusted()) {
            Ordering::Equal => compare_equal_adjusted(af, bf),
            ordering => ordering,
        };
        if self.negative {
            magnitude.reverse()
        } else {
            magnitude
        }
    }
}

#[derive(Clone, Copy)]
enum Finite<'a> {
    Small(u128, u8),
    Big(&'a str),
}

fn compare_equal_adjusted(a: Finite<'_>, b: Finite<'_>) -> Ordering {
    if let (Finite::Small(av, al), Finite::Small(bv, bl)) = (a, b) {
        return match al.cmp(&bl) {
            Ordering::Equal => av.cmp(&bv),
            Ordering::Less => (av * POW10[usize::from(bl - al)]).cmp(&bv),
            Ordering::Greater => av.cmp(&(bv * POW10[usize::from(al - bl)])),
        };
    }
    let (mut abuf, mut bbuf) = ([0u8; 39], [0u8; 39]);
    let abytes = match a {
        Finite::Small(v, _) => write_u128_digits(v, &mut abuf).as_bytes(),
        Finite::Big(s) => s.as_bytes(),
    };
    let bbytes = match b {
        Finite::Small(v, _) => write_u128_digits(v, &mut bbuf).as_bytes(),
        Finite::Big(s) => s.as_bytes(),
    };
    for i in 0..abytes.len().max(bbytes.len()) {
        let ac = abytes.get(i).copied().unwrap_or(b'0');
        let bc = bbytes.get(i).copied().unwrap_or(b'0');
        match ac.cmp(&bc) {
            Ordering::Equal => {}
            ordering => return ordering,
        }
    }
    Ordering::Equal
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Decimal) -> bool {
        self.cmp_value(other) == Ordering::Equal
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Decimal) -> Option<Ordering> {
        if matches!(self.repr, Repr::NaN(..)) || matches!(other.repr, Repr::NaN(..)) {
            return None;
        }
        Some(self.order(other))
    }
}

fn place_point(digits: &str, dotplace: i128, sci: bool) -> (String, String) {
    let len = digits.len() as i128;
    if dotplace <= 0 && (sci || dotplace < 0) {
        (
            "0".into(),
            format!(".{}{digits}", "0".repeat((-dotplace) as usize)),
        )
    } else if dotplace >= len {
        (
            format!("{digits}{}", "0".repeat((dotplace - len) as usize)),
            String::new(),
        )
    } else {
        let (int, frac) = digits.split_at(dotplace as usize);
        let int = if int.is_empty() { "0" } else { int };
        (int.to_string(), format!(".{frac}"))
    }
}

/// libmpdec's string grammar after CPython has stripped and converted the text.
fn parse_ascii(text: &str) -> Option<Decimal> {
    let (negative, body) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if let Some(special) = special_value(negative, &body.to_ascii_lowercase()) {
        return special;
    }
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (int, frac) = match mantissa.find('.') {
        Some(at) => (&mantissa[..at], &mantissa[at + 1..]),
        None => (mantissa, ""),
    };
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if int.len() + frac.len() == 0 || !all_digits(int) || !all_digits(frac) {
        return None;
    }
    let exp = match exponent {
        Some(exponent) => exponent_value(exponent)?,
        None => 0,
    } - frac.len() as i128;
    let value = parse_coeff(negative, int, frac, exp);
    // Exact conversion: any rounding or clamping under the maximum context is InvalidOperation.
    if value.is_zero() {
        if !(MAX_ETINY..=MAX_EMAX).contains(&value.exp) {
            return None;
        }
    } else if value.adjusted() > MAX_EMAX || value.exp < MAX_ETINY {
        return None;
    }
    Some(value)
}

fn parse_coeff(negative: bool, int: &str, frac: &str, exp: i128) -> Decimal {
    let int = int.trim_start_matches('0');
    let frac = if int.is_empty() {
        frac.trim_start_matches('0')
    } else {
        frac
    };
    let sig_len = int.len() + frac.len();
    if sig_len == 0 {
        return finite_small(negative, 0, exp);
    }
    if sig_len <= MAX_SMALL_DIGITS {
        let mut value = 0u128;
        for &b in int.as_bytes().iter().chain(frac.as_bytes()) {
            value = value * 10 + u128::from(b - b'0');
        }
        return Decimal {
            negative,
            exp,
            repr: Repr::Small(value, sig_len as u8),
        };
    }
    let mut digits = String::with_capacity(sig_len);
    digits.push_str(int);
    digits.push_str(frac);
    Decimal {
        negative,
        exp,
        repr: Repr::Big(digits),
    }
}

/// Infinity and the NaNs: `Some(None)` for a NaN with a malformed payload,
/// `None` when the text is not a special value at all.
fn special_value(negative: bool, lower: &str) -> Option<Option<Decimal>> {
    let special = |repr| Decimal {
        negative,
        exp: 0,
        repr,
    };
    if lower == "inf" || lower == "infinity" {
        return Some(Some(special(Repr::Infinite)));
    }
    [("snan", true), ("nan", false)]
        .into_iter()
        .find_map(|(prefix, signaling)| {
            let payload = lower.strip_prefix(prefix)?;
            Some(payload.bytes().all(|b| b.is_ascii_digit()).then(|| {
                special(Repr::NaN(
                    payload.trim_start_matches('0').to_owned(),
                    signaling,
                ))
            }))
        })
}

/// The exponent after `e`, saturated like libmpdec's strtoexp; anything this
/// large fails the bounds check that follows.
fn exponent_value(exponent: &str) -> Option<i128> {
    let (negative, digits) = match exponent.as_bytes().first()? {
        b'-' => (true, &exponent[1..]),
        b'+' => (false, &exponent[1..]),
        _ => (false, exponent),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let significant = digits.trim_start_matches('0');
    let value = if significant.len() > 25 {
        i128::MAX / 4
    } else {
        significant.parse::<i128>().unwrap_or(0)
    };
    Some(if negative { -value } else { value })
}

fn all_zeros(digits: &str, from: usize) -> bool {
    digits
        .as_bytes()
        .get(from..)
        .is_none_or(|rest| rest.iter().all(|&b| b == b'0'))
}

fn exact_half(digits: &str, at: usize) -> bool {
    digits.as_bytes().get(at) == Some(&b'5') && all_zeros(digits, at + 1)
}

/// `_pydecimal`'s rounding functions: 1 increments, -1 truncates inexactly, 0 is exact.
fn round_change(digits: &str, keep: usize, rounding: Rounding) -> i8 {
    let half_up = || {
        if matches!(digits.as_bytes().get(keep), Some(b'5'..=b'9')) {
            1
        } else if all_zeros(digits, keep) {
            0
        } else {
            -1
        }
    };
    match rounding {
        Rounding::HalfUp => half_up(),
        Rounding::HalfEven => {
            let even = keep == 0
                || matches!(
                    digits.as_bytes()[keep - 1],
                    b'0' | b'2' | b'4' | b'6' | b'8'
                );
            if exact_half(digits, keep) && even {
                -1
            } else {
                half_up()
            }
        }
    }
}

fn round_change_rem(q: u128, rem: u128, pow: u128, rounding: Rounding) -> i8 {
    if rem == 0 {
        return 0;
    }
    let half = pow / 2;
    let half_up = || if rem >= half { 1 } else { -1 };
    match rounding {
        Rounding::HalfUp => half_up(),
        Rounding::HalfEven => {
            if rem == half && q.is_multiple_of(2) {
                -1
            } else {
                half_up()
            }
        }
    }
}

fn rescale(value: &Decimal, exp: i128, rounding: Rounding) -> Decimal {
    if value.is_zero() {
        return finite_small(value.negative, 0, exp);
    }
    if let Repr::Small(v, len) = value.repr {
        if value.exp >= exp {
            let pad = value.exp - exp;
            if i128::from(len) + pad <= MAX_SMALL_DIGITS as i128 {
                let p = pad as usize;
                Decimal {
                    negative: value.negative,
                    exp,
                    repr: Repr::Small(v * POW10[p], len + p as u8),
                }
            } else {
                rescale_big_digits(value.negative, value.digits_cow(), value.exp, exp, rounding)
            }
        } else {
            let drop = exp - value.exp;
            let coeff = if drop > i128::from(len) {
                0
            } else {
                let pow = POW10[drop as usize];
                let q = v / pow;
                if round_change_rem(q, v % pow, pow, rounding) == 1 {
                    q + 1
                } else {
                    q
                }
            };
            finite_small(value.negative, coeff, exp)
        }
    } else {
        rescale_big_digits(value.negative, value.digits_cow(), value.exp, exp, rounding)
    }
}

fn rescale_big_digits(
    negative: bool,
    digits: Cow<'_, str>,
    from_exp: i128,
    exp: i128,
    rounding: Rounding,
) -> Decimal {
    if from_exp >= exp {
        let padding = (from_exp - exp) as usize;
        let mut padded = String::with_capacity(digits.len() + padding);
        padded.push_str(&digits);
        padded.extend(std::iter::repeat_n('0', padding));
        return finite_big(negative, &padded, exp);
    }
    let keep = digits.len() as i128 + from_exp - exp;
    if keep < 0 {
        return finite_small(negative, 0, exp);
    }
    let keep = keep as usize;
    let prefix = if keep == 0 { "0" } else { &digits[..keep] };
    let coeff = if round_change(&digits, keep, rounding) == 1 {
        (big(prefix) + 1u32).to_string()
    } else {
        prefix.to_string()
    };
    finite_big(negative, &coeff, exp)
}

/// `_pydecimal.Decimal._fix`: round to the context and clamp zero exponents.
fn fix(value: Decimal, rounding: Rounding) -> Outcome {
    match value.repr {
        Repr::Small(v, _) => fix_small(value.negative, v, value.exp, rounding),
        _ => fix_big(value, rounding),
    }
}

fn fix_small(negative: bool, value: u128, exp: i128, rounding: Rounding) -> Outcome {
    if value == 0 {
        return Outcome {
            value: finite_small(negative, 0, exp.clamp(etiny(), EMAX)),
            inexact: false,
        };
    }
    let len = digit_len_u128(value);
    let p = precision();
    let mut exp_min = i128::from(len) + exp - p;
    assert!(
        exp_min <= etop(),
        "overflow is unreachable for the bounded amounts the gateway accepts"
    );
    exp_min = exp_min.max(etiny());
    if exp >= exp_min {
        return Outcome {
            value: Decimal {
                negative,
                exp,
                repr: Repr::Small(value, len),
            },
            inexact: false,
        };
    }
    let drop = exp_min - exp;
    let (mut coeff, changed) = if drop > i128::from(len) {
        (0u128, -1)
    } else {
        let pow = POW10[drop as usize];
        let q = value / pow;
        (q, round_change_rem(q, value % pow, pow, rounding))
    };
    if changed > 0 {
        coeff += 1;
        if i128::from(digit_len_u128(coeff)) > p {
            coeff /= 10;
            exp_min += 1;
        }
    }
    assert!(
        exp_min <= etop(),
        "overflow is unreachable for the bounded amounts the gateway accepts"
    );
    Outcome {
        value: finite_small(negative, coeff, exp_min),
        inexact: changed != 0,
    }
}

fn fix_big(value: Decimal, rounding: Rounding) -> Outcome {
    let digits = value.digits_cow();
    let mut exp_min = digits.len() as i128 + value.exp - precision();
    assert!(
        exp_min <= etop(),
        "overflow is unreachable for the bounded amounts the gateway accepts"
    );
    exp_min = exp_min.max(etiny());
    if value.exp >= exp_min {
        return Outcome {
            value,
            inexact: false,
        };
    }
    let keep = digits.len() as i128 + value.exp - exp_min;
    let (source, keep) = if keep < 0 {
        ("1", 0usize)
    } else {
        (digits.as_ref(), keep as usize)
    };
    let changed = round_change(source, keep, rounding);
    let mut coeff = if keep == 0 {
        "0".to_string()
    } else {
        source[..keep].to_string()
    };
    if changed > 0 {
        coeff = (big(&coeff) + 1u32).to_string();
        if coeff.len() as i128 > precision() {
            coeff.pop();
            exp_min += 1;
        }
    }
    assert!(
        exp_min <= etop(),
        "overflow is unreachable for the bounded amounts the gateway accepts"
    );
    Outcome {
        value: finite_big(value.negative, &coeff, exp_min),
        inexact: changed != 0,
    }
}

fn add(a: &Decimal, b: &Decimal) -> Outcome {
    let exp = a.exp.min(b.exp);
    if a.is_zero() && b.is_zero() {
        return fix_small(a.negative && b.negative, 0, exp, Rounding::HalfEven);
    }
    if a.is_zero() {
        let exp = exp.max(b.exp - precision() - 1);
        return fix(rescale(b, exp, Rounding::HalfEven), Rounding::HalfEven);
    }
    if b.is_zero() {
        let exp = exp.max(a.exp - precision() - 1);
        return fix(rescale(a, exp, Rounding::HalfEven), Rounding::HalfEven);
    }
    if let Some(outcome) = add_small(a, b, exp) {
        return outcome;
    }
    add_big(a, b, exp)
}

fn add_small(a: &Decimal, b: &Decimal, exp: i128) -> Option<Outcome> {
    let (Repr::Small(av, al), Repr::Small(bv, bl)) = (&a.repr, &b.repr) else {
        return None;
    };
    let p = precision();
    let (tneg, mut tv, tl, texp, oneg, mut ov, mut ol, mut oexp) = if a.exp < b.exp {
        (b.negative, *bv, *bl, b.exp, a.negative, *av, *al, a.exp)
    } else {
        (a.negative, *av, *al, a.exp, b.negative, *bv, *bl, b.exp)
    };
    let floor = texp + (-1i128).min(i128::from(tl) - p - 2);
    if i128::from(ol) + oexp - 1 < floor {
        ov = 1;
        ol = 1;
        oexp = floor;
    }
    let max_exp = (texp + i128::from(tl)).max(oexp + i128::from(ol));
    if max_exp - oexp > (MAX_SMALL_DIGITS - 1) as i128 {
        return None;
    }
    tv *= POW10[(texp - oexp) as usize];
    let (neg, result) = if tneg != oneg {
        match tv.cmp(&ov) {
            Ordering::Equal => return Some(fix_small(false, 0, exp, Rounding::HalfEven)),
            Ordering::Less => (oneg, ov - tv),
            Ordering::Greater => (tneg, tv - ov),
        }
    } else {
        (tneg, tv + ov)
    };
    Some(fix_small(neg, result, oexp, Rounding::HalfEven))
}

fn add_big(a: &Decimal, b: &Decimal, exp: i128) -> Outcome {
    // _normalize: a tiny operand is replaced by 10**exp, which rounds identically.
    let (mut tmp, mut other) = if a.exp < b.exp {
        (b.clone(), a.clone())
    } else {
        (a.clone(), b.clone())
    };
    let floor = tmp.exp + (-1i128).min(tmp.coeff_len() as i128 - precision() - 2);
    if other.coeff_len() as i128 + other.exp - 1 < floor {
        other = finite_small(other.negative, 1, floor);
    }
    let tmp_int = big(&tmp.digits_cow()) * ten_pow((tmp.exp - other.exp) as usize);
    tmp.exp = other.exp;
    let other_int = big(&other.digits_cow());
    let (big_int, small_int, big_negative) = if tmp.negative != other.negative {
        match tmp_int.cmp(&other_int) {
            Ordering::Equal => return fix_small(false, 0, exp, Rounding::HalfEven),
            Ordering::Less => (other_int, tmp_int, other.negative),
            Ordering::Greater => (tmp_int, other_int, tmp.negative),
        }
    } else {
        (tmp_int, other_int, tmp.negative)
    };
    let result = if tmp.negative != other.negative {
        big_int - small_int
    } else {
        big_int + small_int
    };
    fix(
        finite_big(big_negative, &result.to_string(), tmp.exp),
        Rounding::HalfEven,
    )
}

/// Exact product of two `u128` values in base `10^14`, valid for operands `< 10^28`.
fn mul_base14(a: u128, b: u128) -> ([u128; 4], usize) {
    let (a_hi, a_lo) = (a / BASE14, a % BASE14);
    let (b_hi, b_lo) = (b / BASE14, b % BASE14);
    let p0 = a_lo * b_lo;
    let c0 = p0 % BASE14;
    let p1 = a_hi * b_lo + a_lo * b_hi + p0 / BASE14;
    let c1 = p1 % BASE14;
    let p2 = a_hi * b_hi + p1 / BASE14;
    let c2 = p2 % BASE14;
    let c3 = p2 / BASE14;
    let total_len = if c3 != 0 {
        42 + usize::from(digit_len_u128(c3))
    } else {
        28 + usize::from(digit_len_u128(c2))
    };
    ([c0, c1, c2, c3], total_len)
}

fn sticky_ord(sticky: bool) -> Ordering {
    if sticky {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

/// Drop `drop` (`1..=total_len`) decimal digits from base-`10^14` `limbs`, returning
/// `(quotient, cmp_half, inexact)`.
fn split_limbs4(limbs: [u128; 4], drop: usize) -> (u128, Ordering, bool) {
    let limb_idx = drop / 14;
    let rem_digits = drop % 14;
    if limb_idx == 4 {
        let sticky = (limbs[0] | limbs[1] | limbs[2]) != 0;
        let cmp_half = limbs[3].cmp(&(5 * POW10[13])).then(sticky_ord(sticky));
        return (0, cmp_half, sticky || limbs[3] != 0);
    }
    let pow = POW10[rem_digits];
    let (cmp_half, inexact) = if rem_digits == 0 {
        let sticky = limbs[..limb_idx - 1].iter().any(|&x| x != 0);
        let top = limbs[limb_idx - 1];
        (
            top.cmp(&(5 * POW10[13])).then(sticky_ord(sticky)),
            sticky || top != 0,
        )
    } else {
        let sticky = limbs[..limb_idx].iter().any(|&x| x != 0);
        let low = limbs[limb_idx] % pow;
        (
            low.cmp(&(5 * POW10[rem_digits - 1]))
                .then(sticky_ord(sticky)),
            sticky || low != 0,
        )
    };
    let mut q = 0u128;
    for i in (limb_idx..4).rev() {
        if i == limb_idx {
            q = q * (BASE14 / pow) + limbs[i] / pow;
        } else {
            q = q * BASE14 + limbs[i];
        }
    }
    (q, cmp_half, inexact)
}

fn round_limbs4(negative: bool, limbs: [u128; 4], total_len: usize, exp: i128, p: i128) -> Outcome {
    let mut exp_min = total_len as i128 + exp - p;
    assert!(
        exp_min <= etop(),
        "overflow is unreachable for the bounded amounts the gateway accepts"
    );
    exp_min = exp_min.max(etiny());
    let drop = exp_min - exp;
    if drop > total_len as i128 {
        return Outcome {
            value: finite_small(negative, 0, exp_min),
            inexact: true,
        };
    }
    let (mut q, cmp_half, inexact) = split_limbs4(limbs, drop as usize);
    if cmp_half == Ordering::Greater || (cmp_half == Ordering::Equal && !q.is_multiple_of(2)) {
        q += 1;
        if i128::from(digit_len_u128(q)) > p {
            q /= 10;
            exp_min += 1;
        }
    }
    assert!(
        exp_min <= etop(),
        "overflow is unreachable for the bounded amounts the gateway accepts"
    );
    Outcome {
        value: finite_small(negative, q, exp_min),
        inexact,
    }
}

/// Exact 128 x 128 -> 256-bit product `(hi, lo)`.
fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    const MASK: u128 = u64::MAX as u128;
    let (ah, al) = (a >> 64, a & MASK);
    let (bh, bl) = (b >> 64, b & MASK);
    let ll = al * bl;
    let lh = al * bh;
    let hl = ah * bl;
    let hh = ah * bh;
    let mid = (ll >> 64) + (lh & MASK) + (hl & MASK);
    let lo = (ll & MASK) | (mid << 64);
    let hi = hh + (lh >> 64) + (hl >> 64) + (mid >> 64);
    (hi, lo)
}

/// Exact `(q, r)` for `(hi * 2^128 + lo) / d`, requiring `hi < d`.
fn div_rem_u256_u128(mut hi: u128, mut lo: u128, d: u128) -> (u128, u128) {
    debug_assert!(hi < d);
    let mut q = 0u128;
    for _ in 0..128 {
        let carry = hi >> 127;
        hi = (hi << 1) | (lo >> 127);
        lo <<= 1;
        q <<= 1;
        if carry != 0 || hi >= d {
            hi = hi.wrapping_sub(d);
            q |= 1;
        }
    }
    (q, hi)
}

fn div_small(a: &Decimal, b: &Decimal, negative: bool, ideal: i128) -> Option<Outcome> {
    let (Some(p), Repr::Small(av, al), Repr::Small(bv, bl)) = (fast_prec(), &a.repr, &b.repr)
    else {
        return None;
    };
    let shift = i128::from(*bl) - i128::from(*al) + p + 1;
    let mut exp = ideal - shift;
    let (mut coeff, remainder) =
        if shift >= 0 && usize::from(*al) + shift as usize <= MAX_SMALL_DIGITS {
            let num = av * POW10[shift as usize];
            (num / bv, num % bv)
        } else if shift < 0 && usize::from(*bl) + (-shift) as usize <= MAX_SMALL_DIGITS {
            let den = bv * POW10[(-shift) as usize];
            (av / den, av % den)
        } else if shift >= 0 && *al <= 28 && *bl <= 28 {
            let s = shift as usize;
            let (hi, lo) = if s <= MAX_SMALL_DIGITS {
                mul_wide(*av, POW10[s])
            } else {
                mul_wide(av * POW10[s - MAX_SMALL_DIGITS], POW10[MAX_SMALL_DIGITS])
            };
            div_rem_u256_u128(hi, lo, *bv)
        } else {
            return None;
        };
    if remainder != 0 {
        if coeff.is_multiple_of(5) {
            coeff += 1;
        }
    } else {
        while exp < ideal && coeff.is_multiple_of(10) {
            coeff /= 10;
            exp += 1;
        }
    }
    Some(fix_small(negative, coeff, exp, Rounding::HalfEven))
}

fn div_big(a: &Decimal, b: &Decimal, negative: bool, ideal: i128) -> Outcome {
    let shift = b.coeff_len() as i128 - a.coeff_len() as i128 + precision() + 1;
    let mut exp = ideal - shift;
    let (mut coeff, remainder) = if shift >= 0 {
        (big(&a.digits_cow()) * ten_pow(shift as usize)).div_rem(&big(&b.digits_cow()))
    } else {
        big(&a.digits_cow()).div_rem(&(big(&b.digits_cow()) * ten_pow((-shift) as usize)))
    };
    if !remainder.is_zero() {
        if (&coeff % 5u32).is_zero() {
            coeff += 1u32;
        }
    } else {
        let ten = BigUint::from(10u32);
        while exp < ideal && (&coeff % &ten).is_zero() {
            coeff /= &ten;
            exp += 1;
        }
    }
    fix(
        finite_big(negative, &coeff.to_string(), exp),
        Rounding::HalfEven,
    )
}

impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_sci_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap()
    }

    #[cfg(feature = "probe")]
    #[test]
    fn quiet_nan_arithmetic_retains_only_the_precision_limited_payload() {
        let input = d(&format!("-NaN{}{}42", "9".repeat(4_096), "0".repeat(78)));
        let result = with_precision(80, || {
            input
                .probe_special_arithmetic(&d("2"), ProbeArithmetic::Multiply)
                .unwrap()
                .unwrap()
        });
        assert_eq!(result.to_sci_string(), "-NaN42");
    }

    #[cfg(feature = "probe")]
    #[test]
    fn probe_special_arithmetic_handles_infinities() {
        let run = |a: &str, b: &str, op| {
            d(a).probe_special_arithmetic(&d(b), op)
                .unwrap()
                .map(|v| v.to_sci_string())
        };
        assert_eq!(
            run("Infinity", "1", ProbeArithmetic::Add),
            Ok("Infinity".into())
        );
        assert_eq!(
            run("1", "Infinity", ProbeArithmetic::Add),
            Ok("Infinity".into())
        );
        assert!(run("Infinity", "-Infinity", ProbeArithmetic::Add).is_err());
        assert_eq!(
            run("Infinity", "-2", ProbeArithmetic::Multiply),
            Ok("-Infinity".into())
        );
        assert!(run("Infinity", "0", ProbeArithmetic::Multiply).is_err());
        assert!(run("Infinity", "Infinity", ProbeArithmetic::Divide).is_err());
        assert_eq!(
            run("Infinity", "2", ProbeArithmetic::Divide),
            Ok("Infinity".into())
        );
        assert_eq!(
            run("1", "Infinity", ProbeArithmetic::Divide),
            Ok("0E-1000026".into())
        );
    }

    #[test]
    fn remaining_fast_and_big_branches_match_cpython() {
        assert_eq!(d("0").mul(&d("5")).to_sci_string(), "0");
        assert_eq!(
            d("0")
                .quantize(-2, Rounding::HalfEven)
                .unwrap()
                .to_sci_string(),
            "0.00"
        );
        assert_eq!(d("1.23").cmp_value(&d("1.24")), Ordering::Less);
        assert!(d("NaN").partial_cmp(&d("1")).is_none());
        assert!(d("1").partial_cmp(&d("NaN")).is_none());
        assert_eq!(
            d(&format!("1.{}2", "0".repeat(40))).cmp_value(&d("1.0")),
            Ordering::Greater
        );
        assert_eq!(
            d("1.005")
                .quantize(-2, Rounding::HalfEven)
                .unwrap()
                .to_sci_string(),
            "1.00"
        );
        assert_eq!(
            d(&format!("9.{}", "9".repeat(27)))
                .mul(&d(&format!("1.{}5", "0".repeat(26))))
                .to_sci_string(),
            "10.00000000000000000000000005"
        );
        assert_eq!(
            rescale(&d(&"1".repeat(40)), 0, Rounding::HalfEven).to_sci_string(),
            "1".repeat(40)
        );
        assert_eq!(
            d(&"1".repeat(29)).mul(&d(&"1".repeat(29))).to_sci_string(),
            "1.234567901234567901234567901E+56"
        );
    }

    #[test]
    fn remaining_div_and_rescale_branches_match_cpython() {
        assert_eq!(
            round_limbs4(
                false,
                [0, 9 * POW10[13] + 5 * POW10[12], BASE14 - 1, POW10[13] - 1],
                55,
                0,
                28,
            )
            .value
            .to_sci_string(),
            "1.000000000000000000000000000E+55"
        );
        assert_eq!(
            d("12345678901234567890")
                .div(&d(&"9".repeat(28)))
                .to_sci_string(),
            "1.234567890123456789000000000E-9"
        );
        assert_eq!(
            d(&"1".repeat(29)).div(&d(&"1".repeat(29))).to_sci_string(),
            "1"
        );
        assert_eq!(
            d(&format!("1{}", "0".repeat(40)))
                .div(&d("1"))
                .to_sci_string(),
            "1.000000000000000000000000000E+40"
        );
        assert_eq!(
            rescale(&d("123"), -40, Rounding::HalfEven).to_sci_string(),
            format!("123.{}", "0".repeat(40))
        );
        assert_eq!(
            rescale_big_digits(
                false,
                Cow::Borrowed(&format!("{}9", "1".repeat(40))),
                -1,
                0,
                Rounding::HalfEven
            )
            .to_sci_string(),
            format!("{}2", "1".repeat(39))
        );
        assert_eq!(
            fix_small(false, 1, -1_000_028, Rounding::HalfEven)
                .value
                .to_sci_string(),
            "0E-1000026"
        );
        assert!(d("-Infinity") < d("0") && d("0") < d("Infinity"));
    }

    #[test]
    fn private_contexts_preserve_precision_and_restore_the_caller() {
        let fraction = || d("1").div(&d("3")).to_sci_string();
        assert_eq!(fraction(), format!("0.{}", "3".repeat(28)));
        with_precision(40, || {
            assert_eq!(fraction(), format!("0.{}", "3".repeat(40)));
            with_precision(80, || {
                assert_eq!(fraction(), format!("0.{}", "3".repeat(80)));
                let amount = d("1E+60").add(&d("1"));
                assert!(!amount.inexact);
                assert_eq!(
                    amount.value.to_fixed_string().unwrap(),
                    "1".to_owned() + &"0".repeat(59) + "1"
                );
            });
            assert_eq!(fraction(), format!("0.{}", "3".repeat(40)));
        });
        assert!(d("1E+60").add(&d("1")).inexact);
        let panicked = std::panic::catch_unwind(|| with_precision(80, || panic!("abort context")));
        assert!(panicked.is_err());
        assert_eq!(fraction(), format!("0.{}", "3".repeat(28)));
    }

    #[test]
    fn parses_like_cpython() {
        assert_eq!(d("1_000").to_sci_string(), "1000");
        assert_eq!(d("\u{1c}1.5\u{1f}").to_sci_string(), "1.5");
        assert_eq!(d("\u{663}\u{664}").to_sci_string(), "34");
        assert_eq!(d("1E+2").to_sci_string(), "1E+2");
        assert_eq!(d("-0.00").to_sci_string(), "-0.00");
        assert_eq!(d("+.5").to_sci_string(), "0.5");
        assert_eq!(d("1.").to_sci_string(), "1");
        assert_eq!(d(&"0".repeat(45)).to_sci_string(), "0");
        assert_eq!(d(&"9".repeat(40)).to_sci_string(), "9".repeat(40));
        assert!(!d("nan123").is_finite());
        assert!(!d("-Infinity").is_finite());
        assert_eq!(d("-sNaN0005").to_sci_string(), "-sNaN5");
        for bad in [
            "1 0",
            ".",
            "-",
            "1e",
            "infinit",
            "sNaNvalue",
            "1,5",
            "1\u{0}",
            "1_2\u{0}",
            "1e9223372036854775807",
            "0e99999999999999999999",
        ] {
            assert!(Decimal::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            d("1e999999999999999999").adjusted(),
            999_999_999_999_999_999
        );
    }

    #[test]
    fn arithmetic_matches_cpython_probes() {
        let z = d("0E+999999999999999999");
        assert_eq!(z.add(&z).value.to_sci_string(), "0E+999999");
        assert_eq!(z.add(&d("1.00")).value.to_sci_string(), "1.00");
        assert_eq!(d("1.00").add(&z).value.to_sci_string(), "1.00");
        let tiny = d("0E-999999999999999999");
        assert_eq!(tiny.add(&tiny).value.to_sci_string(), "0E-1000026");
        assert_eq!(
            d("0E-999999999").div(&d("100")).to_sci_string(),
            "0E-1000026"
        );
        assert_eq!(d("-0.00").sub(&d("0.00")).value.to_sci_string(), "-0.00");
        assert_eq!(d("-0").add(&d("-0")).value.to_sci_string(), "-0");
        assert_eq!(d("1.00").sub(&d("1.00")).value.to_sci_string(), "0.00");
        assert_eq!(d("10").div(&d("4")).to_sci_string(), "2.5");
        assert_eq!(
            d("1").div(&d("3")).to_sci_string(),
            "0.3333333333333333333333333333"
        );
        assert_eq!(d("100.00").div(&d("4")).to_sci_string(), "25.00");
        assert_eq!(d("1.00").div(&d("8")).to_sci_string(), "0.125");
        assert_eq!(d("12E+3").div(&d("4E-2")).to_sci_string(), "3E+5");
        let rounded = d("1E+18").sub(&d("1E-18"));
        assert_eq!(
            rounded.value.to_sci_string(),
            "1000000000000000000.000000000"
        );
        assert!(rounded.inexact);
        let carried = d("9999999999999999999999999999.5").add(&Decimal::zero());
        assert_eq!(
            carried.value.to_sci_string(),
            "1.000000000000000000000000000E+28"
        );
        let percent = d("2").div(&d("3")).mul(&d("100"));
        assert_eq!(
            percent
                .quantize(-4, Rounding::HalfUp)
                .unwrap()
                .to_sci_string(),
            "66.6667"
        );
        assert_eq!(
            d("1E+25").quantize(-4, Rounding::HalfUp),
            Err(Signal::InvalidOperation)
        );
    }

    #[test]
    fn fixed_format_matches_cpython() {
        let fixed = |text: &str| d(text).to_fixed_string().unwrap();
        assert_eq!(fixed("1E+3"), "1000");
        assert_eq!(fixed("-0.00"), "-0.00");
        assert_eq!(fixed("1.20E-5"), "0.0000120");
        assert_eq!(fixed("0E-3"), "0.000");
        assert_eq!(fixed("0E+3"), "0");
        assert_eq!(d("0E-999999999999").to_fixed_string(), None);
        assert_eq!(d("1E+999999999999999999").format_places(2), None);
        assert_eq!(
            d("-0E+999999999999999999").format_places(2),
            Some("-0.00".into())
        );
        assert_eq!(d("1.235").format_places(2), Some("1.24".into()));
        for (source, expected) in [
            ("NaN00123", "NaN123"),
            ("-sNaN05", "-sNaN5"),
            ("-Infinity", "-Infinity"),
        ] {
            assert_eq!(d(source).format_places(2).as_deref(), Some(expected));
        }
        assert_eq!(d("Infinity").to_fixed_string().as_deref(), Some("0"));
    }

    #[test]
    fn exact_cents_matches_bounded_two_decimal_values() {
        assert_eq!(d("0").exact_cents(), Some(0));
        assert_eq!(d("-0.00").exact_cents(), Some(0));
        assert_eq!(d("1.200").exact_cents(), Some(120));
        assert_eq!(d("-10.5").exact_cents(), Some(-1050));
        assert_eq!(
            d("999999999999999.9900").exact_cents(),
            Some(99_999_999_999_999_999)
        );
        assert_eq!(
            d(&format!("1{}E-40", "0".repeat(40))).exact_cents(),
            Some(100)
        );
        assert_eq!(d(&format!("1{}1E-40", "0".repeat(40))).exact_cents(), None);
        for bad in ["NaN", "Infinity", "1000000000000000", "0.001"] {
            assert_eq!(d(bad).exact_cents(), None, "{bad}");
        }
    }

    #[test]
    fn mul_div_fast_and_big_paths_preserve_inexact_flag() {
        let prod = d(&"9".repeat(28)).mul_outcome(&d(&"9".repeat(28)));
        assert!(prod.inexact);
        assert_eq!(
            prod.value.to_sci_string(),
            "9.999999999999999999999999998E+55"
        );
        let p19 = format!("1{}", "0".repeat(19));
        let exact_big = d(&p19).mul_outcome(&d(&p19));
        assert!(!exact_big.inexact);
        assert_eq!(
            exact_big.value.to_sci_string(),
            "1.000000000000000000000000000E+38"
        );
        assert_eq!(
            d(&format!("1{}E-1000083", "0".repeat(27)))
                .mul_outcome(&d(&format!("1{}", "0".repeat(27))))
                .value
                .to_sci_string(),
            "0E-1000026"
        );
        assert_eq!(
            d(&"9".repeat(40)).mul(&d("2")).to_sci_string(),
            "2.000000000000000000000000000E+40"
        );
        assert_eq!(
            d("1").div(&d(&"9".repeat(28))).to_sci_string(),
            "1.000000000000000000000000000E-28"
        );
        assert_eq!(
            d("10000")
                .div(&d("1234567890123456789012345678"))
                .to_sci_string(),
            "8.100000072900000663390006043E-24"
        );
        assert_eq!(
            d("1234567890123456789012345678901")
                .div(&d("1"))
                .to_sci_string(),
            "1.234567890123456789012345679E+30"
        );
        assert_eq!(
            d(&"4".repeat(40)).div(&d("2")).to_sci_string(),
            "2.222222222222222222222222222E+39"
        );
        assert_eq!(
            d("1").div(&d(&"3".repeat(40))).to_sci_string(),
            "3.000000000000000000000000000E-40"
        );
    }

    #[test]
    fn big_add_and_comparisons_match_cpython() {
        let z = |n: usize| "0".repeat(n);
        assert_eq!(
            d(&format!("1{}", z(39)))
                .add(&d(&format!("-1{}", z(39))))
                .value
                .to_sci_string(),
            "0"
        );
        assert_eq!(
            d(&format!("2{}", z(39)))
                .add(&d(&format!("-1{}", z(39))))
                .value
                .to_sci_string(),
            "1.000000000000000000000000000E+39"
        );
        assert_eq!(
            d(&format!("1{}", z(39)))
                .add(&d(&format!("-2{}", z(39))))
                .value
                .to_sci_string(),
            "-1.000000000000000000000000000E+39"
        );
        assert_eq!(
            d(&format!("1{}", z(39)))
                .add(&d("1E-50"))
                .value
                .to_sci_string(),
            "1.000000000000000000000000000E+39"
        );
        assert_eq!(
            d("1E-50")
                .add(&d(&format!("1{}", z(39))))
                .value
                .to_sci_string(),
            "1.000000000000000000000000000E+39"
        );
        assert_eq!(d("1234567.00"), d("1234567"));
        assert_eq!(d("1234567"), d("1234567.00"));
        assert!(d("1234567.01") > d("1234567"));
        let big_a = d(&format!("1.{}2", z(40)));
        assert_eq!(big_a, d(&format!("1.{}200", z(40))));
        assert!(big_a < d(&format!("1.{}3", z(40))));
        assert!(d("1.2") < d(&format!("1.2{}1", z(40))));
        assert_eq!(d("1").add(&d("-1")).value.to_sci_string(), "0");
        assert_eq!(d("10.00").add(&d("-2.5")).value.to_sci_string(), "7.50");
        assert_eq!(d("2.5").add(&d("-10.00")).value.to_sci_string(), "-7.50");
    }

    #[test]
    fn big_helpers_cover_edge_branches() {
        assert_eq!(finite_big(false, "0000", 0).to_sci_string(), "0");
        assert_eq!(finite_big(false, "00123", 0).to_sci_string(), "123");
        assert_eq!(d("Infinity").digits_cow().as_ref(), "0");
        assert_eq!(d("Infinity").coeff_len(), 1);
        assert_eq!(
            d("1").quantize(-1_000_027, Rounding::HalfEven),
            Err(Signal::InvalidOperation)
        );
        assert_eq!(
            d("9999999999999999999999999999.5").quantize(0, Rounding::HalfEven),
            Err(Signal::InvalidOperation)
        );
        assert_eq!(
            d("1.005")
                .quantize(-2, Rounding::HalfUp)
                .unwrap()
                .to_sci_string(),
            "1.01"
        );
        assert_eq!(
            d("1.004")
                .quantize(-2, Rounding::HalfUp)
                .unwrap()
                .to_sci_string(),
            "1.00"
        );
        assert_eq!(
            d("0.001")
                .quantize(0, Rounding::HalfEven)
                .unwrap()
                .to_sci_string(),
            "0"
        );
        assert_eq!(d("-1.25").abs().to_sci_string(), "1.25");
        assert_eq!(format!("{}", d("-1.25")), "-1.25");
        assert!(d("1E+999999").exceeds_context());
    }

    #[test]
    fn big_rescale_and_fix_cover_edge_branches() {
        let ones = "1".repeat(40);
        assert_eq!(
            rescale_big_digits(false, Cow::Borrowed(&ones), 0, 50, Rounding::HalfEven)
                .to_sci_string(),
            "0E+50"
        );
        assert_eq!(
            rescale_big_digits(false, Cow::Borrowed(&ones), 0, 2, Rounding::HalfEven)
                .to_sci_string(),
            format!("1.{}E+39", "1".repeat(37))
        );
        assert_eq!(
            rescale_big_digits(false, Cow::Borrowed(&ones), 0, -2, Rounding::HalfEven)
                .to_sci_string(),
            format!("{ones}.00")
        );
        assert_eq!(
            fix_big(finite_big(false, &ones, -1_000_080), Rounding::HalfEven)
                .value
                .to_sci_string(),
            "0E-1000026"
        );
        assert_eq!(
            fix_big(finite_big(false, &ones, 0), Rounding::HalfEven)
                .value
                .to_sci_string(),
            "1.111111111111111111111111111E+39"
        );
    }

    #[test]
    fn split_limbs4_matches_biguint_division() {
        for (limbs, drop) in [
            ([1u128, 5 * POW10[13], 0, 0], 1usize),
            ([1, 5 * POW10[13], 0, 0], 14),
            ([1, 5 * POW10[13], 0, 0], 15),
            ([1, 5 * POW10[13], 0, 5 * POW10[13]], 28),
            ([1, 5 * POW10[13], 0, 5 * POW10[13]], 29),
            ([1, 5 * POW10[13], 0, 5 * POW10[13]], 42),
            ([1, 5 * POW10[13], 0, 5 * POW10[13]], 56),
            ([0, 0, 0, 5 * POW10[13]], 56),
        ] {
            let (q, cmp, inexact) = split_limbs4(limbs, drop);
            let full = big(&format!(
                "{:014}{:014}{:014}{:014}",
                limbs[3], limbs[2], limbs[1], limbs[0]
            ));
            let pow = ten_pow(drop);
            let (eq, er) = full.div_rem(&pow);
            assert_eq!(q.to_string(), eq.to_string(), "q drop={drop}");
            assert_eq!(cmp, er.cmp(&(&pow / 2u32)), "cmp drop={drop}");
            assert_eq!(inexact, !er.is_zero(), "inexact drop={drop}");
        }
    }
}
