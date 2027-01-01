//! `SUMIF` and `AVERAGEIF` take a third argument smaller than the first from its top left cell
//! at the first one's size: `SUMIF(A1:A5,"a",B1)` adds `B1:B5`. The formula follows every cell
//! it adds, not only the ones it names.

use std::sync::Arc;

use crate::engine::named_range::{NameScope, NamedDefinition};
use crate::engine::{
    Engine, EvalConfig, FormulaIngestBatch, FormulaIngestRecord, FormulaPlaneMode,
};
use crate::reference::{CellRef, Coord, RangeRef};
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

/// A1:A5 and Other!A1:A5 hold a, b, a, b, a; B1:B5 are formulas over C1:C5, which hold 1 to 5.
fn engine(config: EvalConfig) -> Engine<TestWorkbook> {
    let mut engine = Engine::new(TestWorkbook::new(), config);
    engine.add_sheet("Other").unwrap();
    for row in 1..=5u32 {
        let letter = if row % 2 == 1 { "a" } else { "b" };
        for sheet in ["Sheet1", "Other"] {
            engine
                .set_cell_value(sheet, row, 1, LiteralValue::Text(letter.into()))
                .unwrap();
        }
        put(&mut engine, row, 3, f64::from(row));
    }
    engine
}

fn tens(engine: &mut Engine<TestWorkbook>) {
    for row in 1..=5 {
        set(engine, row, 2, &format!("=C{row}*10"));
    }
}

fn put(engine: &mut Engine<TestWorkbook>, row: u32, col: u32, v: f64) {
    engine
        .set_cell_value("Sheet1", row, col, LiteralValue::Number(v))
        .unwrap();
}

fn set(engine: &mut Engine<TestWorkbook>, row: u32, col: u32, f: &str) {
    engine
        .set_cell_formula("Sheet1", row, col, parse(f).expect("parse"))
        .expect("set formula");
}

#[track_caller]
fn shows(engine: &Engine<TestWorkbook>, row: u32, col: u32, expected: f64) {
    match engine.get_cell_value("Sheet1", row, col) {
        Some(LiteralValue::Number(n)) => assert_eq!(n, expected, "R{row}C{col}"),
        Some(LiteralValue::Int(n)) => assert_eq!(n as f64, expected, "R{row}C{col}"),
        other => panic!("R{row}C{col}: expected {expected}, got {other:?}"),
    }
}

const SHORT: [(&str, f64, f64); 8] = [
    ("=SUMIF(A1:A5,\"a\",B1)", 90.0, 1060.0),
    ("=SUMIF(A1:A5,\"a\",B1:B2)", 90.0, 1060.0),
    ("=AVERAGEIF(A1:A5,\"a\",B1)", 30.0, 1060.0 / 3.0),
    ("=SUMIF(Other!A1:A5,\"a\",B1)", 90.0, 1060.0),
    ("=SUMIF(A:A,\"a\",B1)", 90.0, 1060.0),
    // From the second row: the letters of rows 1 to 4 beside the numbers of rows 2 to 5.
    ("=SUMIF(A1:A4,\"b\",B2)", 80.0, 1050.0),
    ("=1+SUMIF(A1:A5,\"a\",B1)", 91.0, 1061.0),
    ("=IF(TRUE,SUMIF(A1:A5,\"a\",B1))", 90.0, 1060.0),
];

#[test]
fn a_short_third_argument_follows_every_cell_it_reads() {
    let mut e = engine(EvalConfig::default());
    for (i, (formula, _, _)) in SHORT.iter().enumerate() {
        set(&mut e, i as u32 + 1, 5, formula);
    }
    e.evaluate_all().unwrap();
    // The formulas it adds are written after it, and then change.
    tens(&mut e);
    e.evaluate_all().unwrap();
    for (i, (_, first, _)) in SHORT.iter().enumerate() {
        shows(&e, i as u32 + 1, 5, *first);
    }
    put(&mut e, 3, 3, 100.0);
    e.evaluate_all().unwrap();
    for (i, (_, _, then)) in SHORT.iter().enumerate() {
        shows(&e, i as u32 + 1, 5, *then);
    }
}

