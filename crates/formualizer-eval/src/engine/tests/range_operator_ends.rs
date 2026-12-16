//! A range whose end is a reference-returning call or a defined name
//! (rowsncolumns/spreadsheet#2656): `A1:OFFSET(A1,0,1)`, `A1:INDEX(B1:B3,3)`,
//! `A1:Last`, `First:Last`, and ends that name the formula's own sheet on one
//! side only. Excel reads each as the rectangle spanning both ends, and a
//! formula over it follows every cell of that rectangle.

use crate::engine::named_range::{NameScope, NamedDefinition};
use crate::engine::{Engine, EvalConfig};
use crate::reference::{CellRef, Coord};
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

fn engine() -> Engine<TestWorkbook> {
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    // A1:B3 = 10 20 / 1 2 / 3 4
    for (row, col, v) in [
        (1, 1, 10.0),
        (1, 2, 20.0),
        (2, 1, 1.0),
        (2, 2, 2.0),
        (3, 1, 3.0),
        (3, 2, 4.0),
    ] {
        engine
            .set_cell_value("Sheet1", row, col, LiteralValue::Number(v))
            .unwrap();
    }
    engine
}

fn name_cell(engine: &mut Engine<TestWorkbook>, name: &str, row: u32, col: u32) {
    let sheet = engine.sheet_id("Sheet1").unwrap();
    let cell = CellRef::new(sheet, Coord::from_excel(row, col, true, true));
    engine
        .define_name(name, NamedDefinition::Cell(cell), NameScope::Workbook)
        .unwrap();
}

fn set(engine: &mut Engine<TestWorkbook>, row: u32, col: u32, f: &str) {
    engine
        .set_cell_formula("Sheet1", row, col, parse(f).expect("parse"))
        .expect("set formula");
}

fn value(engine: &Engine<TestWorkbook>, row: u32, col: u32) -> LiteralValue {
    engine.get_cell_value("Sheet1", row, col).unwrap()
}

fn assert_num(engine: &Engine<TestWorkbook>, row: u32, col: u32, expected: f64, what: &str) {
    match value(engine, row, col) {
        LiteralValue::Number(n) => assert_eq!(n, expected, "{what}"),
        LiteralValue::Int(i) => assert_eq!(i as f64, expected, "{what}"),
        other => panic!("{what}: expected {expected}, got {other:?}"),
    }
}

#[test]
fn an_unqualified_range_ends_in_a_call() {
    let mut e = engine();
    set(&mut e, 1, 5, "=SUM(A1:OFFSET(A1,0,1))");
    set(&mut e, 2, 5, "=SUM(A1:INDEX(B1:B3,3))");
    set(&mut e, 3, 5, "=SUM(Sheet1!A1:OFFSET(Sheet1!A1,0,1,1,1))");
    set(&mut e, 4, 5, "=SUM(OFFSET(A1,0,0):B1)");
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 30.0, "A1:OFFSET(A1,0,1)");
    assert_num(&e, 2, 5, 40.0, "A1:INDEX(B1:B3,3)");
    assert_num(&e, 3, 5, 30.0, "Sheet1!A1:OFFSET(Sheet1!A1,0,1,1,1)");
    assert_num(&e, 4, 5, 30.0, "OFFSET(A1,0,0):B1");
}

#[test]
fn a_range_ends_in_a_defined_name() {
    let mut e = engine();
    name_cell(&mut e, "First", 1, 1);
    name_cell(&mut e, "Last", 3, 2);
    set(&mut e, 1, 5, "=SUM(A1:Last)");
    set(&mut e, 2, 5, "=SUM(First:Last)");
    set(&mut e, 3, 5, "=SUM(First:B1)");
    set(&mut e, 4, 5, "=SUM(Sheet1!A1:Last)");
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 40.0, "A1:Last");
    assert_num(&e, 2, 5, 40.0, "First:Last");
    assert_num(&e, 3, 5, 30.0, "First:B1");
    assert_num(&e, 4, 5, 40.0, "Sheet1!A1:Last");
}

