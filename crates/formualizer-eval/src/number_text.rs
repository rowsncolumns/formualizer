//! Text that Excel reads as a number, a date or a time.
//!
//! `VALUE(A1)`, `A1*1` and `--A1` agree on every text in Excel, so there is one reader. The rules
//! are what Excel for Mac 16.118 (en-US) answered for the 880 texts of
//! `number_text_excel_answers.tsv`. [`read_number`] reads numbers, [`read_date_time`] dates and
//! times.

use chrono::Datelike;
use std::borrow::Cow;

/// Excel keeps 15 significant digits of a number read from text and drops the rest.
const SIGNIFICANT_DIGITS: usize = 15;

/// The largest numerator or denominator of a fraction (`1 1/32767`).
const MAX_FRACTION_TERM: u32 = 32_767;

/// The most digits one field of a time has (`9999:59`).
const MAX_TIME_DIGITS: usize = 4;

/// The digit zero of each script whose digits Excel reads as `0` to `9`.
const SCRIPT_ZEROS: [u32; 17] = [
    0x0660, // Arabic-Indic
    0x06F0, // Extended Arabic-Indic
    0x0966, // Devanagari
    0x09E6, // Bengali
    0x0A66, // Gurmukhi
    0x0AE6, // Gujarati
    0x0B66, // Oriya
    0x0BE6, // Tamil
    0x0C66, // Telugu
    0x0CE6, // Kannada
    0x0D66, // Malayalam
    0x0E50, // Thai
    0x0ED0, // Lao
    0x0F20, // Tibetan
    0x1040, // Myanmar
    0x17E0, // Khmer
    0x1810, // Mongolian
];

/// The digit `0` to `9` that a digit of another script stands for.
pub(crate) fn script_digit(c: char) -> Option<char> {
    let code = c as u32;
    SCRIPT_ZEROS
        .iter()
        .find(|zero| (**zero..**zero + 10).contains(&code))
        .and_then(|zero| char::from_digit(code - zero, 10))
}

/// `text` with the digits of other scripts written as `0` to `9`.
fn with_ascii_digits(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !text.chars().any(|c| script_digit(c).is_some()) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.chars().map(|c| script_digit(c).unwrap_or(c)).collect())
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The number `text` reads as: digits with `,` groups, a decimal point, an exponent or a fraction
/// (`1 1/2`), and around them, each at most once, a sign, parentheses for a negative, a currency
/// (`$` in front, `€` in front or behind) and a percent sign in front or behind. Spaces may stand
/// between these and on the outside; a tab, a line break or a no-break space may not.
pub(crate) fn read_number(text: &str) -> Option<f64> {
    let text = with_ascii_digits(text);
    let mut body = text.trim_matches(' ');
    let (mut sign, mut opened, mut closed) = (None, false, false);
    let (mut currency, mut percent) = (false, false);
    while let Some(first) = body.chars().next() {
        match first {
            '+' | '-' if sign.is_none() => sign = Some(first),
            '(' if !opened => opened = true,
            '$' | '€' if !currency => currency = true,
            '%' if !percent => percent = true,
            _ => break,
        }
        body = body[first.len_utf8()..].trim_start_matches(' ');
    }
    if !body.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    while let Some(last) = body.chars().next_back() {
        match last {
            ')' if opened && !closed => closed = true,
            '€' if !currency => currency = true,
            '%' if !percent => percent = true,
            _ => break,
        }
        body = body[..body.len() - last.len_utf8()].trim_end_matches(' ');
    }
    if opened != closed || (opened && sign.is_some()) || (currency && percent) {
        return None;
    }
    let mut number = magnitude(body)?;
    if percent {
        number /= 100.0;
    }
    if number != 0.0 && (opened || sign == Some('-')) {
        number = -number;
    }
    Some(number)
}

fn magnitude(body: &str) -> Option<f64> {
    if let Some((whole, fraction)) = body.split_once(' ') {
        let (numerator, denominator) = fraction.split_once('/')?;
        let denominator = fraction_term(denominator)?;
        if denominator == 0 {
            return None;
        }
        let whole = decimal(&ungrouped(whole)?, "", 0)?;
        return Some(whole + f64::from(fraction_term(numerator)?) / f64::from(denominator));
    }
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], exponent(&body[at + 1..])?),
        None => (body, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if !fraction.is_empty() && !all_digits(fraction) {
        return None;
    }
    if whole.is_empty() {
        return (!fraction.is_empty())
            .then(|| decimal("", fraction, exponent))
            .flatten();
    }
    decimal(&ungrouped(whole)?, fraction, exponent)
}

