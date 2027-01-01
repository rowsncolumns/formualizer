use chrono::{Duration as ChronoDur, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use std::{
    fmt::{self, Display},
    hash::{Hash, Hasher},
};

use crate::ExcelError;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/* ───────────────────── Excel date-serial utilities ───────────────────
Excel 1900 system with the leap-year bug.

Serial 1  = 1900-01-01
Serial 59 = 1900-02-28
Serial 60 = 1900-02-29 (phantom day; does not exist)
Serial 61 = 1900-03-01

Time is stored as fractional days (no timezone).

Implementation notes:
- For date -> serial: compute days since base 1899-12-31. If date >= 1900-03-01, add 1.
- For serial -> date: if serial == 60, map to 1900-02-28. If serial > 60, subtract 1 day.
-------------------------------------------------------------------- */

pub fn datetime_to_serial(dt: &NaiveDateTime) -> f64 {
    let base = NaiveDate::from_ymd_opt(1899, 12, 31).unwrap();
    let mut days = (dt.date() - base).num_days();

    // Account for Excel's phantom 1900-02-29.
    if dt.date() >= NaiveDate::from_ymd_opt(1900, 3, 1).unwrap() {
        days += 1;
    }

    let secs_in_day = dt.time().num_seconds_from_midnight() as f64;
    days as f64 + secs_in_day / 86_400.0
}

pub fn serial_to_datetime(serial: f64) -> NaiveDateTime {
    let days = serial.trunc() as i64;
    let frac_secs = (serial.fract() * 86_400.0).round() as i64;

    // Excel base: serial 1 = 1900-01-01
    let base = NaiveDate::from_ymd_opt(1899, 12, 31).unwrap();

    // Handle phantom day explicitly.
    let offset_days = if days == 60 {
        59
    } else if days < 60 {
        days
    } else {
        days - 1
    };

    let date = base + ChronoDur::days(offset_days);
    let time =
        NaiveTime::from_num_seconds_from_midnight_opt((frac_secs.rem_euclid(86_400)) as u32, 0)
            .unwrap();
    date.and_time(time)
}

// Historical: EXCEL_EPOCH previously used 1899-12-30 in this crate. Keep all conversions going
// through the functions above, which are aligned with `formualizer-eval`'s Excel1900 mapping.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateSystem {
    Excel1900,
    Excel1904,
}

impl Display for DateSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DateSystem::Excel1900 => write!(f, "1900"),
            DateSystem::Excel1904 => write!(f, "1904"),
        }
    }
}

/// An **interpeter** LiteralValue. This is distinct
/// from the possible types that can be stored in a cell.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub enum LiteralValue {
    Int(i64),
    Number(f64),
    Text(String),
    Boolean(bool),
    Array(Vec<Vec<LiteralValue>>),   // For array results
    Date(chrono::NaiveDate),         // For date values
    DateTime(chrono::NaiveDateTime), // For date/time values
    Time(chrono::NaiveTime),         // For time values
    Duration(chrono::Duration),      // For durations
    Empty,                           // For empty cells/optional arguments
    Pending,                         // For pending values

    Error(ExcelError),
}

impl Hash for LiteralValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            LiteralValue::Int(i) => i.hash(state),
            LiteralValue::Number(n) => n.to_bits().hash(state),
            LiteralValue::Text(s) => s.hash(state),
            LiteralValue::Boolean(b) => b.hash(state),
            LiteralValue::Array(a) => a.hash(state),
            LiteralValue::Date(d) => d.hash(state),
            LiteralValue::DateTime(dt) => dt.hash(state),
            LiteralValue::Time(t) => t.hash(state),
            LiteralValue::Duration(d) => d.hash(state),
            LiteralValue::Empty => state.write_u8(0),
            LiteralValue::Pending => state.write_u8(1),
            LiteralValue::Error(e) => e.hash(state),
        }
    }
}

impl Eq for LiteralValue {}

