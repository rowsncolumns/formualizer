//! Values written into the value store in bulk (`Engine::note_rect_values_written`) and values
//! carried from row to row (`Engine::reorder_values`) recalculate what reads them, as an edit of
//! each cell does.

use super::common::arrow_eval_config;
use crate::engine::arrow_ingest::ArrowBulkUpdateBuilder;
use crate::engine::named_range::{NameScope, NamedDefinition};
use crate::engine::{Engine, SheetIndexMode};
use crate::reference::RangeRef;
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

const ROWS: u32 = 300;
/// Columns A to D hold values, F to K formulas.
const VALUE_COLS: u32 = 4;
const CELLS_READ: u32 = 11;

type Book = Engine<TestWorkbook>;

/// A small generator of numbers that need not be good, only the same each time.
struct Draws(u64);

impl Draws {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(n)) as u32
    }
}

fn value(draws: &mut Draws) -> LiteralValue {
    match draws.below(5) {
        0 => LiteralValue::Empty,
        1 => LiteralValue::Text(format!("t{}", draws.below(4))),
        2 => LiteralValue::Boolean(draws.below(2) == 0),
        _ => LiteralValue::Number(f64::from(draws.below(50))),
    }
}

/// A book whose values came in by a bulk ingest: no vertex stands for one but where a formula
/// names it.
fn book(seed: u64, mode: SheetIndexMode) -> Book {
    let mut engine = Engine::new(TestWorkbook::default(), arrow_eval_config());
    let mut draws = Draws(seed);
    {
        let mut ingest = engine.begin_bulk_ingest_arrow();
        ingest.add_sheet("S", CELLS_READ as usize, 128);
        for _ in 0..ROWS {
            let mut row: Vec<LiteralValue> = (0..VALUE_COLS).map(|_| value(&mut draws)).collect();
            row.resize(CELLS_READ as usize, LiteralValue::Empty);
            ingest.append_row("S", &row).unwrap();
        }
        ingest.finish().unwrap();
    }
    engine.set_sheet_index_mode(mode);
    let one = engine.graph.make_cell_ref("S", 7, 2);
    let first = engine.graph.make_cell_ref("S", 3, 3);
    let last = engine.graph.make_cell_ref("S", 20, 3);
    let range = NamedDefinition::Range(RangeRef::new(first, last));
    engine
        .define_name("Few", range, NameScope::Workbook)
        .unwrap();
    engine
        .define_name("One", NamedDefinition::Cell(one), NameScope::Workbook)
        .unwrap();
    for row in 1..=ROWS {
        let formulas = [
            (6, format!("=IF(ISNUMBER(A{row}),A{row}*2,0)")),
            (7, format!("=F{row}+COUNT(B{row}:D{row})")),
            (8, format!("=SUM(F$1:F{row})")),
        ];
        for (col, text) in formulas {
            engine
                .set_cell_formula("S", row, col, parse(&text).unwrap())
                .unwrap();
        }
    }
    let alone = [
        "=SUM(A:A)",
        "=COUNTIF(C1:C300,\"t1\")",
        "=MATCH(\"t2\",C1:C300,0)",
        "=One",
        "=COUNTA(Few)",
        "=SUM(H:H)",
        "=SUM(5:5)",
        "=K1+1",
        "=B299",
        "=ROWS(D1:D9)",
    ];
    for (at, text) in alone.iter().enumerate() {
        let formula = parse(text).unwrap();
        engine
            .set_cell_formula("T", at as u32 + 1, 1, formula)
            .unwrap();
    }
    for (at, text) in ["=SUM(A1:D300)", "=One&\"!\""].iter().enumerate() {
        engine
            .set_cell_formula("S", at as u32 + 1, 11, parse(text).unwrap())
            .unwrap();
    }
    engine.evaluate_all().unwrap();
    engine
}

fn shown(engine: &Book) -> Vec<Option<LiteralValue>> {
    let s = (1..=ROWS).flat_map(|row| (1..=CELLS_READ).map(move |col| ("S", row, col)));
    let t = (1..=12).map(|row| ("T", row, 1));
    s.chain(t)
        .map(|(sheet, row, col)| engine.get_cell_value(sheet, row, col))
        .collect()
}

type Written = Vec<(u32, u32, LiteralValue)>;

/// What the rectangle `(r1, c1)` to `(r2, c2)` is written with.
fn written(draws: &mut Draws, (r1, c1): (u32, u32), (r2, c2): (u32, u32)) -> Written {
    (r1..=r2)
        .flat_map(|row| (c1..=c2).map(move |col| (row, col)))
        .map(|(r, c)| (r, c, value(draws)))
        .collect()
}

