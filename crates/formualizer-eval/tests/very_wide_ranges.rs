//! Ranges over very many columns, or over nearly every cell of a sheet.
//!
//! A sheet has 17,179,869,184 cells, 2^34, so a count of cells needs more than 32 bits. A range
//! whose count wraps to a small number must not be taken for a small range. And a column that
//! holds nothing costs next to nothing, however many of them a range covers.

use std::sync::mpsc;
use std::time::Duration;

use formualizer_common::LiteralValue;
use formualizer_eval::engine::named_range::{NameScope, NamedDefinition};
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::reference::{CellRef, Coord, RangeRef};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

/// Far above what any of these takes, far below what they took when each blank column was worked
/// through against every other.
const LIMIT: Duration = Duration::from_secs(60);

fn within_limit<T: Send + 'static>(what: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    answer
        .recv_timeout(LIMIT)
        .unwrap_or_else(|e| panic!("{what}: {e}"))
}

fn num(n: f64) -> LiteralValue {
    LiteralValue::Number(n)
}

/// `Sheet1` with `rows` rows of 0 to 6 in columns A to C, and formulas on `Out`.
fn sheet(rows: u32) -> Engine<TestWorkbook> {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    let mut ab = e.begin_bulk_ingest_arrow();
    ab.add_sheet("Sheet1", 3, 4_096);
    for r in 1..=rows {
        ab.append_row("Sheet1", &[num(f64::from(r % 7)), num(1.0), num(2.0)])
            .unwrap();
    }
    ab.finish().unwrap();
    e.set_cell_value("Out", 1, 5, LiteralValue::Empty).unwrap();
    e
}

fn answer(e: &mut Engine<TestWorkbook>, formula: &str) -> Option<LiteralValue> {
    e.set_cell_formula("Out", 3, 3, parse(formula).unwrap())
        .unwrap();
    e.evaluate_all().unwrap();
    e.get_cell_value("Out", 3, 3)
}

#[test]
fn a_range_over_the_whole_sheet_is_not_taken_for_a_small_one() {
    // 2^34, 2^32 and 2^32 cells: each is 0 in 32 bits. The last two are a little less.
    for range in [
        "Sheet1!A1:XFD1048576",
        "Sheet1!A1:FAN1048576",
        "Sheet1!A1:XFD262144",
        "Sheet1!A1:XFD1048575",
        "Sheet1!A1:FAM1048576",
    ] {
        for (f, expected) in [("SUM(#)", 6_003.0), ("COUNT(#)", 3_000.0), ("MAX(#)", 6.0)] {
            let formula = format!("={}", f.replace('#', range));
            let what = formula.clone();
            let got = within_limit(&what, move || answer(&mut sheet(1_000), &formula));
            assert_eq!(got, Some(num(expected)), "{what}");
        }
    }
}

#[test]
fn a_criterion_over_every_column_reads_the_columns_that_hold_something() {
    for (formula, expected) in [
        ("=COUNTIF(#,3)", 143.0),
        ("=COUNTIF(#,\">=2\")", 1_715.0),
        ("=COUNTIFS(#,3,#,\"<>x\")", 143.0),
        ("=SUMIF(#,3)", 429.0),
        ("=SUMIF(#,3,#)", 429.0),
        ("=SUMIFS(#,#,\">2\")", 2_574.0),
        ("=AVERAGEIF(#,\">2\")", 2_574.0 / 572.0),
        ("=MAXIFS(#,#,\"<5\")", 4.0),
        ("=MINIFS(#,#,\">3\")", 4.0),
    ] {
        for range in ["Sheet1!A:XFD", "Sheet1!A1:XFD1048576", "Sheet1!1:1000"] {
            let formula = formula.replace('#', range);
            let what = formula.clone();
            let got = within_limit(&what, move || answer(&mut sheet(1_000), &formula));
            assert_eq!(got, Some(num(expected)), "{what}");
        }
    }
}

#[test]
fn a_range_over_every_column_reads_a_long_sheet_too() {
    for (formula, expected) in [
        ("=SUM(Sheet1!A:XFD)", 539_998.0),
        ("=COUNTA(Sheet1!A:XFD)", 270_000.0),
        ("=MAX(Sheet1!A:XFD)", 6.0),
        ("=COUNTBLANK(Sheet1!A:XFD)", 17_179_599_184.0),
        ("=COUNTIF(Sheet1!A:XFD,3)", 12_857.0),
    ] {
        let got = within_limit(formula, move || answer(&mut sheet(90_000), formula));
        assert_eq!(got, Some(num(expected)), "{formula}");
    }
}

#[test]
fn a_count_over_an_empty_sheet_follows_what_is_typed() {
    let got = within_limit("COUNTIF over an empty sheet", || {
        let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
        e.set_cell_value("Out", 1, 5, LiteralValue::Empty).unwrap();
        let mut seen = vec![answer(&mut e, "=COUNTIF(Sheet1!A:XFD,3)")];
        for (row, col, value) in [(1, 1, 3.0), (40, 9, 3.0), (2, 2, 4.0), (1, 1, 5.0)] {
            e.set_cell_value("Sheet1", row, col, num(value)).unwrap();
            e.evaluate_all().unwrap();
            seen.push(e.get_cell_value("Out", 3, 3));
        }
        seen
    });
    assert_eq!(got, [0.0, 1.0, 2.0, 2.0, 1.0].map(|n| Some(num(n))));
}

#[test]
fn a_name_over_the_whole_sheet_is_not_taken_for_a_small_one() {
    let got = within_limit("a name over the whole sheet", || {
        let mut e = sheet(1_000);
        let id = e.sheet_id("Sheet1").unwrap();
        let corner = |row, col| CellRef::new(id, Coord::from_excel(row, col, true, true));
        e.define_name(
            "All",
            NamedDefinition::Range(RangeRef::new(corner(1, 1), corner(1_048_576, 16_384))),
            NameScope::Workbook,
        )
        .unwrap();
        ["=SUM(All)", "=COUNTIF(All,3)", "=SUMIFS(All,All,\">2\")"].map(|f| answer(&mut e, f))
    });
    assert_eq!(got, [6_003.0, 143.0, 2_574.0].map(|n| Some(num(n))));
}

#[test]
fn database_functions_read_wide_ranges() {
    let got = within_limit("DSUM over every column", || {
        let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
        for (col, (head, x, y)) in [("Kind", 1.0, 2.0), ("Amount", 10.0, 20.0)]
            .into_iter()
            .enumerate()
        {
            let col = col as u32 + 1;
            e.set_cell_value("Sheet1", 1, col, LiteralValue::Text(head.into()))
                .unwrap();
            e.set_cell_value("Sheet1", 2, col, num(x)).unwrap();
            e.set_cell_value("Sheet1", 3, col, num(y)).unwrap();
        }
        e.set_cell_value("Out", 10, 1, LiteralValue::Text("Kind".into()))
            .unwrap();
        e.set_cell_value("Out", 11, 1, num(2.0)).unwrap();
        answer(&mut e, "=DSUM(Sheet1!A1:XFD3,\"Amount\",Out!A10:XFD11)")
    });
    assert_eq!(got, Some(num(20.0)));
}
