//! Each `RAND` / `RANDBETWEEN` call of a formula draws its own number, and an evaluation draws
//! the same numbers whatever its thread drew before.

use crate::engine::{Engine, EvalConfig};
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

fn evaluated(formulas: &[&str]) -> Engine<TestWorkbook> {
    crate::builtins::load_builtins();
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (i, formula) in formulas.iter().enumerate() {
        engine
            .set_cell_formula("Sheet1", i as u32 + 1, 1, parse(formula).expect("parse"))
            .expect("set formula");
    }
    engine.evaluate_all().expect("evaluate");
    engine
}

fn number(engine: &Engine<TestWorkbook>, row: u32, col: u32) -> f64 {
    match engine.get_cell_value("Sheet1", row, col) {
        Some(LiteralValue::Number(n)) => n,
        Some(LiteralValue::Int(n)) => n as f64,
        other => panic!("row {row} column {col} holds {other:?}"),
    }
}

#[test]
fn two_calls_of_one_formula_draw_two_numbers() {
    let engine = evaluated(&[
        "=RAND()-RAND()",
        "=RANDBETWEEN(1,1000000000)-RANDBETWEEN(1,1000000000)",
    ]);
    assert_ne!(number(&engine, 1, 1), 0.0);
    assert_ne!(number(&engine, 2, 1), 0.0);
}

#[test]
fn each_call_of_a_lambda_draws_its_own_number() {
    let engine = evaluated(&["=MAKEARRAY(3,1,LAMBDA(r,c,RAND()))"]);
    let drawn: Vec<f64> = (1..=3).map(|row| number(&engine, row, 1)).collect();
    assert!(
        drawn[0] != drawn[1] && drawn[1] != drawn[2] && drawn[0] != drawn[2],
        "{drawn:?}"
    );
}

#[test]
fn a_second_evaluation_draws_what_the_first_drew() {
    // One workbook of one cell, so that nothing else draws between the two on this thread.
    let formula = ["=RAND()-RAND()"];
    let first = number(&evaluated(&formula), 1, 1);
    assert_eq!(number(&evaluated(&formula), 1, 1), first);
}