/// A numerator or denominator: at most five digits, and at most [`MAX_FRACTION_TERM`].
fn fraction_term(text: &str) -> Option<u32> {
    if !all_digits(text) || text.len() > 5 {
        return None;
    }
    text.parse().ok().filter(|term| *term <= MAX_FRACTION_TERM)
}

fn exponent(text: &str) -> Option<i32> {
    let (negative, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if !all_digits(digits) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    if digits.len() > 4 {
        return None;
    }
    let exponent: i32 = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    Some(if negative { -exponent } else { exponent })
}

/// The digits of a whole part without its `,` separators. The first group is any number of digits
/// that are not all zero, and each later one has three or more: `1234,567` and `1,2345` are
/// numbers, `12,34` and `0,123` are not.
fn ungrouped(whole: &str) -> Option<Cow<'_, str>> {
    if !whole.contains(',') {
        return all_digits(whole).then_some(Cow::Borrowed(whole));
    }
    let mut groups = whole.split(',');
    let first = groups.next()?;
    if !all_digits(first) || first.bytes().all(|b| b == b'0') {
        return None;
    }
    let mut digits = String::with_capacity(whole.len());
    digits.push_str(first);
    for group in groups {
        if group.len() < 3 || !all_digits(group) {
            return None;
        }
        digits.push_str(group);
    }
    Some(Cow::Owned(digits))
}

/// `whole.fraction` times ten to the `exponent`, on [`SIGNIFICANT_DIGITS`] digits. `None` for a
/// number too large or too small for Excel; one below the smallest double Excel keeps is 0.
fn decimal(whole: &str, fraction: &str, exponent: i32) -> Option<f64> {
    let digits = whole.bytes().chain(fraction.bytes());
    let Some(leading_zeros) = digits.clone().position(|b| b != b'0') else {
        return (exponent.abs() <= 308).then_some(0.0);
    };
    let first_place = whole.len() as i32 - 1 - leading_zeros as i32 + exponent;
    if !(-309..=307).contains(&first_place) {
        return None;
    }
    let mut number = String::with_capacity(SIGNIFICANT_DIGITS + 8);
    for (i, digit) in digits
        .skip(leading_zeros)
        .take(SIGNIFICANT_DIGITS)
        .enumerate()
    {
        if i == 1 {
            number.push('.');
        }
        number.push(char::from(digit));
    }
    number.push('e');
    number.push_str(&first_place.to_string());
    let number: f64 = number.parse().ok()?;
    Some(if number.is_subnormal() { 0.0 } else { number })
}

/// What date and time text reads as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DateTimeText {
    /// The date's serial in the 1900 date system, `None` for a time alone.
    pub date: Option<f64>,
    /// The time as days: a fraction, or more than one day for `25:00`.
    pub time: f64,
}

/// The date and time `text` reads as (en-US): a date, a time, or both in either order with a space
/// between. `today` gives the year of a date written without one; when it answers `None` such a
/// date is not read.
pub(crate) fn read_date_time(
    text: &str,
    today: &dyn Fn() -> Option<chrono::NaiveDate>,
) -> Option<DateTimeText> {
    let text = with_ascii_digits(text);
    let text = text.trim_matches(' ');
    // Every date holds a digit and every time too: most text stops here.
    if !text.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some((time, rest)) = read_time(text) {
        if rest.is_empty() {
            return Some(DateTimeText { date: None, time });
        }
        // `12:30 Jan 5`, and `12:30Jan 5`
        let after = rest.trim_start_matches(' ');
        if after.len() == rest.len() && !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        let date = read_date(after)
            .into_iter()
            .flatten()
            .filter(|(_, rest)| rest.is_empty())
            .find_map(|(date, _)| date.serial(today))?;
        return Some(DateTimeText {
            date: Some(date),
            time,
        });
    }
    read_date(text)
        .into_iter()
        .flatten()
        .find_map(|(date, rest)| {
            let time = if rest.is_empty() {
                0.0
            } else {
                let after = rest.strip_prefix(' ')?.trim_start_matches(' ');
                let (time, rest) = read_time(after)?;
                if !rest.is_empty() {
                    return None;
                }
                time
            };
            Some(DateTimeText {
                date: Some(date.serial(today)?),
                time,
            })
        })
}

fn take_while(text: &str, keep: impl Fn(u8) -> bool) -> (&str, &str) {
    let end = text.bytes().position(|b| !keep(b)).unwrap_or(text.len());
    text.split_at(end)
}

fn take_digits(text: &str) -> (&str, &str) {
    take_while(text, |b| b.is_ascii_digit())
}

fn take_word(text: &str) -> (&str, &str) {
    take_while(text, |b| b.is_ascii_alphabetic())
}

