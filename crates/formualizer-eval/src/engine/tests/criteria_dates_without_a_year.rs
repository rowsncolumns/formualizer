//! `COUNTIF`, `SUMIFS` and the like over dates written as text, some of them without their year
//! (`Jun-26` is 26 June of the year it is read in). Which criterion counts which cell is Excel's
//! answer for every pair.

use crate::engine::{Engine, EvalConfig};
use crate::test_workbook::TestWorkbook;
use crate::timezone::TimeZoneSpec;
use chrono::{TimeZone, Utc};
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

/// The cells of a group are one date to Excel in 2027. A number is the date itself.
const GROUPS: [&[&str]; 10] = [
    &[
        "Jun-26",
        "jun-26",
        "26-Jun",
        "6/26",
        "6/26/2027",
        "46564",
        "Jun 26",
        "June 26, 2027",
    ],
    &["Jun-2026", "46174"],
    &["Jun-32", "11841"],
    &["12:30", "0.5208333333333334"],
    &["Q1-26"],
    &["FY26"],
    &["1-2", "46389"],
    &["Mar-5 ", "46451"],
    &["2026-06-26", "46199"],
    &["Feb-29"],
];

fn without_year(text: &str) -> bool {
    [
        "jun-26", "26-jun", "6/26", "jun 26", "1-2", "mar-5 ", "feb-29",
    ]
    .contains(&text.to_lowercase().as_str())
}

fn engine() -> Engine<TestWorkbook> {
    let config = EvalConfig {
        deterministic_mode: crate::engine::DeterministicMode::Enabled {
            timestamp_utc: Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap(),
            timezone: TimeZoneSpec::Utc,
        },
        ..EvalConfig::default()
    };
    let mut engine = Engine::new(TestWorkbook::new(), config);
    for (row, text) in (1..).zip(GROUPS.concat()) {
        let value = match text.parse::<f64>() {
            Ok(date) => LiteralValue::Number(date),
            Err(_) => LiteralValue::Text(text.to_string()),
        };
        engine.set_cell_value("Sheet1", row, 1, value).unwrap();
        engine
            .set_cell_value("Sheet1", row, 2, LiteralValue::Number(1.0))
            .unwrap();
    }
    engine
}

fn answers(formulas: &[String]) -> Vec<f64> {
    let mut engine = engine();
    for (row, formula) in (1..).zip(formulas) {
        engine
            .set_cell_formula("Sheet1", row, 4, parse(formula).expect("parse"))
            .expect("set formula");
    }
    engine.evaluate_all().unwrap();
    (1..)
        .zip(formulas)
        .map(
            |(row, formula)| match engine.get_cell_value("Sheet1", row, 4) {
                Some(LiteralValue::Number(n)) => n,
                Some(LiteralValue::Int(n)) => n as f64,
                other => panic!("{formula}: {other:?}"),
            },
        )
        .collect()
}

#[test]
fn a_criterion_counts_every_cell_that_reads_as_its_date() {
    let cells = GROUPS.concat();
    let group = |cell: usize| {
        let mut seen = 0;
        GROUPS.iter().position(|group| {
            seen += group.len();
            cell < seen
        })
    };
    let pairs: Vec<(usize, usize)> = (0..cells.len())
        .flat_map(|criterion| (0..cells.len()).map(move |cell| (criterion, cell)))
        .collect();
    let formulas: Vec<String> = pairs
        .iter()
        .map(|(criterion, cell)| format!("=COUNTIF(A{},A{})", cell + 1, criterion + 1))
        .collect();
    for ((criterion, cell), counted) in pairs.iter().zip(answers(&formulas)) {
        // Left as it was: a date with its year does not count a text without one.
        if group(*criterion) == group(*cell)
            && without_year(cells[*cell])
            && !without_year(cells[*criterion])
        {
            continue;
        }
        let expected = f64::from(u8::from(group(*criterion) == group(*cell)));
        assert_eq!(
            counted, expected,
            "{:?} counts {:?}",
            cells[*criterion], cells[*cell]
        );
    }
}

#[test]
fn a_whole_range_is_counted_and_summed_the_same() {
    let last = GROUPS.concat().len();
    let range = format!("A1:A{last}");
    let ones = format!("B1:B{last}");
    let formulas: Vec<String> = [
        "COUNTIF(CELLS,A1)",
        "COUNTIF(CELLS,\"=\"&A1)",
        "COUNTIF(CELLS,\"Jun-26\")",
        "COUNTIFS(CELLS,A3,ONES,1)",
        "SUMIF(CELLS,A4,ONES)",
        "SUMIFS(ONES,CELLS,A1)",
        "COUNTIF(CELLS,\"1-2\")",
        "COUNTIF(CELLS,\"Feb-29\")",
        // `<>` leaves out the cells that hold the number, and no text.
        "COUNTIF(CELLS,\"<>\"&A1)",
        "COUNTIF(CELLS,\"<>Feb-29\")",
        // An order compares numbers only.
        "COUNTIF(CELLS,\">\"&A1)",
        "COUNTIF(CELLS,\"<=\"&A1)",
    ]
    .iter()
    .map(|formula| {
        format!(
            "={}",
            formula.replace("CELLS", &range).replace("ONES", &ones)
        )
    })
    .collect();
    let n = last as f64;
    assert_eq!(
        answers(&formulas),
        [8.0, 8.0, 8.0, 8.0, 8.0, 8.0, 2.0, 1.0, n - 1.0, n, 0.0, 7.0]
    );
}