impl Display for LiteralValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LiteralValue::Int(i) => write!(f, "{i}"),
            LiteralValue::Number(n) => write!(f, "{n}"),
            LiteralValue::Text(s) => write!(f, "{s}"),
            LiteralValue::Boolean(b) => write!(f, "{b}"),
            LiteralValue::Error(e) => write!(f, "{e}"),
            LiteralValue::Array(a) => write!(f, "{a:?}"),
            LiteralValue::Date(d) => write!(f, "{d}"),
            LiteralValue::DateTime(dt) => write!(f, "{dt}"),
            LiteralValue::Time(t) => write!(f, "{t}"),
            LiteralValue::Duration(d) => write!(f, "{d}"),
            LiteralValue::Empty => write!(f, ""),
            LiteralValue::Pending => write!(f, "Pending"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ValueError {
    ImplicitIntersection(String),
}

impl LiteralValue {
    /// Coerce
    pub fn coerce_to_single_value(&self) -> Result<LiteralValue, ValueError> {
        match self {
            LiteralValue::Array(arr) => {
                // Excel's implicit intersection or single LiteralValue coercion logic here
                // Simplest: take top-left or return #LiteralValue! if not 1x1
                if arr.len() == 1 && arr[0].len() == 1 {
                    Ok(arr[0][0].clone())
                } else if arr.is_empty() || arr[0].is_empty() {
                    Ok(LiteralValue::Empty) // Or maybe error?
                } else {
                    Err(ValueError::ImplicitIntersection(
                        "#LiteralValue! Implicit intersection failed".to_string(),
                    ))
                }
            }
            _ => Ok(self.clone()),
        }
    }

    pub fn as_serial_number(&self) -> Option<f64> {
        match self {
            LiteralValue::Date(d) => {
                let dt = d.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
                Some(datetime_to_serial(&dt))
            }
            LiteralValue::DateTime(dt) => Some(datetime_to_serial(dt)),
            LiteralValue::Time(t) => Some(t.num_seconds_from_midnight() as f64 / 86_400.0),
            LiteralValue::Duration(d) => Some(d.num_seconds() as f64 / 86_400.0),
            LiteralValue::Int(i) => Some(*i as f64),
            LiteralValue::Number(n) => Some(*n),
            LiteralValue::Boolean(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    /// Build the appropriate `LiteralValue` from an Excel serial number.
    /// (Useful when a function returns a date/time).
    pub fn from_serial_number(serial: f64) -> Self {
        let dt = serial_to_datetime(serial);
        if dt.time() == NaiveTime::from_hms_opt(0, 0, 0).unwrap() {
            LiteralValue::Date(dt.date())
        } else {
            LiteralValue::DateTime(dt)
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            LiteralValue::Boolean(b) => *b,
            LiteralValue::Int(i) => *i != 0,
            LiteralValue::Number(n) => *n != 0.0,
            LiteralValue::Text(s) => !s.is_empty(),
            LiteralValue::Array(arr) => !arr.is_empty(),
            LiteralValue::Date(_) => true,
            LiteralValue::DateTime(_) => true,
            LiteralValue::Time(_) => true,
            LiteralValue::Duration(_) => true,
            LiteralValue::Error(_) => false,
            LiteralValue::Empty => false,
            LiteralValue::Pending => false,
        }
    }
}

/// Excel's number → text conversion, as used by `&`, `LEN`, `TEXT`-family argument coercion and
/// every other place a number is read as text: at most 15 significant digits (so `1/3` is
/// `0.333333333333333`, not the 16–17 digits a shortest-round-trip `f64` print produces), trailing
/// zeros dropped, written out in full where that takes at most 20 characters, the sign aside
/// (`0.00001`, `1000000000000000`), and in scientific notation with a signed two-digit exponent
/// where it takes more (`1E-19`, `1.23456789012345E-06`, `1E+20`). Asked of Excel for Mac 16.118 in
/// 630 formulas, and of Excel for the web.
pub fn number_to_excel_text(n: f64) -> String {
    excel_text_within(n, 20)
}

/// A complex number as Excel's `COMPLEX` and `IM…` functions spell it: a part of 0 left out, a
/// coefficient of 1 left unwritten, and one more character than [`number_to_excel_text`] gives
/// before a part turns scientific.
pub fn complex_to_excel_text(real: f64, imaginary: f64, suffix: char) -> String {
    const WIDEST: usize = 21;
    let unit = if imaginary == 1.0 {
        suffix.to_string()
    } else if imaginary == -1.0 {
        format!("-{suffix}")
    } else {
        format!("{}{suffix}", excel_text_within(imaginary, WIDEST))
    };
    if imaginary == 0.0 {
        excel_text_within(real, WIDEST)
    } else if real == 0.0 {
        unit
    } else {
        let plus = if imaginary > 0.0 { "+" } else { "" };
        format!("{}{plus}{unit}", excel_text_within(real, WIDEST))
    }
}

/// `n` to 15 significant digits, in full in at most `widest` characters or else scientific.
fn excel_text_within(n: f64, widest: usize) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    if !n.is_finite() {
        return n.to_string();
    }
    // `{:.14e}` rounds to 15 significant digits on the exact decimal expansion and exposes the
    // decimal exponent of the *rounded* value (9.99999999999999999E14 → 1e15).
    let sci = format!("{n:.14e}");
    let (mantissa, exp) = sci
        .split_once('e')
        .expect("f64 `{:e}` always has an exponent");
    let exp: i32 = exp.parse().expect("f64 `{:e}` exponent is an integer");
    let (mantissa, exp) = round_tie_away_from_zero(n, mantissa, exp);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa.as_str()),
    };
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    // 1–15 significant digits, the first non-zero; the value is `d₁.d₂…dₖ × 10^exp`.
    let digits = mantissa.replace('.', "");
    let whole = exp.saturating_add(1);
    let length = if whole <= 0 {
        2 + whole.unsigned_abs() as usize + digits.len()
    } else if whole as usize >= digits.len() {
        whole as usize
    } else {
        digits.len() + 1
    };
    if length > widest {
        let direction = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{mantissa}E{direction}{:02}", exp.abs());
    }
    if whole <= 0 {
        format!(
            "{sign}0.{}{digits}",
            "0".repeat(whole.unsigned_abs() as usize)
        )
    } else if whole as usize >= digits.len() {
        format!("{sign}{digits:0<width$}", width = whole as usize)
    } else {
        let (int_part, frac_part) = digits.split_at(whole as usize);
        format!("{sign}{int_part}.{frac_part}")
    }
}

/// `{:.14e}` rounds the double's exact decimal expansion half-to-even, but Excel (like
/// JavaScript's `toExponential`) rounds an exact tie half *away from zero*:
/// `1234567890123445` spells "1234567890123450" and `123456789012344.5` spells
/// "123456789012345". Ties are only possible when the double is exactly the 16-digit value
/// `(10·M + 5) × 10^(exp-15)` below an even `M`, so that single case is detected exactly on
/// the binary representation and bumped to `M + 1`. Returns the (possibly adjusted)
/// 15-digit `d.dddddddddddddd` mantissa and decimal exponent.
fn round_tie_away_from_zero(n: f64, mantissa: &str, exp: i32) -> (String, i32) {
    let (negative, digits) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let m: u64 = digits
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("`{:.14e}` mantissa is 15 decimal digits");
    if m % 2 == 1 || !is_exact_decimal(n.abs(), 10 * u128::from(m) + 5, exp - 15) {
        return (mantissa.to_string(), exp);
    }
    let (m, exp) = if m + 1 == 1_000_000_000_000_000 {
        (100_000_000_000_000, exp + 1)
    } else {
        (m + 1, exp)
    };
    let sign = if negative { "-" } else { "" };
    (
        format!(
            "{sign}{}.{:014}",
            m / 100_000_000_000_000,
            m % 100_000_000_000_000
        ),
        exp,
    )
}

/// True when the finite, non-zero `abs` is *exactly* `mant × 10^k`, decided on the double's
/// binary decomposition `m × 2^e` (so no decimal rounding is involved). Magnitudes that do
/// not fit the u128 arithmetic cannot be ties and report `false`.
fn is_exact_decimal(abs: f64, mant: u128, k: i32) -> bool {
    let bits = abs.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (m, e) = if exp_bits == 0 {
        (u128::from(frac), -1074)
    } else {
        (u128::from(frac | (1u64 << 52)), exp_bits - 1075)
    };
    // m × 2^e == mant × 10^k  ⇔  lhs × 2^e == rhs with the power of ten folded into one side.
    let (lhs, rhs) = if k >= 0 {
        match 10u128
            .checked_pow(k as u32)
            .and_then(|p| p.checked_mul(mant))
        {
            Some(rhs) => (m, rhs),
            None => return false,
        }
    } else {
        match 10u128
            .checked_pow((-k) as u32)
            .and_then(|p| p.checked_mul(m))
        {
            Some(lhs) => (lhs, mant),
            None => return false,
        }
    };
    if e >= 0 {
        let s = e as u32;
        s < 128 && rhs.trailing_zeros() >= s && (rhs >> s) == lhs
    } else {
        let s = (-e) as u32;
        s < 128 && rhs.leading_zeros() >= s && (rhs << s) == lhs
    }
}

#[cfg(test)]
mod number_to_excel_text_tests {
    use super::{complex_to_excel_text, number_to_excel_text};

    #[test]
    fn rounds_to_fifteen_significant_digits() {
        assert_eq!(number_to_excel_text(1.0 / 3.0), "0.333333333333333");
        assert_eq!(number_to_excel_text(2.0 / 3.0), "0.666666666666667");
        assert_eq!(number_to_excel_text(0.1 + 0.2), "0.3");
        assert_eq!(number_to_excel_text(-1.0 / 3.0), "-0.333333333333333");
        assert_eq!(number_to_excel_text(1234.5), "1234.5");
        assert_eq!(number_to_excel_text(123456789012.0), "123456789012");
        assert_eq!(number_to_excel_text(100000000000000.0), "100000000000000");
        assert_eq!(number_to_excel_text(999999999999999.0), "999999999999999");
        assert_eq!(
            number_to_excel_text(1234567890.123456789),
            "1234567890.12346"
        );
    }

    #[test]
    fn integers_and_zero() {
        assert_eq!(number_to_excel_text(0.0), "0");
        assert_eq!(number_to_excel_text(-0.0), "0");
        assert_eq!(number_to_excel_text(42.0), "42");
        assert_eq!(number_to_excel_text(-7.0), "-7");
        assert_eq!(number_to_excel_text(0.0001), "0.0001");
        assert_eq!(number_to_excel_text(0.00012345), "0.00012345");
    }

    #[test]
    fn exact_ties_round_half_away_from_zero() {
        // 16-significant-digit doubles ending in 5: Excel and JS `toExponential(14)` round
        // the tie away from zero, `{:.14e}` alone would round to even.
        assert_eq!(number_to_excel_text(1234567890123445.0), "1234567890123450");
        assert_eq!(
            number_to_excel_text(-1234567890123445.0),
            "-1234567890123450"
        );
        assert_eq!(number_to_excel_text(123456789012344.5), "123456789012345");
        assert_eq!(number_to_excel_text(12345678901234.25), "12345678901234.3");
        assert_eq!(
            number_to_excel_text(12345678901234450.0),
            "12345678901234500"
        );
        // Ties that already round up to the even digit are unchanged.
        assert_eq!(number_to_excel_text(123456789012345.5), "123456789012346");
        // A 15-digit-or-shorter value has no tie to resolve.
        assert_eq!(number_to_excel_text(0.5), "0.5");
        assert_eq!(number_to_excel_text(2.5), "2.5");
        assert_eq!(number_to_excel_text(123456789012345.0), "123456789012345");
        // 0.1234567890123455 is not exactly representable (the double is
        // 0.12345678901234549695…), so the exact binary value decides: no tie, round down.
        assert_eq!(
            number_to_excel_text(0.1234567890123455),
            "0.123456789012345"
        );
        // Carry across the mantissa (9.99…95 → 1.00…0E+16).
        assert_eq!(
            number_to_excel_text(9999999999999995.0),
            "10000000000000000"
        );
    }

    #[test]
    fn in_full_up_to_twenty_characters() {
        for (n, text) in [
            (1e15, "1000000000000000"),
            (1234567890123456.0, "1234567890123460"),
            (123456789012345678.0, "123456789012346000"),
            (1e19, "10000000000000000000"),
            (1e20, "1E+20"),
            (-1.5e19, "-15000000000000000000"),
            (-1e20, "-1E+20"),
            (1e-5, "0.00001"),
            (0.000012345, "0.000012345"),
            (1e-18, "0.000000000000000001"),
            (1e-19, "1E-19"),
            (-1.5e-17, "-0.000000000000000015"),
            (1.5e-18, "1.5E-18"),
            (1.23456789012345e-5, "1.23456789012345E-05"),
            (1.23456789012345e-4, "0.000123456789012345"),
            (1.23456e-14, "1.23456E-14"),
            (1.5e100, "1.5E+100"),
            // Rounding to 15 digits can carry into the next decade
            (999999999999999.9, "1000000000000000"),
        ] {
            assert_eq!(number_to_excel_text(n), text);
        }
    }

    #[test]
    fn a_complex_number_has_one_character_more() {
        for (real, imaginary, text) in [
            (1e20, 1.0, "100000000000000000000+i"),
            (1e21, -1.0, "1E+21-i"),
            (1.0, 1e-19, "1+0.0000000000000000001i"),
            (0.0, -1e-20, "-1E-20i"),
            (-1.5e-18, 0.0, "-0.0000000000000000015"),
            (6.12323399573677e-17, 1.0, "6.12323399573677E-17+i"),
            (0.0, 0.0, "0"),
        ] {
            assert_eq!(complex_to_excel_text(real, imaginary, 'i'), text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excel_1900_serial_roundtrip_basic() {
        let base = NaiveDate::from_ymd_opt(1900, 1, 1).unwrap();
        let dt = base.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
        assert!((datetime_to_serial(&dt) - 1.0).abs() < 1e-12);
        assert_eq!(serial_to_datetime(1.0).date(), base);
    }

    #[test]
    fn excel_1900_phantom_day_behavior() {
        // Excel treats serial 60 as 1900-02-29. We map it to 1900-02-28.
        let d59 = serial_to_datetime(59.0).date();
        let d60 = serial_to_datetime(60.0).date();
        let d61 = serial_to_datetime(61.0).date();
        assert_eq!(d59, NaiveDate::from_ymd_opt(1900, 2, 28).unwrap());
        assert_eq!(d60, NaiveDate::from_ymd_opt(1900, 2, 28).unwrap());
        assert_eq!(d61, NaiveDate::from_ymd_opt(1900, 3, 1).unwrap());
    }

    #[test]
    fn excel_1900_modern_date_regression() {
        // Regression: Excel serial for 2023-03-01 should decode to 2023-03-01.
        let d = serial_to_datetime(44986.0).date();
        assert_eq!(d, NaiveDate::from_ymd_opt(2023, 3, 1).unwrap());
    }
}