/// One field of a time: at most four digits, and no leading zero past two.
fn time_field(digits: &str) -> Option<u32> {
    let fits = digits.len() <= 2 || (digits.len() <= MAX_TIME_DIGITS && !digits.starts_with('0'));
    fits.then(|| digits.parse().ok()).flatten()
}

/// The time `text` starts with, as days, and what follows it: `6:00 PM`, `18:30`, `6 p`, `1:`,
/// `25:00`, `1:60`, `12:30:15.5`, and `1:30.5`, which is one minute and 30.5 seconds.
fn read_time(text: &str) -> Option<(f64, &str)> {
    let (first, mut rest) = take_digits(text);
    let mut fields = [time_field(first)?, 0, 0];
    let mut count = 1;
    let mut milliseconds = 0.0;
    // `1:` and `1:30.` are times, but not with an AM or PM behind.
    let mut cut_short = false;
    let mut has_decimals = false;
    while let Some(after) = rest.trim_start_matches(' ').strip_prefix(':') {
        let (digits, after_digits) = take_digits(after.trim_start_matches(' '));
        if digits.is_empty() {
            rest = after;
            cut_short = true;
            break;
        }
        *fields.get_mut(count)? = time_field(digits)?;
        count += 1;
        rest = after_digits;
        if let Some(after) = rest.strip_prefix('.') {
            let (decimals, after) = take_digits(after);
            rest = after;
            cut_short = decimals.is_empty();
            has_decimals = !cut_short;
            if has_decimals {
                milliseconds = (format!("0.{decimals}").parse::<f64>().ok()? * 1000.0).round();
            }
            break;
        }
    }
    if has_decimals && count == 2 {
        fields = [0, fields[0], fields[1]];
    }
    let after_spaces = rest.trim_start_matches(' ');
    let (word, after_word) = take_word(after_spaces);
    let afternoon = match word.to_ascii_lowercase().as_str() {
        "am" | "a" => Some(false),
        "pm" | "p" => Some(true),
        _ => None,
    };
    let [mut hour, minute, second] = fields;
    match afternoon {
        Some(afternoon) => {
            if cut_short || after_spaces.len() == rest.len() {
                return None;
            }
            if hour > 12 || minute > 59 || second > 59 {
                return None;
            }
            hour = hour % 12 + if afternoon { 12 } else { 0 };
            rest = after_word;
        }
        None => {
            if count == 1 && !cut_short {
                return None;
            }
            // One field may run past its end (`1:60` is two hours), not two.
            let past = [hour > 23, minute > 59, second > 59];
            if past.iter().filter(|past| **past).count() > 1 {
                return None;
            }
        }
    }
    let seconds = f64::from(hour) * 3600.0 + f64::from(minute) * 60.0 + f64::from(second);
    let days = (seconds + milliseconds / 1000.0) / 86_400.0;
    // What is left of trailing spaces is not a date.
    Some((
        days,
        if rest.trim_matches(' ').is_empty() {
            ""
        } else {
            rest
        },
    ))
}

/// A date as it is written.
enum WrittenDate {
    Full(f64),
    /// A day without its year; `month_of` is the year it is the month of when this year has no
    /// such day.
    Yearless {
        month: u32,
        day: u32,
        month_of: Option<i32>,
    },
}

impl WrittenDate {
    /// The date's serial, a date without its year being one of `today`'s year.
    fn serial(&self, today: &dyn Fn() -> Option<chrono::NaiveDate>) -> Option<f64> {
        match *self {
            WrittenDate::Full(serial) => Some(serial),
            WrittenDate::Yearless {
                month,
                day,
                month_of,
            } => serial_of(today()?.year(), month, day).or_else(|| serial_of(month_of?, month, 1)),
        }
    }
}

/// A date and the text behind it.
type ReadDate<'a> = Option<(WrittenDate, &'a str)>;

/// The readings of the date `text` starts with, the longest first (`5 Jan 12:30` reads as January
/// 5 of the year 12 and as January 5).
fn read_date(text: &str) -> [ReadDate<'_>; 2] {
    if text.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return read_month_first(text);
    }
    let (first, rest) = take_digits(text);
    if first.is_empty() {
        return [None, None];
    }
    let slash = after_separator(rest);
    let next = slash.unwrap_or(rest).trim_start_matches(' ');
    if next.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return read_day_month(first, next);
    }
    let reading = slash.and_then(|_| {
        let (second, rest) = take_digits(next);
        let third = after_separator(rest).map(|rest| take_digits(rest.trim_start_matches(' ')));
        match third {
            Some((third, rest)) if first.len() == 4 => {
                // y-m-d
                Some((
                    WrittenDate::Full(serial(first, month_number(second)?, third)?),
                    rest,
                ))
            }
            // m/d/y
            Some((third, rest)) => Some((
                WrittenDate::Full(serial_of(
                    expand_year(third)?,
                    month_number(first)?,
                    day_number(second)?,
                )?),
                rest,
            )),
            // m/d, or m/y
            None => Some((month_and_number(month_number(first)?, second)?, rest)),
        }
    });
    [reading, None]
}

