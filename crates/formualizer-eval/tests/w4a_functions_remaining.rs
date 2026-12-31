//! rowsncolumns/spreadsheet#546 W4-A (A-14, E-41): the remaining function-semantics gaps.
//!
//! - `FORECAST.ETS` / `.CONFINT` / `.SEASONALITY` / `.STAT` were `#NAME?`. How they take their
//!   arguments is here; the numbers are held to Excel's own in `answers_as_excel.rs`.
//! - A call with too few arguments (`SUM()`, `IF(1)`, `COUNT()`, `VLOOKUP(1)`) is `#N/A` in both
//!   engines — Excel refuses to enter such a formula, Google Sheets and the JS engine evaluate a
//!   stored one to `#N/A` — instead of `0` / `#VALUE!`.

use formualizer_common::{ExcelErrorKind, LiteralValue};
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

/// (values, timeline) laid out in A1:A{n} / B1:B{n}.
fn series(name: &str) -> (Vec<f64>, Vec<f64>) {
    match name {
        "linear" => (
            (1..=10).map(|i| i as f64 * 10.0).collect(),
            (1..=10).map(|i| i as f64).collect(),
        ),
        "seasonal" => (
            [10.0, 30.0, 20.0, 40.0]
                .iter()
                .copied()
                .cycle()
                .take(12)
                .collect(),
            (1..=12).map(|i| i as f64).collect(),
        ),
        other => panic!("unknown series {other}"),
    }
}

fn engine_with_series(name: &str) -> Engine<TestWorkbook> {
    let (ys, xs) = series(name);
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (i, (y, x)) in ys.iter().zip(&xs).enumerate() {
        let row = i as u32 + 1;
        e.set_cell_value("Sheet1", row, 1, LiteralValue::Number(*y))
            .unwrap();
        e.set_cell_value("Sheet1", row, 2, LiteralValue::Number(*x))
            .unwrap();
    }
    e
}

fn eval_in(e: &mut Engine<TestWorkbook>, formula: &str) -> LiteralValue {
    e.set_cell_formula("Sheet1", 1, 5, parse(formula).unwrap())
        .unwrap();
    e.evaluate_all().unwrap();
    e.get_cell_value("Sheet1", 1, 5).expect("value")
}

fn eval(formula: &str) -> LiteralValue {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    eval_in(&mut e, formula)
}

fn as_num(v: &LiteralValue, formula: &str) -> f64 {
    match v {
        LiteralValue::Number(n) => *n,
        LiteralValue::Int(i) => *i as f64,
        other => panic!("{formula}: expected a number, got {other:?}"),
    }
}

fn assert_error(v: LiteralValue, kind: ExcelErrorKind, formula: &str) {
    match v {
        LiteralValue::Error(e) => assert_eq!(e.kind, kind, "{formula}: {e:?}"),
        other => panic!("{formula}: expected {kind:?}, got {other:?}"),
    }
}

#[test]
fn forecast_ets_seasonality_defaults_to_auto_detection() {
    let mut e = engine_with_series("seasonal");
    let mut next = |seasonality: &str| {
        let formula = format!("=FORECAST.ETS(13,A1:A12,B1:B12{seasonality})");
        as_num(&eval_in(&mut e, &formula), &formula)
    };
    // Excel's answers. Left out, skipped and 1 all mean the season it finds: two steps in this
    // history, though the whole of it repeats after four. 0 is none.
    for (seasonality, excel) in [
        ("", 17.298579433529262),
        (",1", 17.298579433529262),
        (",,1,1", 17.298579433529262),
        (",2", 17.298579433529262),
        (",4", 10.0),
        (",0", 30.648790896465115),
    ] {
        let here = next(seasonality);
        assert!((here - excel).abs() < 1e-9, "{seasonality}: {here}");
    }
    let period = eval_in(&mut e, "=FORECAST.ETS.SEASONALITY(A1:A12,B1:B12)");
    assert_eq!(as_num(&period, "seasonality"), 2.0);
}

#[test]
fn forecast_ets_accepts_inline_arrays_and_unsorted_timelines() {
    let mut e = engine_with_series("linear");
    let from_cells = as_num(
        &eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,0)"),
        "cells",
    );
    let from_arrays = as_num(
        &eval("=FORECAST.ETS(11,{10;20;30;40;50;60;70;80;90;100},{1;2;3;4;5;6;7;8;9;10},0)"),
        "arrays",
    );
    assert_eq!(from_cells, from_arrays);
    // The timeline is sorted before fitting.
    let shuffled = as_num(
        &eval("=FORECAST.ETS(11,{100;10;20;30;40;50;60;70;80;90},{10;1;2;3;4;5;6;7;8;9},0)"),
        "shuffled",
    );
    assert_eq!(shuffled, from_arrays);
    // Non-numeric pairs are skipped; blanks in the range don't break the length check.
    let mut e = engine_with_series("linear");
    e.set_cell_value("Sheet1", 4, 1, LiteralValue::Text("n/a".into()))
        .unwrap();
    let with_gap = eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,0)");
    as_num(&with_gap, "gap");
    let with_blank_rows = eval_in(&mut e, "=FORECAST.ETS(11,A1:A12,B1:B12,0)");
    assert_eq!(with_blank_rows, with_gap);
}

