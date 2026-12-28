//! A conditional aggregate, a lookup or `INDEX` reads only the cells it takes a value from, so a
//! cell it passes over may read the result without the two being a circular reference. Excel
//! calculates each of these, with no warning (checked in Excel for Mac after a full rebuild).

use crate::engine::{CycleConfig, CycleDetection, CyclePolicy, Engine, EvalConfig};
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

fn engine() -> Engine<TestWorkbook> {
    let cfg = EvalConfig::default().with_cycle(CycleConfig {
        detection: CycleDetection::Runtime,
        policy: CyclePolicy::Zero,
    });
    Engine::new(TestWorkbook::new(), cfg)
}

/// `(row, col, input)`: a leading `=` is a formula, digits a number, anything else text.
fn evaluate(cells: &[(u32, u32, &str)]) -> Engine<TestWorkbook> {
    let mut engine = engine();
    for &(row, col, input) in cells {
        if input.starts_with('=') {
            let formula = parse(input).expect("parse");
            engine
                .set_cell_formula("Sheet1", row, col, formula)
                .expect("set formula");
        } else {
            let value = input
                .parse::<f64>()
                .map(LiteralValue::Number)
                .unwrap_or_else(|_| LiteralValue::Text(input.to_string()));
            engine
                .set_cell_value("Sheet1", row, col, value)
                .expect("set value");
        }
    }
    engine.evaluate_all().expect("evaluate");
    engine
}

fn num(engine: &Engine<TestWorkbook>, row: u32, col: u32) -> f64 {
    match engine.get_cell_value("Sheet1", row, col) {
        Some(LiteralValue::Number(n)) => n,
        Some(LiteralValue::Int(i)) => i as f64,
        other => panic!("expected number at r{row}c{col}, got {other:?}"),
    }
}

/// `C1="x"`, `D1="y"`, `C2=5`; `B2` aggregates over row 2 where row 1 is "x"; `D2` reads `B2`.
fn criteria_row(formula: &str, result: f64) {
    let engine = evaluate(&[
        (1, 3, "x"),
        (1, 4, "y"),
        (2, 3, "5"),
        (2, 2, formula),
        (2, 4, "=B2+1"),
    ]);
    assert_eq!(num(&engine, 2, 2), result, "{formula}");
    assert_eq!(num(&engine, 2, 4), result + 1.0, "reader of {formula}");
    assert!(engine.last_cycle_cells().is_empty(), "{formula}");
}

#[test]
fn a_conditional_aggregate_does_not_read_the_cells_it_passes_over() {
    criteria_row("=SUMIF(C1:D1,\"x\",C2:D2)", 5.0);
    criteria_row("=SUMIFS(C2:D2,C1:D1,\"x\")", 5.0);
    criteria_row("=AVERAGEIF(C1:D1,\"x\",C2:D2)", 5.0);
    criteria_row("=AVERAGEIFS(C2:D2,C1:D1,\"x\")", 5.0);
    criteria_row("=MAXIFS(C2:D2,C1:D1,\"x\")", 5.0);
    criteria_row("=MINIFS(C2:D2,C1:D1,\"x\")", 5.0);
}

#[test]
fn a_lookup_does_not_read_the_results_it_passes_over() {
    for formula in [
        "=VLOOKUP(\"a\",C1:D2,2,FALSE)",
        "=XLOOKUP(\"a\",C1:C2,D1:D2)",
        "=INDEX(D1:D2,1)",
        "=INDEX(D1:D2,MATCH(\"a\",C1:C2,0))",
    ] {
        // C1="a", D1=7, C2="b", D2 reads the lookup in B5.
        let engine = evaluate(&[
            (1, 3, "a"),
            (1, 4, "7"),
            (2, 3, "b"),
            (5, 2, formula),
            (2, 4, "=B5+1"),
        ]);
        assert_eq!(num(&engine, 5, 2), 7.0, "{formula}");
        assert_eq!(num(&engine, 2, 4), 8.0, "reader of {formula}");
        assert!(engine.last_cycle_cells().is_empty(), "{formula}");
    }
    // HLOOKUP, the same across rows.
    let engine = evaluate(&[
        (1, 3, "a"),
        (2, 3, "7"),
        (1, 4, "b"),
        (5, 2, "=HLOOKUP(\"a\",C1:D2,2,FALSE)"),
        (2, 4, "=B5+1"),
    ]);
    assert_eq!(num(&engine, 5, 2), 7.0);
    assert_eq!(num(&engine, 2, 4), 8.0);
}

