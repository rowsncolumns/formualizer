//! A range whose end is a reference-returning call or a defined name
//! (rowsncolumns/spreadsheet#2656): `A1:OFFSET(A1,0,1)`, `A1:INDEX(B1:B3,3)`,
//! `A1:Last`, `First:Last`, and ends that name the formula's own sheet on one
//! side only. Excel reads each as the rectangle spanning both ends, and a
//! formula over it follows every cell of that rectangle.

use crate::engine::named_range::{NameScope, NamedDefinition};
use crate::engine::{Engine, EvalConfig};
use crate::reference::{CellRef, Coord, RangeRef};
use crate::test_workbook::TestWorkbook;
use formualizer_common::{ExcelErrorKind, LiteralValue};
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

#[test]
fn a_range_ends_in_a_function_that_picks_a_reference() {
    let mut e = engine();
    let formulas = [
        ("=SUM(A1:CHOOSE(2,B1,B3))", 40.0),
        ("=SUM(A1:IF(A1>5,B3,B1))", 40.0),
        ("=SUM(A1:IF(A1>5,CHOOSE(1,B3),B1))", 40.0),
        ("=SUM(XLOOKUP(10,A1:A3,A1:A3):XLOOKUP(3,A1:A3,B1:B3))", 40.0),
        ("=SUM(A1:XLOOKUP(3,A:A,B:B))", 40.0),
        ("=SUM(A1:XLOOKUP(99,A1:A3,B1:B3,B3))", 40.0),
        ("=SUM(A1:XLOOKUP(3,A1:A3,A1:B3))", 40.0),
    ];
    for (i, (formula, _)) in formulas.iter().enumerate() {
        set(&mut e, i as u32 + 1, 5, formula);
    }
    set(&mut e, 1, 6, "=SUM(A1:XLOOKUP(99,A1:A3,B1:B3))");
    set(&mut e, 2, 6, "=SUM(A1:CHOOSE(3,B1,B3))");
    e.evaluate_all().unwrap();
    for (i, (formula, expected)) in formulas.iter().enumerate() {
        assert_num(&e, i as u32 + 1, 5, *expected, formula);
    }
    for (row, kind) in [(1, ExcelErrorKind::Na), (2, ExcelErrorKind::Value)] {
        match value(&e, row, 6) {
            LiteralValue::Error(error) => assert_eq!(error.kind, kind),
            other => panic!("row {row}: expected an error, got {other:?}"),
        }
    }

    // B2 is inside A1:B3 and is an operand of no end that names single cells.
    e.set_cell_value("Sheet1", 2, 2, LiteralValue::Number(102.0))
        .unwrap();
    e.evaluate_all().unwrap();
    for (i, (formula, expected)) in formulas.iter().enumerate() {
        assert_num(&e, i as u32 + 1, 5, expected + 100.0, formula);
    }
}

fn put(engine: &mut Engine<TestWorkbook>, row: u32, col: u32, v: f64) {
    engine
        .set_cell_value("Sheet1", row, col, LiteralValue::Number(v))
        .unwrap();
    engine.evaluate_all().unwrap();
}

fn table_range(engine: &Engine<TestWorkbook>, rows: (u32, u32), col: u32) -> RangeRef {
    let sheet = engine.sheet_id("Sheet1").unwrap();
    RangeRef::new(
        CellRef::new(sheet, Coord::from_excel(rows.0, col, true, true)),
        CellRef::new(sheet, Coord::from_excel(rows.1, col, true, true)),
    )
}

/// `A:5` is column A to row 5: rows 1 to 5 of every column in use. `5:A` is from A5 down. A
/// formula over either follows every cell of what it reads, not the one line its text names
/// (rowsncolumns/spreadsheet#2679).
#[test]
fn a_column_beside_a_row_follows_the_rectangle_it_reads() {
    let mut e = engine();
    put(&mut e, 5, 5, 5.0);
    set(&mut e, 8, 7, "=SUM(A:5)");
    set(&mut e, 9, 7, "=SUM(5:A)");
    e.evaluate_all().unwrap();
    assert_num(&e, 8, 7, 45.0, "A:5");
    assert_num(&e, 9, 7, 0.0, "5:A");

    put(&mut e, 3, 4, 7.0);
    assert_num(
        &e,
        8,
        7,
        52.0,
        "A:5 after D3, inside the rectangle and outside column A",
    );
    put(&mut e, 4, 5, 100.0);
    assert_num(&e, 8, 7, 152.0, "A:5 after E4");
    put(&mut e, 6, 4, 1000.0);
    assert_num(&e, 8, 7, 152.0, "A:5 after D6, below the rectangle");
    put(&mut e, 3, 1, 10000.0);
    assert_num(&e, 8, 7, 10149.0, "A:5 after A3");

    put(&mut e, 7, 1, 2.0);
    assert_num(&e, 9, 7, 2.0, "5:A after A7");
    put(&mut e, 5, 1, 3.0);
    assert_num(&e, 9, 7, 5.0, "5:A after A5");
    assert_num(&e, 8, 7, 10152.0, "A:5 after A5");
}

/// A range with a table at an end reads the rectangle spanning the table's part and the other
/// end; a formula over it follows every cell inside, and the table's growth
/// (rowsncolumns/spreadsheet#2679).
#[test]
fn a_range_with_a_table_at_an_end_follows_the_rectangle_it_reads() {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    e.set_cell_value("Sheet1", 1, 3, LiteralValue::Text("Amount".into()))
        .unwrap();
    let range = table_range(&e, (1, 2), 3);
    e.define_table("Table1", range, true, vec!["Amount".into()], false)
        .unwrap();
    put(&mut e, 5, 5, 5.0);
    set(&mut e, 7, 1, "=SUM(Table1[Amount]:E5)");
    e.evaluate_all().unwrap();
    assert_num(&e, 7, 1, 5.0, "Table1[Amount]:E5");

    put(&mut e, 5, 4, 7.0);
    assert_num(&e, 7, 1, 12.0, "after D5, inside C2:E5 and in no table");
    put(&mut e, 2, 3, 1.0);
    assert_num(&e, 7, 1, 13.0, "after C2, in the table");

    // The table moves down a row: the range reads C3:E5, then follows a cell of it.
    let range = table_range(&e, (2, 3), 3);
    e.update_table("Table1", range, true, vec!["Amount".into()], false)
        .unwrap();
    e.evaluate_all().unwrap();
    assert_num(&e, 7, 1, 12.0, "the table one row lower");
    put(&mut e, 4, 4, 20.0);
    assert_num(&e, 7, 1, 32.0, "after D4, inside C3:E5");

    // And grows a column to the left: the range reads B3:E5.
    let sheet = e.sheet_id("Sheet1").unwrap();
    let wider = RangeRef::new(
        CellRef::new(sheet, Coord::from_excel(2, 2, true, true)),
        CellRef::new(sheet, Coord::from_excel(3, 3, true, true)),
    );
    e.update_table(
        "Table1",
        wider,
        true,
        vec!["Key".into(), "Amount".into()],
        false,
    )
    .unwrap();
    e.evaluate_all().unwrap();
    put(&mut e, 4, 3, 300.0);
    assert_num(&e, 7, 1, 332.0, "after C4, inside C3:E5");
}