/// `Jan 5, 2026`, `Jan 5`, `Jan-26`, `Jan 2026`, `Jan5`
fn read_month_first(text: &str) -> [ReadDate<'_>; 2] {
    let (word, rest) = take_word(text);
    let Some(month) = month_from_name(word) else {
        return [None, None];
    };
    let (number, rest) = take_digits(
        after_separator(rest)
            .unwrap_or(rest)
            .trim_start_matches(' '),
    );
    // The year stands behind a comma and a space.
    let with_year = rest
        .trim_start_matches(' ')
        .strip_prefix(", ")
        .and_then(|rest| {
            let (year, rest) = take_digits(rest.trim_start_matches(' '));
            Some((
                WrittenDate::Full(serial_of(expand_year(year)?, month, day_number(number)?)?),
                rest,
            ))
        });
    let alone = month_and_number(month, number).map(|date| (date, rest));
    [with_year, alone]
}

/// `5 Jan 2026`, `5-Jan`, `5Jan26`; `text` starts with the month's name.
fn read_day_month<'a>(day: &str, text: &'a str) -> [ReadDate<'a>; 2] {
    let (word, rest) = take_word(text);
    let (Some(month), Some(day)) = (month_from_name(word), day_number(day)) else {
        return [None, None];
    };
    let (year, after_year) = take_digits(
        after_separator(rest)
            .unwrap_or(rest)
            .trim_start_matches(' '),
    );
    let with_year = expand_year(year)
        .and_then(|year| serial_of(year, month, day))
        .map(|date| (WrittenDate::Full(date), after_year));
    let alone = WrittenDate::Yearless {
        month,
        day,
        month_of: None,
    };
    [with_year, Some((alone, rest))]
}

/// What follows a `/` or a `-`, with or without spaces around it.
fn after_separator(text: &str) -> Option<&str> {
    text.trim_start_matches(' ').strip_prefix(['/', '-'])
}

/// A month with one number: the day of this year when the month has that day, else the first of
/// the month in that year (`1/31` is January 31 and `1/32` January 1932).
fn month_and_number(month: u32, number: &str) -> Option<WrittenDate> {
    const A_LEAP_YEAR: i32 = 2000;
    let day = day_number(number).filter(|&day| serial_of(A_LEAP_YEAR, month, day).is_some());
    let year = expand_year(number);
    Some(match day {
        Some(day) => WrittenDate::Yearless {
            month,
            day,
            month_of: year,
        },
        None => WrittenDate::Full(serial_of(year?, month, 1)?),
    })
}

/// One or two digits.
fn day_number(text: &str) -> Option<u32> {
    (all_digits(text) && text.len() <= 2)
        .then(|| text.parse().ok())
        .flatten()
}

fn month_number(text: &str) -> Option<u32> {
    day_number(text).filter(|month| (1..=12).contains(month))
}

/// Excel: years 0 to 29 are 2000 to 2029, 30 to 99 are 1930 to 1999.
fn expand_year(text: &str) -> Option<i32> {
    if !all_digits(text) || !matches!(text.len(), 1 | 2 | 4) {
        return None;
    }
    let year: i32 = text.parse().ok()?;
    Some(match text.len() {
        4 => year,
        _ if year < 30 => 2000 + year,
        _ => 1900 + year,
    })
}

fn serial(year: &str, month: u32, day: &str) -> Option<f64> {
    serial_of(expand_year(year)?, month, day_number(day)?)
}

/// The day's serial in the 1900 date system, in which February 1900 has a 29th day.
fn serial_of(year: i32, month: u32, day: u32) -> Option<f64> {
    if !(1900..=9999).contains(&year) {
        return None;
    }
    if (year, month, day) == (1900, 2, 29) {
        return Some(60.0);
    }
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .map(|date| crate::builtins::datetime::date_to_serial(&date))
}

/// A month's English name, or its first three letters or more.
fn month_from_name(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    if name.len() < 3 {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    MONTHS
        .iter()
        .position(|month| month.starts_with(&lower))
        .map(|i| i as u32 + 1)
}

#[cfg(test)]
#[path = "number_text_tests.rs"]
mod tests;
