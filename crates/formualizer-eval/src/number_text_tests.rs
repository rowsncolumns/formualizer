//! `number_text_excel_answers.tsv` is what Excel for Mac 16.118 (en-US, in 2026) answered for each
//! text: the text as JSON, then `VALUE`, `NUMBERVALUE`, `DATEVALUE` and `TIMEVALUE` (`-` where it was
//! not asked). `A1*1` and `--A1` gave `VALUE`'s answer for every one.

use super::{read_date_time, read_number};
use crate::coercion::parse_number_value;
use crate::engine::DateSystem;
use crate::timezone::{FixedClock, TimeZoneSpec};
use chrono::TimeZone;

fn this_year() -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::from_ymd_opt(2026, 12, 30)
}

fn clock() -> FixedClock {
    FixedClock::new(
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 30, 12, 0, 0)
            .unwrap(),
        TimeZoneSpec::Utc,
    )
}

fn value(text: &str) -> Option<f64> {
    read_number(text).or_else(|| {
        read_date_time(text, &this_year).map(|read| read.date.unwrap_or(0.0) + read.time)
    })
}

fn same(ours: Option<f64>, excel: &str) -> bool {
    match (ours, excel) {
        (_, "-") => true,
        (None, "#VALUE!") => true,
        (Some(ours), excel) => excel
            .parse::<f64>()
            .is_ok_and(|excel| (ours - excel).abs() <= 1e-9 * excel.abs().max(1e-3)),
        _ => false,
    }
}

#[test]
fn text_reads_as_the_number_date_or_time_excel_reads() {
    let mut wrong = Vec::new();
    let mut read = 0;
    for line in include_str!("number_text_excel_answers.tsv").lines() {
        let columns: Vec<&str> = line.split('\t').collect();
        let [text, excel_value, excel_number, excel_date, excel_time] = columns[..] else {
            panic!("{line}");
        };
        let text: String = serde_json::from_str(text).unwrap();
        read += 1;
        let ours = value(&text);
        if !same(ours, excel_value) {
            wrong.push(format!(
                "VALUE({text:?}): Excel {excel_value}, ours {ours:?}"
            ));
        }
        let ours = parse_number_value(&text, '.', ',', &clock(), DateSystem::Excel1900);
        if !same(ours, excel_number) {
            wrong.push(format!(
                "NUMBERVALUE({text:?}): Excel {excel_number}, ours {ours:?}"
            ));
        }
        let date_time = read_date_time(&text, &this_year);
        let day = date_time.map(|read| (read.date.unwrap_or(0.0) + read.time).floor());
        if !same(day, excel_date) {
            wrong.push(format!(
                "DATEVALUE({text:?}): Excel {excel_date}, ours {day:?}"
            ));
        }
        let time = date_time.map(|read| (read.date.unwrap_or(0.0) + read.time).fract());
        if !same(time, excel_time) {
            wrong.push(format!(
                "TIMEVALUE({text:?}): Excel {excel_time}, ours {time:?}"
            ));
        }
    }
    assert_eq!(read, 880);
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_date_without_its_year_needs_todays() {
    let read = |text| read_date_time(text, &|| None);
    for text in ["1/2", "Jan 2", "2-Jan", "Feb 29", "12:30 Jan 5"] {
        assert_eq!(read(text), None, "{text}");
    }
    for text in [
        "1/2/2026", "Jan 2026", "1/2026", "2-Jan-26", "Jan 32", "12:30",
    ] {
        assert!(read(text).is_some(), "{text}");
    }
}

#[test]
fn a_time_alone_has_no_date() {
    let read = read_date_time("25:00", &|| None).unwrap();
    assert_eq!((read.date, read.time), (None, 25.0 / 24.0));
}

/// Excel's answers for `NUMBERVALUE` with its separators named.
#[test]
fn numbervalue_takes_its_separators_out_first() {
    let read = |text, decimal, group| {
        parse_number_value(text, decimal, group, &clock(), DateSystem::Excel1900)
    };
    assert_eq!(read("1.234,56", ',', '.'), Some(1234.56));
    assert_eq!(read("1.5", ',', '.'), Some(15.0));
    assert_eq!(read("1.5", '5', ','), None);
    assert_eq!(read("1%5", '%', ','), Some(1.5));
    assert_eq!(read("1$5", '$', ','), Some(1.5));
    assert_eq!(read("1-5", '.', '-'), Some(15.0));
    assert_eq!(read("152", '5', ','), Some(1.2));
    assert_eq!(read("5.5", ' ', ','), Some(5.5));
    assert_eq!(read("5 5", ' ', ','), Some(55.0));
    assert_eq!(read("5 5", '.', ' '), Some(55.0));
    assert_eq!(read("", '.', ','), Some(0.0));
    assert_eq!(read("", '.', '.'), None);
}

#[test]
fn a_1904_workbook_counts_a_date_from_its_own_epoch() {
    let read = |text| {
        crate::coercion::parse_date_time_text_in_system(text, &clock(), DateSystem::Excel1904)
    };
    assert_eq!(read("1/2/2026"), Some(46024.0 - 1462.0));
    assert_eq!(read("12/31/1903"), None);
    // A time has no epoch, however many days it is.
    assert_eq!(read("25:00"), Some(25.0 / 24.0));
}