#[test]
fn one_end_names_the_formulas_own_sheet() {
    let mut e = engine();
    set(&mut e, 1, 5, "=SUM(Sheet1!A1:INDEX(B1:B3,3))");
    set(&mut e, 2, 5, "=SUM(A1:INDEX(Sheet1!B1:B3,3))");
    set(&mut e, 3, 5, "=SUM(A1:OFFSET(Sheet1!A1,0,1))");
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 40.0, "Sheet1!A1:INDEX(B1:B3,3)");
    assert_num(&e, 2, 5, 40.0, "A1:INDEX(Sheet1!B1:B3,3)");
    assert_num(&e, 3, 5, 30.0, "A1:OFFSET(Sheet1!A1,0,1)");
}

#[test]
fn a_formula_over_a_range_ending_in_index_follows_the_cells_inside_it() {
    let mut e = engine();
    name_cell(&mut e, "Last", 3, 2);
    set(&mut e, 1, 5, "=SUM(Sheet1!A1:INDEX(Sheet1!B1:B3,3))");
    set(&mut e, 2, 5, "=SUM(A1:INDEX(B1:B3,3))");
    set(&mut e, 3, 5, "=SUM(A1:Last)");
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 40.0, "before");

    // A2 is inside A1:B3 and is no operand of either end.
    e.set_cell_value("Sheet1", 2, 1, LiteralValue::Number(101.0))
        .unwrap();
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 140.0, "qualified ends, after A2 changed");
    assert_num(&e, 2, 5, 140.0, "unqualified ends, after A2 changed");
    assert_num(&e, 3, 5, 140.0, "name end, after A2 changed");
}

#[test]
fn a_range_ending_in_a_name_follows_the_name_to_its_new_cell() {
    let mut e = engine();
    name_cell(&mut e, "Last", 1, 2);
    set(&mut e, 1, 5, "=SUM(A1:Last)");
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 30.0, "A1:Last, Last = B1");

    let sheet = e.sheet_id("Sheet1").unwrap();
    let b3 = CellRef::new(sheet, Coord::from_excel(3, 2, true, true));
    e.update_name("Last", NamedDefinition::Cell(b3), NameScope::Workbook)
        .unwrap();
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 40.0, "A1:Last, Last = B3");

    // A2 is inside A1:B3 only since the name moved.
    e.set_cell_value("Sheet1", 2, 1, LiteralValue::Number(101.0))
        .unwrap();
    e.evaluate_all().unwrap();
    assert_num(&e, 1, 5, 140.0, "after A2 changed");
}

#[test]
fn formulas_loaded_in_a_batch_follow_the_cells_inside_the_range() {
    use crate::engine::{FormulaIngestBatch, FormulaIngestRecord};
    use std::sync::Arc;

    let mut e = engine();
    name_cell(&mut e, "Last", 3, 2);
    let formulas = [
        "=SUM(A1:INDEX(B1:B3,3))",
        "=SUM(A1:Last)",
        "=SUM(A1:INDEX(B1:B3,3))+0",
        "=SUM(INDEX(A1:A3,1):INDEX(B1:B3,3))",
    ];
    let records = formulas
        .iter()
        .enumerate()
        .map(|(i, formula)| {
            let ast_id = e.intern_formula_ast(&parse(formula).unwrap());
            FormulaIngestRecord::new(i as u32 + 1, 5, ast_id, Some(Arc::<str>::from(*formula)))
        })
        .collect();
    e.ingest_formula_batches(vec![FormulaIngestBatch::new("Sheet1", records)])
        .unwrap();
    e.evaluate_all().unwrap();
    for (i, formula) in formulas.iter().enumerate() {
        assert_num(&e, i as u32 + 1, 5, 40.0, formula);
    }

    e.set_cell_value("Sheet1", 2, 1, LiteralValue::Number(101.0))
        .unwrap();
    e.evaluate_all().unwrap();
    for (i, formula) in formulas.iter().enumerate() {
        assert_num(&e, i as u32 + 1, 5, 140.0, formula);
    }
}
