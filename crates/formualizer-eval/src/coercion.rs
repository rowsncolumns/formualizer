use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};

/// Centralized coercion and error policy utilities (Milestone 7).
/// These functions implement invariant, Excel-compatible coercions and
/// numeric sanitization. They should be used by the interpreter, builtins,
/// and evaluation pipelines (map/fold/window) instead of ad-hoc parsing.
/// Strict numeric coercion.
/// - Accepts Number/Int/Boolean/Empty/Date-like serial-bearing variants
/// - Rejects Text (returns #VALUE!)
pub fn to_number_strict(value: &LiteralValue) -> Result<f64, ExcelError> {
    match value {
        LiteralValue::Number(n) => Ok(*n),
        LiteralValue::Int(i) => Ok(*i as f64),
        LiteralValue::Boolean(b) => Ok(if *b { 1.0 } else { 0.0 }),
        LiteralValue::Empty => Ok(0.0),
        // Date/time/duration map to serials
        other if other.as_serial_number().is_some() => Ok(other.as_serial_number().unwrap()),
        LiteralValue::Error(e) => Err(e.clone()),
        _ => Err(ExcelError::new(ExcelErrorKind::Value)
            .with_message("Cannot convert to number (strict)")),
    }
}

/// Lenient numeric coercion.
/// - As strict, but also parses numeric text using ASCII/invariant rules
pub fn to_number_lenient(value: &LiteralValue) -> Result<f64, ExcelError> {
    to_number_lenient_with_locale(value, &crate::locale::Locale::invariant())
}

/// Context-aware lenient numeric coercion using locale. Year-less date text (`"1/2"`) is not
/// accepted here — it needs the ambient date; see [`to_number_lenient_with_clock`].
pub fn to_number_lenient_with_locale(
    value: &LiteralValue,
    loc: &crate::locale::Locale,
) -> Result<f64, ExcelError> {
    to_number_lenient_on(value, loc, None)
}

/// Lenient numeric coercion with the evaluation clock: like
/// [`to_number_lenient_with_locale`], plus Excel's year-less date text (`"1/2"`, `"Jan 2"`,
/// `"2-Jan"`) resolved in the clock's current year — the same `today()` `TODAY()` reads. The
/// clock is read only when the text turns out to be a year-less date; plain numeric text and
/// full dates never touch it.
pub fn to_number_lenient_with_clock(
    value: &LiteralValue,
    loc: &crate::locale::Locale,
    clock: &dyn crate::timezone::ClockProvider,
) -> Result<f64, ExcelError> {
    match value {
        LiteralValue::Text(s) => text_to_number(s, loc, &|| Some(clock.today())),
        _ => to_number_strict(value),
    }
}

fn to_number_lenient_on(
    value: &LiteralValue,
    loc: &crate::locale::Locale,
    today: Option<chrono::NaiveDate>,
) -> Result<f64, ExcelError> {
    match value {
        LiteralValue::Text(s) => text_to_number(s, loc, &|| today),
        _ => to_number_strict(value),
    }
}

fn text_to_number(
    text: &str,
    loc: &crate::locale::Locale,
    today: &dyn Fn() -> Option<chrono::NaiveDate>,
) -> Result<f64, ExcelError> {
    parse_numeric_text_lazy(text, loc, today).ok_or_else(|| {
        ExcelError::new(ExcelErrorKind::Value)
            .with_message(format!("Cannot convert '{text}' to number"))
    })
}

/// Excel's text→number coercion used by arithmetic and `VALUE()`: numeric text
/// (`"1,000"`, `"$5"`, `"50%"`, `"(5)"`, `"1e3"`) via the locale, otherwise
/// en-US date/time text (`"1/2/2024"` → 45293, `"6:00 PM"` → 0.75,
/// `"2024-01-02 18:00"` → 45293.75). `None` when the text is not numeric.
/// Year-less dates need [`parse_numeric_text_on`] with the ambient date.
pub fn parse_numeric_text(text: &str, loc: &crate::locale::Locale) -> Option<f64> {
    parse_numeric_text_on(text, loc, None)
}