#[test]
fn a_third_argument_of_the_same_size_or_larger_is_read_as_written() {
    let mut e = engine(EvalConfig::default());
    tens(&mut e);
    // Each is below or beside what it reads, where a larger rectangle would be circular.
    set(&mut e, 6, 2, "=SUMIF(A1:A5,\"a\",B1:B5)");
    set(&mut e, 7, 2, "=SUMIF(A1:A5,\"a\",B1)");
    set(&mut e, 1, 5, "=SUMIF(A1:A5,\"a\",B1:D5)");
    set(&mut e, 2, 5, "=SUMIF(A1:A3,\"a\",B1:B5)");
    e.evaluate_all().unwrap();
    shows(&e, 6, 2, 90.0);
    shows(&e, 7, 2, 90.0);
    shows(&e, 1, 5, 90.0);
    shows(&e, 2, 5, 40.0);
}

#[test]
fn formulas_loaded_together_follow_the_cells_too() {
    for mode in [
        FormulaPlaneMode::Off,
        FormulaPlaneMode::AuthoritativeExperimental,
    ] {
        let mut e = engine(EvalConfig::default().with_formula_plane_mode(mode));
        let mut records = Vec::new();
        for row in 1..=150u32 {
            for (col, text) in [
                (5, "=SUMIF($A$1:$A$5,\"a\",$B$1)".to_string()),
                (6, format!("=SUMIF($A$1:$A$5,\"a\",B{row})")),
            ] {
                let id = e.intern_formula_ast(&parse(&text).unwrap());
                records.push(FormulaIngestRecord::new(
                    row,
                    col,
                    id,
                    Some(Arc::<str>::from(text.as_str())),
                ));
            }
        }
        e.ingest_formula_batches(vec![FormulaIngestBatch::new("Sheet1", records)])
            .unwrap();
        tens(&mut e);
        e.evaluate_all().unwrap();
        for row in [1, 2, 150] {
            shows(&e, row, 5, 90.0);
        }
        shows(&e, 1, 6, 90.0);
        shows(&e, 3, 6, 80.0);
        put(&mut e, 3, 3, 100.0);
        e.evaluate_all().unwrap();
        for row in [1, 2, 150] {
            shows(&e, row, 5, 1060.0);
        }
        shows(&e, 1, 6, 1060.0);
        shows(&e, 3, 6, 1050.0);
    }
}

#[test]
fn a_third_argument_that_is_a_name_follows_the_cells_from_it() {
    let mut e = engine(EvalConfig::default());
    let sheet = e.sheet_id("Sheet1").unwrap();
    let at = |row, col| CellRef::new(sheet, Coord::from_excel(row, col, true, true));
    let letters = NamedDefinition::Range(RangeRef::new(at(1, 1), at(5, 1)));
    e.define_name("Letters", letters, NameScope::Workbook)
        .unwrap();
    e.define_name("From", NamedDefinition::Cell(at(1, 3)), NameScope::Workbook)
        .unwrap();
    set(&mut e, 1, 5, "=SUMIF(Letters,\"a\",From)");
    e.evaluate_all().unwrap();
    shows(&e, 1, 5, 9.0);
    tens(&mut e);
    e.update_name("From", NamedDefinition::Cell(at(1, 2)), NameScope::Workbook)
        .unwrap();
    e.evaluate_all().unwrap();
    shows(&e, 1, 5, 90.0);
    put(&mut e, 5, 3, 100.0);
    e.evaluate_all().unwrap();
    shows(&e, 1, 5, 1040.0);
}

#[test]
fn the_cells_it_reads_are_the_same_rows_after_an_insert() {
    let mut e = engine(EvalConfig::default());
    tens(&mut e);
    set(&mut e, 1, 5, "=SUMIF(Other!A1:A5,\"a\",B1)");
    e.evaluate_all().unwrap();
    shows(&e, 1, 5, 90.0);
    // Rows 3 to 5 move down; the letters of the other sheet do not.
    e.insert_rows("Sheet1", 3, 1).unwrap();
    e.evaluate_all().unwrap();
    shows(&e, 1, 5, 10.0 + 40.0);
    put(&mut e, 3, 2, 7.0);
    e.evaluate_all().unwrap();
    shows(&e, 1, 5, 10.0 + 7.0 + 40.0);
}