#[test]
fn forecast_ets_error_kinds() {
    let mut e = engine_with_series("linear");
    // Mismatched series sizes are #N/A and fewer than two numeric pairs #DIV/0!; three points fit
    // (rowsncolumns/spreadsheet#642 B-01: Excel has no four-point floor).
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B9)"),
        ExcelErrorKind::Na,
        "sizes",
    );
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(30,A20:A21,B20:B21)"),
        ExcelErrorKind::Div,
        "no numeric pairs",
    );
    let three = as_num(
        &eval_in(&mut e, "=FORECAST.ETS(4,A1:A3,B1:B3)"),
        "three points",
    );
    assert!(
        (three - 40.0).abs() < 1e-9,
        "three points of 10,20,30 → 40: {three}"
    );
    // A target inside the history is counted back from its end; one before it is #NUM!.
    let inside = eval_in(&mut e, "=FORECAST.ETS(3,A1:A10,B1:B10)");
    assert!((as_num(&inside, "in-history target") - 30.0).abs() < 1e-9);
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(0,A1:A10,B1:B10)"),
        ExcelErrorKind::Num,
        "a target before the history",
    );
    // A season longer than the history can show is none: 8760 is only what Excel's help names.
    let long = eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,8761)");
    assert!((as_num(&long, "a long season") - 110.0).abs() < 1e-9);
    // A negative seasonality, data_completion outside {0,1}, aggregation outside 1..=7.
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,-1)"),
        ExcelErrorKind::Num,
        "negative seasonality",
    );
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,1,2)"),
        ExcelErrorKind::Num,
        "data_completion",
    );
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,1,1,8)"),
        ExcelErrorKind::Num,
        "aggregation",
    );
    // CONFINT's confidence level runs from 0, which leaves no width, up to but not 1.
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS.CONFINT(11,A1:A10,B1:B10,1)"),
        ExcelErrorKind::Num,
        "confidence 1",
    );
    let none = eval_in(&mut e, "=FORECAST.ETS.CONFINT(11,A1:A10,B1:B10,0)");
    assert_eq!(as_num(&none, "confidence 0"), 0.0);
    // STAT's statistic_type is 1..=8.
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS.STAT(A1:A10,B1:B10,9)"),
        ExcelErrorKind::Num,
        "stat 9",
    );
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS.STAT(A1:A10,B1:B10,0)"),
        ExcelErrorKind::Num,
        "stat 0",
    );
    // A text target is #VALUE!; an error in the series propagates.
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(\"soon\",A1:A10,B1:B10)"),
        ExcelErrorKind::Value,
        "text target",
    );
    e.set_cell_formula("Sheet1", 5, 1, parse("=1/0").unwrap())
        .unwrap();
    assert_error(
        eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10)"),
        ExcelErrorKind::Div,
        "error in series",
    );
}

#[test]
fn too_few_arguments_is_na_like_the_js_engine_and_sheets() {
    for formula in [
        "=SUM()",
        "=COUNT()",
        "=IF(1)",
        "=VLOOKUP(1)",
        "=AVERAGE()",
        "=FORECAST.ETS(1,A1:A4)",
        "=LET(x)",
        "=LAMBDA()",
    ] {
        assert_error(eval(formula), ExcelErrorKind::Na, formula);
    }
    // One argument is enough for SUM / COUNT; IS-functions catch the value.
    assert_eq!(as_num(&eval("=SUM(2)"), "SUM(2)"), 2.0);
    assert_eq!(as_num(&eval("=COUNT(2)"), "COUNT(2)"), 1.0);
    assert_eq!(eval("=ISNA(SUM())"), LiteralValue::Boolean(true));
    assert_eq!(
        eval("=IFERROR(IF(1),\"bad\")"),
        LiteralValue::Text("bad".into())
    );
}

// ───────────── W4-A follow-up (review of rowsncolumns/spreadsheet#609) ─────────────

