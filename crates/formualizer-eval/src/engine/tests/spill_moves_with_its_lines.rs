//! An array keeps the cells it fills through a row or column edit.
//!
//! The engine's record of them stayed at the old places. The array answers anew after such an
//! edit, and that answer first empties the cells the array no longer fills: read off the old
//! places, a number typed right under an array was emptied when a row above it was deleted, and
//! one right above it when a row was inserted. `SUM` over the column then left the number out.

use crate::engine::{EvalConfig, eval::Engine};
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

const SHEET: &str = "Sheet1";

/// `(row, column)`, turned where the edit is of columns.
fn place(rows: bool, line: u32, across: u32) -> (u32, u32) {
    if rows { (line, across) } else { (across, line) }
}

/// Numbers on lines 2 to 6 of the first place across, an array of them from line 10 on in the
/// fourth, and a number typed right before it (99) and right after it (55).
fn engine(rows: bool) -> Engine<TestWorkbook> {
    let config = EvalConfig {
        enable_parallel: false,
        ..Default::default()
    };
    let mut engine = Engine::new(TestWorkbook::new(), config);
    let mut number = |line, across, value: i64| {
        let (row, col) = place(rows, line, across);
        engine
            .set_cell_value(SHEET, row, col, LiteralValue::Int(value))
            .unwrap();
    };
    for line in 2..=6 {
        number(line, 1, i64::from(line));
    }
    number(9, 4, 99);
    number(15, 4, 55);
    let (row, col) = place(rows, 10, 4);
    let array = if rows { "=A2:A6*10" } else { "=B1:F1*10" };
    engine
        .set_cell_formula(SHEET, row, col, parse(array).unwrap())
        .unwrap();
    engine.evaluate_all().unwrap();
    engine
}

/// What lines 7 to 17 show in the fourth place across.
fn shown(engine: &Engine<TestWorkbook>, rows: bool) -> String {
    (7..=17)
        .map(|line| {
            let (row, col) = place(rows, line, 4);
            match engine.get_cell_value(SHEET, row, col) {
                Some(LiteralValue::Number(n)) => n.to_string(),
                Some(LiteralValue::Int(i)) => i.to_string(),
                Some(LiteralValue::Error(e)) => e.kind.to_string(),
                _ => "-".to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn what_stands_beside_an_array_stays_through_a_line_edit() {
    for rows in [true, false] {
        let after = |edits: &[(bool, u32)]| {
            let mut engine = engine(rows);
            for &(insert, line) in edits {
                match (insert, rows) {
                    (true, true) => engine.insert_rows(SHEET, line, 1),
                    (true, false) => engine.insert_columns(SHEET, line, 1),
                    (false, true) => engine.delete_rows(SHEET, line, 1),
                    (false, false) => engine.delete_columns(SHEET, line, 1),
                }
                .unwrap();
                engine.evaluate_all().unwrap();
            }
            shown(&engine, rows)
        };
        assert_eq!(after(&[]), "- - 99 20 30 40 50 60 55 - -");
        // A line above everything.
        assert_eq!(after(&[(false, 8)]), "- 99 20 30 40 50 60 55 - - -");
        assert_eq!(after(&[(true, 8)]), "- - - 99 20 30 40 50 60 55 -");
        // A line of the numbers it reads: the array is a cell shorter.
        assert_eq!(after(&[(false, 3)]), "- 99 20 40 50 60 - 55 - - -");
        assert_eq!(
            after(&[(false, 3), (false, 3)]),
            "99 20 50 60 - - 55 - - - -"
        );
        // A line inside the array: it closes up over the gap, or stands where it stood.
        assert_eq!(after(&[(true, 12)]), "- - 99 20 30 40 50 60 - 55 -");
        assert_eq!(
            after(&[(true, 15), (false, 12)]),
            "- - 99 20 30 40 50 60 55 - -"
        );
        // Its own first line: the array goes, and what stood after it stays.
        assert_eq!(after(&[(false, 10)]), "- - 99 - - - - 55 - - -");
        // There and back.
        assert_eq!(after(&[(true, 8), (false, 8)]), after(&[]));
        assert_eq!(after(&[(false, 8), (true, 8)]), after(&[]));
    }
}