/// [`parse_numeric_text`] that also accepts Excel's year-less date text (`"1/2"` → January 2
/// of `today`'s year, `"Jan 2"`, `"2-Jan"`) when `today` is given.
pub fn parse_numeric_text_on(
    text: &str,
    loc: &crate::locale::Locale,
    today: Option<chrono::NaiveDate>,
) -> Option<f64> {
    parse_numeric_text_lazy(text, loc, &|| today)
}

/// [`parse_numeric_text`] with the evaluation clock supplying the year for year-less date text.
pub fn parse_numeric_text_with_clock(
    text: &str,
    loc: &crate::locale::Locale,
    clock: &dyn crate::timezone::ClockProvider,
) -> Option<f64> {
    parse_numeric_text_lazy(text, loc, &|| Some(clock.today()))
}

fn parse_numeric_text_lazy(
    text: &str,
    loc: &crate::locale::Locale,
    today: &dyn Fn() -> Option<chrono::NaiveDate>,
) -> Option<f64> {
    loc.parse_number_invariant(text)
        .or_else(|| parse_date_time_text_lazy(text, today))
}

/// Parse en-US date and/or time text to an Excel (1900 date system) serial.
pub fn parse_date_time_text(text: &str) -> Option<f64> {
    parse_date_time_text_on(text, None)
}

/// [`parse_date_time_text`] with the ambient date for year-less forms (`None` rejects them).
pub fn parse_date_time_text_on(text: &str, today: Option<chrono::NaiveDate>) -> Option<f64> {
    parse_date_time_text_lazy(text, &|| today)
}

/// [`parse_date_time_text`] with the evaluation clock supplying the year for year-less forms
/// (`DATEVALUE("1/2")` is January 2 of the current year). Read lazily — a full date never
/// consults the clock.
pub fn parse_date_time_text_with_clock(
    text: &str,
    clock: &dyn crate::timezone::ClockProvider,
) -> Option<f64> {
    parse_date_time_text_lazy(text, &|| Some(clock.today()))
}

/// [`parse_date_time_text_with_clock`] on the workbook's date system: a date's serial counts from
/// its epoch (`None` for a date before it) and a time alone is the same in both.
pub fn parse_date_time_text_in_system(
    text: &str,
    clock: &dyn crate::timezone::ClockProvider,
    system: crate::engine::DateSystem,
) -> Option<f64> {
    let read = crate::number_text::read_date_time(text, &|| Some(clock.today()))?;
    let Some(date) = read.date else {
        return Some(read.time);
    };
    let date = match system {
        crate::engine::DateSystem::Excel1900 => date,
        crate::engine::DateSystem::Excel1904 => {
            date - crate::builtins::datetime::EXCEL_1904_OFFSET_DAYS
        }
    };
    (date >= 0.0).then_some(date + read.time)
}

/// The number `NUMBERVALUE(text, decimal, group)` reads, `None` for its `#VALUE!`. Spaces, tabs and
/// line breaks are taken out wherever they stand and so are the group separators in front of the
/// decimal separator; each percent sign at the end divides by 100; nothing at all is 0. The rest
/// is read as `VALUE` reads it, dates and times included.
pub fn parse_number_value(
    text: &str,
    decimal: char,
    group: char,
    clock: &dyn crate::timezone::ClockProvider,
    system: crate::engine::DateSystem,
) -> Option<f64> {
    if decimal == group {
        return None;
    }
    let mut cleaned = String::with_capacity(text.len());
    let mut past_decimal = false;
    // White space goes first: a space given as a separator separates nothing.
    for c in text
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r'))
    {
        if c == decimal {
            if past_decimal {
                return None;
            }
            past_decimal = true;
            cleaned.push('.');
        } else if c == group {
            if past_decimal {
                return None;
            }
        } else {
            cleaned.push(c);
        }
    }
    let number = cleaned.trim_end_matches('%');
    let percents = cleaned.len() - number.len();
    let mut value = if number.is_empty() {
        0.0
    } else {
        crate::number_text::read_number(number)
            .or_else(|| parse_date_time_text_in_system(number, clock, system))?
    };
    for _ in 0..percents {
        value /= 100.0;
    }
    Some(value)
}