/// An error anywhere in `values` or `timeline` is the result (`series_number` propagates it; the
/// JS engine skipped the pair and forecast from the remaining points). Text and blanks are skipped.
#[test]
fn forecast_ets_family_propagates_an_error_in_the_series() {
    let mut e = engine_with_series("linear");
    e.set_cell_formula("Sheet1", 5, 1, parse("=1/0").unwrap())
        .unwrap();
    for formula in [
        "=FORECAST.ETS(11,A1:A10,B1:B10)",
        "=FORECAST.ETS.CONFINT(11,A1:A10,B1:B10)",
        "=FORECAST.ETS.SEASONALITY(A1:A10,B1:B10)",
        "=FORECAST.ETS.STAT(A1:A10,B1:B10,1)",
        // …and in the timeline.
        "=FORECAST.ETS(11,B1:B10,A1:A10)",
    ] {
        assert_error(eval_in(&mut e, formula), ExcelErrorKind::Div, formula);
    }
    // A text entry in the series is skipped, not an error.
    e.set_cell_value("Sheet1", 5, 1, LiteralValue::Text("n/a".into()))
        .unwrap();
    let skipped = eval_in(&mut e, "=FORECAST.ETS(11,A1:A10,B1:B10,0)");
    assert!(
        matches!(skipped, LiteralValue::Number(_) | LiteralValue::Int(_)),
        "text is skipped: {skipped:?}"
    );
}

/// C-J17's real defect was in the JS engine's `ROWS` / `COLUMNS`, which rejected every array
/// argument (`ROWS(RANDARRAY(3,2))*10+COLUMNS(RANDARRAY(3,2))` was `#VALUE!`). Pin the Rust
/// engine's shape reporting for arrays, dynamic-array results and scalars — and, new here, that
/// an error argument is the result (`ROWS(NA())` was 1).
#[test]
fn rows_and_columns_report_array_shapes_and_propagate_errors() {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (formula, expected) in [
        ("=ROWS({1,2;3,4})", 2.0),
        ("=COLUMNS({1,2;3,4})", 2.0),
        ("=ROWS(SEQUENCE(3,2))", 3.0),
        ("=COLUMNS(SEQUENCE(3,2))", 2.0),
        ("=ROWS(RANDARRAY(3,2))", 3.0),
        ("=COLUMNS(RANDARRAY(3,2))", 2.0),
        ("=ROWS(SORT(RANDARRAY(3,2)))", 3.0),
        ("=ROWS(RANDARRAY(3,2))*10+COLUMNS(RANDARRAY(3,2))", 32.0),
        ("=ROWS(5)", 1.0),
        ("=COLUMNS(\"x\")", 1.0),
        ("=ROWS(TRUE)", 1.0),
        ("=ROWS(A1)", 1.0),
        ("=ROWS(A1:B3)", 3.0),
        ("=COLUMNS(A1:B3)", 2.0),
    ] {
        assert_eq!(
            as_num(&eval_in(&mut e, formula), formula),
            expected,
            "{formula}"
        );
    }
    assert_error(
        eval_in(&mut e, "=ROWS(NA())"),
        ExcelErrorKind::Na,
        "ROWS(NA())",
    );
    assert_error(
        eval_in(&mut e, "=ROWS(1/0)"),
        ExcelErrorKind::Div,
        "ROWS(1/0)",
    );
    assert_error(
        eval_in(&mut e, "=COLUMNS(#REF!)"),
        ExcelErrorKind::Ref,
        "COLUMNS(#REF!)",
    );
}

/// The too-few-arguments contract beyond the five cases #609 pinned — the JS engine now agrees on
/// each of these (it surfaced `#NAME?`, a parse-level `#ERROR!` or `#VALUE!` before).
#[test]
fn too_few_arguments_contract_covers_lambda_helpers_index_and_criteria_functions() {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for formula in [
        "=LET(x)",
        "=LET(x,1)",
        "=LAMBDA()",
        "=INDEX()",
        "=SUMIF()",
        "=SUMIF(A1:A5)",
        "=COUNTIF(A1:A3)",
        "=COUNTIFS(A1:A3)",
        "=MAP(LAMBDA(v,v))",
        "=MAP(A1:A3)",
        "=BYROW(A1:A3)",
        "=BYCOL(A1:A3)",
        "=MAKEARRAY(2,2)",
    ] {
        assert_error(eval_in(&mut e, formula), ExcelErrorKind::Na, formula);
    }
    // Enough arguments of the wrong kind is a different error: an even LET count / a non-lambda.
    assert_error(
        eval_in(&mut e, "=LET(x,1,2,y)"),
        ExcelErrorKind::Value,
        "LET(x,1,2,y)",
    );
    assert_error(
        eval_in(&mut e, "=REDUCE(0,A1:A3)"),
        ExcelErrorKind::Value,
        "REDUCE(0,A1:A3)",
    );
    // A body-less LAMBDA is a lambda value as the cell result.
    assert_error(
        eval_in(&mut e, "=LAMBDA(x)"),
        ExcelErrorKind::Calc,
        "LAMBDA(x)",
    );
}