#[test]
fn a_cell_that_is_read_is_still_circular() {
    // The matched cell reads the result back.
    let engine = evaluate(&[
        (1, 3, "x"),
        (2, 2, "=SUMIF(C1:C1,\"x\",C2:C2)"),
        (2, 3, "=B2+1"),
    ]);
    assert_eq!(num(&engine, 2, 2), 0.0);
    assert!(!engine.last_cycle_cells().is_empty());
    for formula in [
        "=MAXIFS(D1:D1,C1:C1,\"a\")",
        "=VLOOKUP(\"a\",C1:D1,2,FALSE)",
        "=XLOOKUP(\"a\",C1:C1,D1:D1)",
        "=INDEX(D1:D1,1)",
        "=LOOKUP(\"a\",C1:C1,D1:D1)",
        "=LOOKUP(\"a\",C1:D1)",
    ] {
        let engine = evaluate(&[(1, 3, "a"), (5, 2, formula), (1, 4, "=B5+1")]);
        assert_eq!(num(&engine, 5, 2), 0.0, "{formula}");
        assert!(!engine.last_cycle_cells().is_empty(), "{formula}");
    }
    // Functions that read the whole range keep doing so.
    for formula in ["=SUM(D1:D2)", "=SUMPRODUCT((C1:C2=\"a\")*D1:D2)"] {
        let engine = evaluate(&[(1, 3, "a"), (5, 2, formula), (2, 4, "=B5+1")]);
        assert!(!engine.last_cycle_cells().is_empty(), "{formula}");
    }
}

#[test]
fn whole_columns_read_the_same_cells() {
    for formula in [
        "=SUMIF(C:C,\"a\",D:D)",
        "=SUMIFS(D:D,C:C,\"a\")",
        "=MAXIFS(D:D,C:C,\"a\")",
        "=VLOOKUP(\"a\",C:D,2,FALSE)",
        "=XLOOKUP(\"a\",C:C,D:D)",
        "=LOOKUP(\"a\",C:C,D:D)",
        "=INDEX(D:D,MATCH(\"a\",C:C,0))",
    ] {
        // The row passed over reads the result: no circle.
        let engine = evaluate(&[
            (1, 3, "a"),
            (1, 4, "7"),
            (2, 3, "b"),
            (5, 2, formula),
            (2, 4, "=B5+1"),
        ]);
        assert_eq!(num(&engine, 5, 2), 7.0, "{formula}");
        assert_eq!(num(&engine, 2, 4), 8.0, "reader of {formula}");
        assert!(engine.last_cycle_cells().is_empty(), "{formula}");
        // The matched row reads it: a circle, computed or not when the formula is first read.
        let engine = evaluate(&[(9, 3, "a"), (5, 2, formula), (9, 4, "=B5+1")]);
        assert_eq!(num(&engine, 5, 2), 0.0, "{formula}");
        assert!(!engine.last_cycle_cells().is_empty(), "{formula}");
    }
}

/// Totals under a table that read their own column whole, and each other, as a report sheet does.
/// `E2` and `G2` read rows and columns those totals sit in. Values are Excel's.
#[test]
fn totals_under_a_table_are_not_circular() {
    let mut cells: Vec<(u32, u32, String)> = vec![
        (1, 1, "id".into()),
        (1, 2, "name".into()),
        (1, 3, "value".into()),
    ];
    for i in 1..=8u32 {
        cells.push((i + 1, 1, i.to_string()));
        cells.push((i + 1, 2, format!("n{i}")));
        cells.push((i + 1, 3, (i * 10).to_string()));
    }
    let totals: [(u32, u32, &str, f64); 9] = [
        (11, 3, "=SUMIF(A:A,\">2\",C:C)", 330.0),
        (12, 3, "=INDEX(C:C,MATCH(\"n2\",B:B,0))", 20.0),
        (13, 3, "=XLOOKUP(\"n2\",B:B,C:C)", 20.0),
        (14, 3, "=AVERAGEIF(B:B,\"n*\",C:C)", 45.0),
        (15, 3, "=MAXIFS(C:C,B:B,\"n*\")", 80.0),
        (16, 3, "=LOOKUP(\"n4\",B:B,C:C)", 40.0),
        (17, 3, "=SUMIFS(C:C,B:B,\"n*\")", 360.0),
        (2, 5, "=VLOOKUP(3,A:D,3,FALSE)", 30.0),
        (2, 7, "=HLOOKUP(\"value\",1:3,2,FALSE)", 10.0),
    ];
    for &(row, col, formula, _) in &totals {
        cells.push((row, col, formula.into()));
    }
    let cells: Vec<(u32, u32, &str)> = cells
        .iter()
        .map(|(row, col, input)| (*row, *col, input.as_str()))
        .collect();
    let engine = evaluate(&cells);
    let got: Vec<(&str, f64)> = totals
        .iter()
        .map(|&(row, col, formula, _)| (formula, num(&engine, row, col)))
        .collect();
    let expected: Vec<(&str, f64)> = totals
        .iter()
        .map(|&(_, _, formula, result)| (formula, result))
        .collect();
    assert_eq!(got, expected);
    assert!(engine.last_cycle_cells().is_empty());
}