pub(crate) fn parse_date_time_text_lazy(
    text: &str,
    today: &dyn Fn() -> Option<chrono::NaiveDate>,
) -> Option<f64> {
    crate::number_text::read_date_time(text, today).map(|read| read.date.unwrap_or(0.0) + read.time)
}

/// Logical coercion.
/// - Accepts Boolean
/// - Numbers: nonzero → true, zero → false
/// - Text: "TRUE"/"FALSE" (ASCII case-insensitive, spaces around it passed over)
pub fn to_logical(value: &LiteralValue) -> Result<bool, ExcelError> {
    match value {
        LiteralValue::Boolean(b) => Ok(*b),
        LiteralValue::Number(n) => Ok(*n != 0.0),
        LiteralValue::Int(i) => Ok(*i != 0),
        LiteralValue::Text(s) => match s.trim_matches(' ').to_ascii_lowercase().as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(ExcelError::new(ExcelErrorKind::Value)
                .with_message("Cannot convert text to logical")),
        },
        LiteralValue::Empty => Ok(false),
        LiteralValue::Error(e) => Err(e.clone()),
        _ => Err(ExcelError::new(ExcelErrorKind::Value).with_message("Cannot convert to logical")),
    }
}

/// Excel carries 15 significant decimal digits: `ROUND`, comparisons and
/// number→text all act on that decimal view of the double rather than on its
/// full binary expansion (`0.1+0.2` compares equal to `0.3`, `1.005` rounds to
/// `1.01`). Returns the nearest double to the 15-digit decimal.
pub fn to_excel_precision(n: f64) -> f64 {
    if !n.is_finite() || (n == n.trunc() && n.abs() < 1e15) {
        return n;
    }
    format!("{n:.14e}").parse().unwrap_or(n)
}

/// How `a` compares with `b` in Excel, by an operator or in a criterion: as they read at 15
/// significant digits. `None` where one is no number at all.
pub fn compare_as_shown(a: f64, b: f64) -> Option<std::cmp::Ordering> {
    // Two numbers that read the same are never further apart than one in the 15th digit.
    if a == b || (a - b).abs() > 1.1e-14 * a.abs() {
        a.partial_cmp(&b)
    } else {
        to_excel_precision(a).partial_cmp(&to_excel_precision(b))
    }
}

/// The lowest and the highest of the numbers that read as `n` at 15 significant digits: with them
/// a whole column is compared as by [`compare_as_shown`], at the speed of any other comparison.
pub fn read_alike(n: f64) -> (f64, f64) {
    let shown = to_excel_precision(n);
    let size = shown.abs();
    let digits = format!("{size:.14e}");
    let half = digits
        .split_once('e')
        .and_then(|(_, exponent)| exponent.parse::<i32>().ok())
        .map_or(0.0, |exponent| 0.5 * 10f64.powi(exponent - 14));
    if size == 0.0 || !size.is_finite() || half < f64::MIN_POSITIVE {
        return (n, n);
    }
    // Under a power of ten the 15th digit is ten times finer.
    let half_below = if digits.starts_with("1.00000000000000e") {
        half / 10.0
    } else {
        half
    };
    let reads = |x: f64| to_excel_precision(x) == size;
    let mut low = size - half_below;
    while !reads(low) {
        low = low.next_up();
    }
    while reads(low.next_down()) {
        low = low.next_down();
    }
    let mut high = size + half;
    while !reads(high) {
        high = high.next_down();
    }
    while reads(high.next_up()) {
        high = high.next_up();
    }
    if shown < 0.0 {
        (-high, -low)
    } else {
        (low, high)
    }
}

