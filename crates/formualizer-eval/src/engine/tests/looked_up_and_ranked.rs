//! `LOOKUP` with a block of several rows and columns beside its result vector, and the ranks:
//! every answer below is Excel's.

use crate::engine::{Engine, EvalConfig};
use crate::test_workbook::TestWorkbook;
use formualizer_common::{ExcelErrorKind, LiteralValue};
use formualizer_parse::parser::parse;

/// What `formula` answers over 5, -5, 0.05, 1.5, 46024, 9, 5 in D1:D7 and their doubles in E1:E7.
fn answer(formula: &str) -> Result<f64, ExcelErrorKind> {
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (row, n) in (1..).zip([5.0, -5.0, 0.05, 1.5, 46024.0, 9.0, 5.0]) {
        for (col, n) in [(4, n), (5, n * 2.0)] {
            engine
                .set_cell_value("Sheet1", row, col, LiteralValue::Number(n))
                .unwrap();
        }
    }
    engine
        .set_cell_formula("Sheet1", 1, 1, parse(formula).expect("parse"))
        .expect("set formula");
    engine.evaluate_all().unwrap();
    match engine.get_cell_value("Sheet1", 1, 1) {
        Some(LiteralValue::Number(n)) => Ok(n),
        Some(LiteralValue::Int(n)) => Ok(n as f64),
        Some(LiteralValue::Error(e)) => Err(e.kind),
        other => panic!("{formula}: {other:?}"),
    }
}

const TALL: &str = "{1,9;2,8;3,7;4,6}";
const WIDE: &str = "{1,2,3,4;9,8,7,6}";
const SQUARE: &str = "{1,7,13;2,8,14;3,9,15}";

#[test]
fn a_block_is_searched_in_its_first_column_or_in_its_first_row_when_it_is_wider_than_tall() {
    for (block, needle, expected) in [
        (TALL, "2", 20.0),
        (TALL, "2.5", 20.0),
        (TALL, "9", 40.0),
        (WIDE, "3", 30.0),
        (WIDE, "8", 40.0),
        (SQUARE, "2", 20.0),
        (SQUARE, "14", 30.0),
    ] {
        for results in ["{10;20;30;40}", "{10,20,30,40}"] {
            let formula = format!("=LOOKUP({needle},{block},{results})");
            assert_eq!(answer(&formula), Ok(expected), "{formula}");
        }
    }
    // D5:E6 is as wide as it is tall: 46024 and 9 are searched, not 46024 and 92048.
    assert_eq!(answer("=LOOKUP(60000,D5:E6,D1:D2)"), Ok(-5.0));
    assert_eq!(answer("=LOOKUP(0.5,D1:E3,E1:E3)"), Ok(0.1));
}

#[test]
fn a_result_is_one_row_or_one_column() {
    for formula in [
        "=LOOKUP(2,{1;2;3},{10,11;20,21;30,31})",
        "=LOOKUP(2,{1,2,3},{10,11;20,21;30,31})",
        "=LOOKUP(1,{1;2;3;4},D1:E4)",
        "=LOOKUP(3,{1;2;3;4},{10;20})",
        "=LOOKUP(3,{1,2,3,4},{10,20})",
        "=LOOKUP(3,{1,2,3,4},10)",
        "=LOOKUP(0,{1,9;2,8;3,7},{10;20;30})",
    ] {
        assert_eq!(answer(formula), Err(ExcelErrorKind::Na), "{formula}");
    }
}

#[test]
fn a_rank_is_that_of_the_same_number_to_the_last_bit() {
    for (number, order, rank, shared) in [
        ("5", "", 3.0, 3.5),
        ("5", ",1", 4.0, 4.5),
        ("46024", ",0", 1.0, 1.0),
        ("5*(1+2^-53)", "", 3.0, 3.5),
    ] {
        for (name, expected) in [("RANK", rank), ("RANK.EQ", rank), ("RANK.AVG", shared)] {
            let formula = format!("={name}({number},D1:D7{order})");
            assert_eq!(answer(&formula), Ok(expected), "{formula}");
        }
    }
    for number in ["5*(1+2^-52)", "0.05*(1+2^-52)", "0.3-0.1-0.15", "4"] {
        for name in ["RANK", "RANK.EQ", "RANK.AVG"] {
            let formula = format!("={name}({number},D1:D7)");
            assert_eq!(answer(&formula), Err(ExcelErrorKind::Na), "{formula}");
        }
    }
}

#[test]
fn a_mode_and_a_percent_rank_tell_numbers_apart_to_the_last_bit() {
    for (formula, expected) in [
        ("=MODE.SNGL(1+2^-52*{0,1,2,2})", Ok(1.0 + 2f64.powi(-51))),
        ("=MODE.SNGL(1+2^-52*{0,1})", Err(ExcelErrorKind::Na)),
        ("=MODE(1+2^-52*{0,1,1,0,0})", Ok(1.0)),
        ("=ROWS(MODE.MULT(1+2^-52*{0,0,1,1}))", Ok(2.0)),
        ("=MODE(1+1E-12*{0,1,1,0,0})", Ok(1.0)),
        ("=PERCENTRANK({1,2,3,4},1+2^-52)", Ok(0.0)),
        ("=PERCENTRANK({1,2,3,4},1+2^-52,17)", Ok(7e-17)),
        ("=PERCENTRANK({1,2,3,4},2*(1+2^-52))", Ok(0.333)),
        ("=PERCENTRANK({1,2,3,4},3-2^-50)", Ok(0.666)),
        ("=PERCENTRANK({1,2,3,4},4)", Ok(1.0)),
        ("=PERCENTRANK.EXC({1,2,3,4},1+2^-52)", Ok(0.2)),
        ("=PERCENTRANK.EXC({1,2,3,4},2*(1+2^-52))", Ok(0.4)),
        ("=PERCENTRANK.EXC({1,2,3,4},3-2^-50)", Ok(0.6)),
        ("=PERCENTRANK.EXC({1,2,3,4},4)", Ok(0.8)),
    ] {
        assert_eq!(answer(formula), expected, "{formula}");
    }
}