/// Matched cells that only name the result in a branch they do not take are computed before
/// the total is read, whatever order they sit in, and again when an input changes.
#[test]
fn a_matched_cell_is_computed_before_it_is_read() {
    for (formula, result) in [
        ("=SUMIF(C1:C4,\"a\",D1:D4)", 18.0),
        ("=SUMIFS(D1:D4,C1:C4,\"a\")", 18.0),
        ("=AVERAGEIF(C1:C4,\"a\",D1:D4)", 6.0),
        ("=MAXIFS(D1:D4,C1:C4,\"a\")", 7.0),
        ("=VLOOKUP(\"a\",C1:D4,2,FALSE)", 7.0),
        ("=XLOOKUP(\"a\",C1:C4,D1:D4)", 7.0),
        ("=INDEX(D1:D4,1)", 7.0),
    ] {
        let mut engine = evaluate(&[
            (1, 5, "4"),
            (1, 3, "a"),
            (2, 3, "b"),
            (3, 3, "a"),
            (4, 3, "a"),
            (5, 2, formula),
            (1, 4, "=IF(FALSE,B5,D3+1)"),
            (2, 4, "=B5+1"),
            (3, 4, "=IF(FALSE,B5,D4+1)"),
            (4, 4, "=IF(FALSE,B5,E1+1)"),
        ]);
        assert_eq!(num(&engine, 5, 2), result, "{formula}");
        assert_eq!(num(&engine, 2, 4), result + 1.0, "reader of {formula}");
        assert!(engine.last_cycle_cells().is_empty(), "{formula}");
        engine
            .set_cell_value("Sheet1", 1, 5, LiteralValue::Number(4.0))
            .expect("set value");
        engine
            .set_cell_value("Sheet1", 1, 5, LiteralValue::Number(10.0))
            .expect("set value");
        engine.evaluate_all().expect("evaluate");
        let fresh = evaluate(&[
            (1, 5, "10"),
            (1, 3, "a"),
            (2, 3, "b"),
            (3, 3, "a"),
            (4, 3, "a"),
            (5, 2, formula),
            (1, 4, "=IF(FALSE,B5,D3+1)"),
            (2, 4, "=B5+1"),
            (3, 4, "=IF(FALSE,B5,D4+1)"),
            (4, 4, "=IF(FALSE,B5,E1+1)"),
        ]);
        assert_eq!(num(&engine, 5, 2), num(&fresh, 5, 2), "edited {formula}");
        assert_eq!(num(&engine, 2, 4), num(&fresh, 2, 4), "edited {formula}");
    }
}

/// A table in `A1:C9` with one total under its last column, and `E1:E2` asking for the row "n2".
fn total_under_table(formula: &str, total_row_name: &str) -> (f64, bool) {
    let mut cells: Vec<(u32, u32, String)> = vec![
        (11, 2, total_row_name.into()),
        (1, 1, "id".into()),
        (1, 2, "name".into()),
        (1, 3, "value".into()),
        (1, 5, "name".into()),
        (2, 5, "n2".into()),
        (11, 3, formula.into()),
    ];
    for i in 1..=8u32 {
        cells.push((i + 1, 1, i.to_string()));
        cells.push((i + 1, 2, format!("n{i}")));
        cells.push((i + 1, 3, (i * 10).to_string()));
    }
    let cells: Vec<(u32, u32, &str)> = cells
        .iter()
        .map(|(row, col, input)| (*row, *col, input.as_str()))
        .collect();
    let engine = evaluate(&cells);
    (num(&engine, 11, 3), engine.last_cycle_cells().is_empty())
}

#[test]
fn a_database_function_and_filter_do_not_read_the_rows_they_leave_out() {
    let formulas = [
        ("=DSUM(A:C,\"value\",E1:E2)", 20.0),
        ("=DCOUNT(A:C,\"value\",E1:E2)", 1.0),
        ("=DMAX(A:C,\"value\",E1:E2)", 20.0),
        ("=DGET(A:C,\"value\",E1:E2)", 20.0),
        ("=DAVERAGE(A:C,\"value\",E1:E2)", 20.0),
        ("=DCOUNTA(A:C,\"value\",E1:E2)", 1.0),
        ("=DVARP(A:C,\"value\",E1:E2)", 0.0),
        ("=SUM(FILTER(C:C,B:B=\"n2\"))", 20.0),
        ("=INDEX(FILTER(C:C,B:B=\"n2\"),1)", 20.0),
    ];
    let got: Vec<(&str, (f64, bool))> = formulas
        .iter()
        .map(|&(formula, _)| (formula, total_under_table(formula, "total")))
        .collect();
    let expected: Vec<(&str, (f64, bool))> = formulas
        .iter()
        .map(|&(formula, result)| (formula, (result, true)))
        .collect();
    assert_eq!(got, expected);
    // A total on a row the function takes reads itself.
    for (formula, _) in formulas {
        assert_eq!(total_under_table(formula, "n2"), (0.0, false), "{formula}");
    }
}