/// `n`, or the whole number it is at 15 significant digits: `0.29*100` is a bit below 29 as a
/// double, and 29 to `INT`. Past 15 digits a number is never taken for a whole one beside it.
pub fn whole_as_shown(n: f64) -> f64 {
    let whole = n.round();
    // The 15th digit of a number is never further from it than 5e-15 of its size.
    if n == whole || (n - whole).abs() > 1e-14 * whole.abs() || to_excel_precision(n) != whole {
        n
    } else {
        whole
    }
}

/// `n` as Excel has it before it cuts a fraction off or rounds it up (`TRUNC`, `FLOOR`, `CEILING`):
/// at 15 significant digits. Short of 1e15 that moves a number only onto a whole one.
pub fn rounded_before_cut(n: f64) -> f64 {
    if n.abs() < 1e15 {
        whole_as_shown(n)
    } else {
        to_excel_precision(n)
    }
}

/// How far below a whole number a count or a position may fall and still be it, in Excel.
const COUNT_MARGIN: f64 = 1.0 / 4_194_304.0;

/// The whole number Excel reads where a function takes a count or a position
/// (`VLOOKUP`, `DATE`, `SEQUENCE`, `CHAR` …): the one below it, except that a number within 2^-22 of the
/// next one is the next one. `MID`, `REPT`, `CHOOSE` and others cut the number as it is.
pub fn whole_count(n: f64) -> f64 {
    (n + COUNT_MARGIN).floor()
}

/// [`whole_count`] for the functions that refuse every number below 0, a hair below it too
/// (`LEFT`, `RIGHT`, `INDEX`, `FACT`).
pub fn whole_count_from_zero(n: f64) -> f64 {
    if n < 0.0 { -1.0 } else { whole_count(n) }
}

/// The number of digits `ROUND`, `FIXED` and `DOLLAR` round to: cut toward zero, with the margin of
/// [`whole_count`] on either side.
pub fn whole_digits(n: f64) -> f64 {
    whole_count(n.abs()).copysign(n)
}

/// The day of a date and time for the functions that take a date apart (`DAY`, `WEEKDAY`,
/// `DATEDIF` …): Excel rounds to the nearest second first, so half a second before midnight is the
/// next day.
pub fn day_of(serial: f64) -> f64 {
    const SECONDS: f64 = 86_400.0;
    let day = serial.floor();
    if (serial - day) * SECONDS >= SECONDS - 0.5 {
        day + 1.0
    } else {
        day
    }
}

/// A number as Excel spells it in text (`&`, `LEN`, `TEXT` coercions): see
/// [`formualizer_common::number_to_excel_text`].
pub fn number_to_text(n: f64) -> String {
    formualizer_common::number_to_excel_text(n)
}

/// Excel's cell text limit: "Total number of characters that a cell can contain: 32,767"
/// (<https://support.microsoft.com/en-us/office/excel-specifications-and-limits-1672b34d-7043-467e-8e27-269d656771c3>).
/// A formula whose text result is longer is `#VALUE!`.
pub const MAX_CELL_TEXT_CHARS: usize = 32_767;

/// Whether `text` is longer than [`MAX_CELL_TEXT_CHARS`] characters. O(1) for short text (a
/// string of at most that many bytes cannot hold more characters).
#[inline]
pub fn text_exceeds_cell_limit(text: &str) -> bool {
    text.len() > MAX_CELL_TEXT_CHARS && text.chars().count() > MAX_CELL_TEXT_CHARS
}

