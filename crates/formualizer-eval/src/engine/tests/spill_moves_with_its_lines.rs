//! An array keeps the cells it fills through a row or column edit.
//!
//! The engine's record of them stayed at the old places. The array answers anew after such an
//! edit, and that answer first empties the cells the array no longer fills: read off the old
//! places, a number typed right under an array was emptied when a row above it was deleted, and
//! one right above it when a row was inserted. `SUM` over the column then left the number out.

use crate::engine::graph::editor::undo_engine::UndoEngine;
use crate::engine::{EditorError, EvalConfig, eval::Engine};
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

/// Two arrays one under the other and a number typed under the second: cells that one filled
/// before the edit are the other's after it, and the number stands where the second reached.
fn stacked_arrays() -> Engine<TestWorkbook> {
    let config = EvalConfig {
        enable_parallel: false,
        ..Default::default()
    };
    let mut engine = Engine::new(TestWorkbook::new(), config);
    for (row, col, formula) in [
        (4, 1, "=SEQUENCE(3)"),
        (7, 1, "=SEQUENCE(3,1,10)"),
        (1, 3, "=SUM(A1:A12)"),
    ] {
        engine
            .set_cell_formula(SHEET, row, col, parse(formula).unwrap())
            .unwrap();
    }
    engine
        .set_cell_value(SHEET, 10, 1, LiteralValue::Int(55))
        .unwrap();
    engine.evaluate_all().unwrap();
    engine
}

/// What A2 to A13 and C1 show.
fn stacked(engine: &Engine<TestWorkbook>) -> String {
    (2..=13)
        .map(|row| (row, 1))
        .chain([(1, 3)])
        .map(|(row, col)| match engine.get_cell_value(SHEET, row, col) {
            Some(LiteralValue::Number(n)) => n.to_string(),
            Some(LiteralValue::Int(i)) => i.to_string(),
            Some(LiteralValue::Error(e)) => e.kind.to_string(),
            _ => "-".to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

const STACKED: &str = "- - 1 2 3 10 11 12 55 - - - 94";

/// The line `at` is inside the first array, before everything or inside the second.
#[test]
fn an_edit_that_fails_leaves_the_arrays_where_they_were() {
    for at in [2, 5, 8, 10] {
        let mut engine = stacked_arrays();
        let failed = engine.action_atomic("insert", |edit| -> Result<(), EditorError> {
            edit.insert_rows(SHEET, at, 1)?;
            Err(EditorError::TransactionFailed {
                reason: "on purpose".to_string(),
            })
        });
        assert!(failed.is_err());
        assert_eq!(stacked(&engine), STACKED, "line {at}");
        engine.evaluate_all().unwrap();
        assert_eq!(stacked(&engine), STACKED, "line {at}, answered anew");
    }
}

#[test]
fn arrays_go_back_and_forth_with_an_edit_undone_and_redone() {
    for (at, inserted) in [
        (2, "- - - 1 2 3 10 11 12 55 - - 94"),
        (5, "- - 1 2 3 - 10 11 12 55 - - 94"),
        (8, "- - 1 2 3 10 11 12 - 55 - - 94"),
        (10, "- - 1 2 3 10 11 12 - 55 - - 94"),
    ] {
        let mut engine = stacked_arrays();
        let mut undo = UndoEngine::new();
        let ((), journal) = engine
            .action_atomic_journal("insert".to_string(), |edit| {
                edit.insert_rows(SHEET, at, 1).map(|_| ())
            })
            .unwrap();
        undo.push_action(journal);
        engine.evaluate_all().unwrap();
        assert_eq!(stacked(&engine), inserted, "line {at}");
        for _ in 0..2 {
            engine.undo_action(&mut undo).unwrap();
            engine.evaluate_all().unwrap();
            assert_eq!(stacked(&engine), STACKED, "line {at}, undone");
            engine.redo_action(&mut undo).unwrap();
            engine.evaluate_all().unwrap();
            assert_eq!(stacked(&engine), inserted, "line {at}, redone");
        }
    }
}