fn write_in_bulk(engine: &mut Book, cells: &Written) {
    let mut update: ArrowBulkUpdateBuilder<'_, _> = engine.begin_bulk_update_arrow();
    for (row, col, value) in cells {
        update.update_cell("S", *row, *col, value.clone());
    }
    update.finish().unwrap();
}

fn compare(mode: SheetIndexMode) {
    for seed in 0..5 {
        let (mut bulk, mut single) = (book(seed, mode), book(seed, mode));
        let mut draws = Draws(seed + 1_000);
        for step in 0..6 {
            let (r1, c1) = (1 + draws.below(ROWS), 1 + draws.below(VALUE_COLS));
            let (r2, c2) = (
                r1 + draws.below(ROWS + 1 - r1),
                c1 + draws.below(VALUE_COLS + 1 - c1),
            );
            let cells = written(&mut draws, (r1, c1), (r2, c2));
            write_in_bulk(&mut bulk, &cells);
            let marked = bulk.note_rect_values_written("S", (r1, c1), (r2, c2));
            for (row, col, value) in cells {
                single.set_cell_value("S", row, col, value).unwrap();
            }
            let computed = bulk.evaluate_all().unwrap().computed_vertices;
            single.evaluate_all().unwrap();
            assert!(computed <= marked, "{computed} computed of {marked} marked");
            assert_eq!(shown(&bulk), shown(&single), "seed {seed}, step {step}");
        }
    }
}

#[test]
fn a_bulk_write_recalculates_as_an_edit_of_each_cell_does() {
    compare(SheetIndexMode::Eager);
}

#[test]
fn a_bulk_write_finds_its_readers_where_the_sheet_index_is_built_late() {
    compare(SheetIndexMode::Lazy);
}

#[test]
fn a_formula_that_reads_no_written_cell_is_not_computed() {
    let mut engine = book(1, SheetIndexMode::Eager);
    let cells = vec![(40, 4, LiteralValue::Number(1.0))];
    write_in_bulk(&mut engine, &cells);
    // G40 counts B40:D40, and K1 adds up A1:D300.
    let marked = engine.note_rect_values_written("S", (40, 4), (40, 4));
    assert_eq!(marked, 2);
    assert_eq!(engine.evaluate_all().unwrap().computed_vertices, 2);
}

#[test]
fn a_bulk_write_inside_a_deferred_scope_is_computed_with_the_edits_of_it() {
    let mut engine = book(2, SheetIndexMode::Eager);
    engine.begin_deferred_dirty();
    engine
        .set_cell_value("S", 1, 1, LiteralValue::Number(1000.0))
        .unwrap();
    write_in_bulk(&mut engine, &vec![(2, 1, LiteralValue::Number(500.0))]);
    engine.note_rect_values_written("S", (2, 1), (2, 1));
    engine.end_deferred_dirty();
    engine.evaluate_all().unwrap();
    let doubled = |row| engine.get_cell_value("S", row, 6);
    assert_eq!(doubled(1), Some(LiteralValue::Number(2000.0)));
    assert_eq!(doubled(2), Some(LiteralValue::Number(1000.0)));
}

#[test]
fn a_rectangle_of_no_sheet_and_an_empty_one_mark_nothing() {
    let mut engine = book(3, SheetIndexMode::Eager);
    assert_eq!(
        engine.note_rect_values_written("Nowhere", (1, 1), (9, 9)),
        0
    );
    assert_eq!(engine.note_rect_values_written("S", (9, 1), (1, 9)), 0);
}

/// Some of the rows from 2 on, in ascending order, and the same rows in another order.
fn shuffled(draws: &mut Draws) -> (Vec<u32>, Vec<u32>) {
    let every = 1 + draws.below(3);
    let dest: Vec<u32> = (2..=ROWS).filter(|_| draws.below(4) < every + 1).collect();
    let mut sources = dest.clone();
    for at in (1..sources.len()).rev() {
        sources.swap(at, draws.below(at as u32 + 1) as usize);
    }
    (dest, sources)
}