/// Invariant textification for comparisons/concatenation.
pub fn to_text_invariant(value: &LiteralValue) -> String {
    match value {
        LiteralValue::Text(s) => s.clone(),
        LiteralValue::Number(n) => formualizer_common::number_to_excel_text(*n),
        LiteralValue::Int(i) => i.to_string(),
        LiteralValue::Boolean(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        LiteralValue::Error(e) => e.to_string(),
        LiteralValue::Empty => "".into(),
        // Dates/times/durations are stored as serial numbers in spreadsheet engines.
        // Use invariant numeric serialization so downstream consumers (e.g., criteria strings
        // like ">="&A1) parse consistently.
        LiteralValue::Date(_)
        | LiteralValue::DateTime(_)
        | LiteralValue::Time(_)
        | LiteralValue::Duration(_) => {
            formualizer_common::number_to_excel_text(value.as_serial_number().unwrap_or(0.0))
        }
        other => format!("{other:?}"),
    }
}

/// Numeric sanitization: NaN/Inf → #NUM!, and a subnormal result (below the smallest normal
/// double, about 2.2E-308) flushes to 0 — Excel keeps no subnormal numbers.
pub fn sanitize_numeric(n: f64) -> Result<f64, ExcelError> {
    if n.is_nan() || n.is_infinite() {
        return Err(ExcelError::new_num());
    }
    if n.is_subnormal() {
        return Ok(0.0);
    }
    Ok(without_minus_zero(n))
}

/// The number itself, and 0 for the minus zero that `=-A1` over a 0 or `=ROUND(-0.4,0)` gives in
/// binary. Excel has one zero: `COUNTIF(…,0)` counts it, `UNIQUE` lists it once.
#[inline]
pub fn without_minus_zero(n: f64) -> f64 {
    n + 0.0
}

/// Coerce to Excel serial (date/time/duration) or error.
pub fn to_datetime_serial(value: &LiteralValue) -> Result<f64, ExcelError> {
    match value.as_serial_number() {
        Some(n) => Ok(n),
        None => Err(ExcelError::new(ExcelErrorKind::Value)
            .with_message("Cannot convert to date/time serial")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_that_read_alike_are_those_between_the_two_edges() {
        let mut numbers = vec![
            0.3,
            0.1 + 0.2,
            1.0,
            10.0,
            0.001,
            9.99999999999999,
            46028.5,
            25.0 / 24.0,
            12345.67,
            1e15,
            1234567890123456.0,
            1e300,
            1e-200,
            7.0,
            99999.0,
            0.5,
            2.0 / 3.0,
        ];
        numbers.extend(numbers.clone().iter().map(|n| -n));
        for n in numbers {
            let (low, high) = read_alike(n);
            assert!(low <= n && n <= high, "{low} {n} {high}");
            for (edge, beyond) in [(low, low.next_down()), (high, high.next_up())] {
                assert_eq!(to_excel_precision(edge), to_excel_precision(n), "{n}");
                assert_ne!(to_excel_precision(beyond), to_excel_precision(n), "{n}");
                assert_eq!(compare_as_shown(edge, n), Some(std::cmp::Ordering::Equal));
                assert_eq!(compare_as_shown(beyond, n), beyond.partial_cmp(&n));
            }
        }
        for n in [0.0, 1e-310, f64::MAX] {
            assert_eq!(read_alike(n), (n, n));
        }
    }

    #[test]
    fn excel_precision_is_fifteen_significant_digits() {
        assert_eq!(to_excel_precision(0.1 + 0.2), 0.3);
        assert_eq!(to_excel_precision(1.005 * 100.0), 100.5);
        assert_eq!(to_excel_precision(0.0), 0.0);
        assert_eq!(to_excel_precision(-2.5), -2.5);
        assert_eq!(
            to_excel_precision(123456789012345680.0),
            123456789012346000.0
        );
    }

    #[test]
    fn number_to_text_matches_excel() {
        assert_eq!(number_to_text(1.0 / 3.0), "0.333333333333333");
        assert_eq!(number_to_text(0.1 + 0.2), "0.3");
        assert_eq!(number_to_text(1.0), "1");
        assert_eq!(number_to_text(-1.5), "-1.5");
        assert_eq!(number_to_text(0.0), "0");
        assert_eq!(number_to_text(1234.5), "1234.5");
        assert_eq!(number_to_text(100000000000000.0), "100000000000000");
        assert_eq!(number_to_text(1e15), "1000000000000000");
        assert_eq!(number_to_text(123456789012345678.0), "123456789012346000");
        assert_eq!(number_to_text(0.0001), "0.0001");
        assert_eq!(number_to_text(0.00001), "0.00001");
        assert_eq!(number_to_text(0.0000123), "0.0000123");
        assert_eq!(number_to_text(-0.000000000123), "-0.000000000123");
        assert_eq!(number_to_text(999999999999999.9), "1000000000000000");
    }

    #[test]
    fn number_lenient_parses_text_and_booleans() {
        assert_eq!(
            to_number_lenient(&LiteralValue::Text(" 42 ".into())).unwrap(),
            42.0
        );
        assert_eq!(
            to_number_lenient(&LiteralValue::Boolean(true)).unwrap(),
            1.0
        );
        assert_eq!(to_number_lenient(&LiteralValue::Empty).unwrap(), 0.0);
    }

    #[test]
    fn number_lenient_parses_percent_text() {
        assert_eq!(
            to_number_lenient(&LiteralValue::Text("90%".into())).unwrap(),
            0.9
        );
        assert_eq!(
            to_number_lenient(&LiteralValue::Text(" 90.5% ".into())).unwrap(),
            0.905
        );
        assert!(to_number_lenient(&LiteralValue::Text("abc%".into())).is_err());
    }

    #[test]
    fn date_time_text_parses_to_serials() {
        assert_eq!(parse_date_time_text("1/2/2024"), Some(45293.0));
        assert_eq!(parse_date_time_text("2024-01-02"), Some(45293.0));
        assert_eq!(parse_date_time_text("1/2/24"), Some(45293.0));
        assert_eq!(parse_date_time_text("5-Jan-2024"), Some(45296.0));
        assert_eq!(parse_date_time_text("Jan 5, 2024"), Some(45296.0));
        assert_eq!(parse_date_time_text("6:00 PM"), Some(0.75));
        assert_eq!(parse_date_time_text("6 pm"), Some(0.75));
        assert_eq!(parse_date_time_text("18:30"), Some(18.5 / 24.0));
        assert_eq!(parse_date_time_text("1/2/2024 6:00 PM"), Some(45293.75));
        assert_eq!(parse_date_time_text("25:00"), Some(25.0 / 24.0));
        for s in ["2/30/2024", "25:60", "6", "13 PM", "1/2", "abc", ""] {
            assert_eq!(parse_date_time_text(s), None, "{s:?}");
        }
        assert_eq!(
            to_number_lenient(&LiteralValue::Text("$1,000".into())).unwrap(),
            1000.0
        );
    }

    #[test]
    fn number_strict_rejects_text() {
        assert!(to_number_strict(&LiteralValue::Text("1".into())).is_err());
    }

    #[test]
    fn logical_from_number_and_text() {
        assert!(to_logical(&LiteralValue::Int(5)).unwrap());
        assert!(!to_logical(&LiteralValue::Number(0.0)).unwrap());
        assert!(to_logical(&LiteralValue::Text("TRUE".into())).unwrap());
        assert!(to_logical(&LiteralValue::Text("true".into())).unwrap());
        assert!(to_logical(&LiteralValue::Text(" True ".into())).unwrap());
        assert!(to_logical(&LiteralValue::Text("1".into())).is_err());
        assert!(to_logical(&LiteralValue::Text("".into())).is_err());
    }

    #[test]
    fn sanitize_numeric_nan_inf() {
        assert!(sanitize_numeric(f64::NAN).is_err());
        assert!(sanitize_numeric(f64::INFINITY).is_err());
        assert_eq!(sanitize_numeric(1.5).unwrap(), 1.5);
    }
}