#[test]
fn values_carried_to_other_rows_recalculate_as_an_edit_of_each_cell_does() {
    for seed in 0..5 {
        let mut carried = book(seed, SheetIndexMode::Eager);
        let mut single = book(seed, SheetIndexMode::Eager);
        let mut draws = Draws(seed + 2_000);
        for step in 0..6 {
            // A value typed since the ingest is carried with the others.
            let typed = (2 + draws.below(ROWS - 1), 1 + draws.below(VALUE_COLS));
            let entry = value(&mut draws);
            for engine in [&mut carried, &mut single] {
                engine
                    .set_cell_value("S", typed.0, typed.1, entry.clone())
                    .unwrap();
            }
            let (dest, sources) = shuffled(&mut draws);
            let first = 1 + draws.below(VALUE_COLS);
            // To column J, past the formulas of every row in F to H.
            let last = [first, VALUE_COLS, 10][draws.below(3) as usize];
            assert!(carried.reorder_values("S", &dest, &sources, first..=last));
            let landed: Written = dest
                .iter()
                .zip(&sources)
                .flat_map(|(&to, &from)| (first..=last.min(VALUE_COLS)).map(move |c| (to, from, c)))
                .map(|(to, from, col)| {
                    let held = single.get_cell_value("S", from, col);
                    (to, col, held.unwrap_or(LiteralValue::Empty))
                })
                .collect();
            for (row, col, value) in landed {
                single.set_cell_value("S", row, col, value).unwrap();
            }
            carried.evaluate_all().unwrap();
            single.evaluate_all().unwrap();
            assert_eq!(shown(&carried), shown(&single), "seed {seed}, step {step}");
        }
    }
}

#[test]
fn a_formula_and_a_value_do_not_take_each_others_place() {
    let mut engine = book(4, SheetIndexMode::Eager);
    // K1 and K2 hold formulas, K3 nothing.
    let before = shown(&engine);
    assert!(!engine.reorder_values("S", &[2, 3], &[3, 2], 1..=CELLS_READ));
    engine.evaluate_all().unwrap();
    assert_eq!(shown(&engine), before);
    assert!(engine.reorder_values("S", &[1, 2], &[2, 1], 1..=CELLS_READ));
}

#[test]
fn a_cell_an_array_fills_is_not_carried() {
    let mut engine = book(4, SheetIndexMode::Eager);
    let array = parse("=SEQUENCE(5)").unwrap();
    engine.set_cell_formula("S", 20, 13, array).unwrap();
    engine.evaluate_all().unwrap();
    assert!(!engine.reorder_values("S", &[22, 23], &[23, 22], 13..=13));
    // Nor once its results lie with the values.
    let sheet = engine.sheet_store_mut().sheet_mut("S").unwrap();
    assert!(sheet.compact_computed_overlay_chunk(12, 0) > 0);
    assert!(!engine.reorder_values("S", &[22, 23], &[23, 22], 13..=13));
    assert!(engine.reorder_values("S", &[22, 23], &[23, 22], 1..=4));
}

#[test]
fn rows_that_are_not_the_same_on_both_sides_are_refused() {
    let mut engine = book(4, SheetIndexMode::Eager);
    for (dest, sources) in [
        (vec![2, 3], vec![3, 4]),
        (vec![2, 3], vec![3, 3]),
        (vec![2, 2], vec![2, 3]),
        (vec![2, 3], vec![3]),
        (vec![0, 1], vec![1, 0]),
        (vec![], vec![]),
    ] {
        assert!(!engine.reorder_values("S", &dest, &sources, 1..=4));
    }
}

#[test]
fn a_rectangle_of_values_alone_is_told_from_one_a_formula_or_an_array_reaches() {
    let mut engine = book(4, SheetIndexMode::Lazy);
    let array = parse("=SEQUENCE(5)").unwrap();
    engine.set_cell_formula("S", 20, 13, array).unwrap();
    engine.evaluate_all().unwrap();
    assert!(engine.rect_holds_values_alone("S", (1, 1), (ROWS, VALUE_COLS)));
    // Past everything the sheet holds.
    assert!(engine.rect_holds_values_alone("S", (ROWS + 1, 1), (ROWS + 900, 40)));
    assert!(!engine.rect_holds_values_alone("S", (300, 4), (300, 6)));
    assert!(!engine.rect_holds_values_alone("S", (24, 13), (30, 20)));
    assert!(engine.rect_holds_values_alone("S", (25, 13), (30, 20)));
    let reached = [(20, 13), (24, 13), (25, 13), (20, 14), (300, 5)]
        .map(|at| engine.an_array_reaches_into("S", at, at));
    assert_eq!(reached, [true, true, false, false, false]);
    let sheet = engine.sheet_store_mut().sheet_mut("S").unwrap();
    assert!(sheet.compact_computed_overlay_chunk(12, 0) > 0);
    assert!(!engine.rect_holds_values_alone("S", (24, 13), (30, 20)));
    assert!(!engine.rect_holds_values_alone("Nowhere", (1, 1), (1, 1)));
}
