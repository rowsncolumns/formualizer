//! `EvalConfig::narrow_recalculation`: the formulas a volatile one feeds are evaluated when it came
//! out changed, a deleted sheet dirties what read it, and every cell holds what an engine that
//! recalculates more holds.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

use crate::SheetId;
use crate::engine::{Engine, EvalConfig};
use crate::reference::{CellRef, Coord};
use crate::test_workbook::TestWorkbook;
use crate::timezone::{FixedClock, TimeZoneSpec};
use crate::traits::VolatileLevel;

type Sheet = Engine<TestWorkbook>;

fn engine(narrow: bool) -> Sheet {
    crate::builtins::load_builtins();
    let mut engine = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            narrow_recalculation: narrow,
            workbook_seed: 7,
            ..EvalConfig::default()
        },
    );
    engine.set_volatile_level(VolatileLevel::OnRecalc);
    at_hour(&mut engine, 0);
    engine
}

/// The clock `hours` after a fixed morning.
fn at_hour(engine: &mut Sheet, hours: i64) {
    let start = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
    let clock = FixedClock::new(start + Duration::hours(hours), TimeZoneSpec::Utc);
    engine.set_clock(Arc::new(clock));
}

fn put(engine: &mut Sheet, sheet: &str, row: u32, col: u32, text: &str) {
    match text.strip_prefix('=') {
        Some(_) => {
            // A formula that reads its own cell is refused, on both engines alike.
            let _ = engine.set_cell_formula(sheet, row, col, parse(text).unwrap());
        }
        None => {
            let value = text.parse::<f64>().map_or_else(
                |_| LiteralValue::Text(text.to_string()),
                LiteralValue::Number,
            );
            engine.set_cell_value(sheet, row, col, value).unwrap();
        }
    }
}

/// Recalculate; the formulas evaluated.
fn computed(engine: &mut Sheet) -> usize {
    engine
        .evaluate_all_with_delta()
        .unwrap()
        .0
        .computed_vertices
}

fn number(engine: &Sheet, row: u32, col: u32) -> f64 {
    match engine.get_cell_value("Sheet1", row, col) {
        Some(LiteralValue::Number(n)) => n,
        Some(LiteralValue::Int(n)) => n as f64,
        other => panic!("r{row}c{col}: {other:?}"),
    }
}

/// `TODAY()` in A1, a chain of 20 formulas over it, and a total of the chain.
fn over_today(narrow: bool) -> Sheet {
    let mut engine = engine(narrow);
    put(&mut engine, "Sheet1", 1, 1, "=TODAY()");
    put(&mut engine, "Sheet1", 1, 2, "=A1+1");
    for row in 2..=20 {
        put(
            &mut engine,
            "Sheet1",
            row,
            2,
            &format!("=B{}+$A$1*0+1", row - 1),
        );
    }
    put(&mut engine, "Sheet1", 1, 3, "=SUM(B1:B20)");
    computed(&mut engine);
    engine
}

#[test]
fn only_the_volatile_formula_runs_while_its_result_stands() {
    let mut wide = over_today(false);
    assert_eq!(computed(&mut wide), 22, "every formula it feeds");
    let mut narrow = over_today(true);
    let total = number(&narrow, 1, 3);
    assert_eq!(computed(&mut narrow), 1);
    at_hour(&mut narrow, 1);
    assert_eq!(computed(&mut narrow), 1, "later the same day");
    at_hour(&mut narrow, 24);
    assert_eq!(computed(&mut narrow), 22, "the next day");
    assert_eq!(number(&narrow, 1, 3), total + 20.0);
    assert_eq!(computed(&mut narrow), 1);
}

#[test]
fn an_edit_is_evaluated_once_and_in_order() {
    let mut narrow = over_today(true);
    put(&mut narrow, "Sheet1", 1, 5, "10");
    put(&mut narrow, "Sheet1", 10, 2, "=B9+E1");
    // TODAY, B10 to B20 and the total.
    assert_eq!(computed(&mut narrow), 13);
    // The next day too, each formula once.
    at_hour(&mut narrow, 24);
    put(&mut narrow, "Sheet1", 1, 5, "20");
    assert_eq!(computed(&mut narrow), 22);
}

#[test]
fn a_question_between_two_recalculations_leaves_nothing_stale() {
    let mut narrow = over_today(true);
    let total = number(&narrow, 1, 3);
    at_hour(&mut narrow, 24);
    // Asked alone, B1 takes the new day; the rest is still owed.
    narrow.evaluate_cell("Sheet1", 1, 2).unwrap();
    computed(&mut narrow);
    assert_eq!(number(&narrow, 1, 3), total + 20.0);
}

#[test]
fn now_and_rand_feed_what_reads_them_every_time() {
    let mut narrow = engine(true);
    put(&mut narrow, "Sheet1", 1, 1, "=RAND()");
    put(&mut narrow, "Sheet1", 1, 2, "=A1*2");
    put(&mut narrow, "Sheet1", 1, 3, "=NOW()");
    put(&mut narrow, "Sheet1", 1, 4, "=C1*2");
    computed(&mut narrow);
    for hour in 1..4 {
        let was = (number(&narrow, 1, 2), number(&narrow, 1, 4));
        at_hour(&mut narrow, hour);
        assert_eq!(computed(&mut narrow), 4);
        let is = (number(&narrow, 1, 2), number(&narrow, 1, 4));
        assert_ne!(was.0, is.0);
        assert_ne!(was.1, is.1);
        assert_eq!(is.0, number(&narrow, 1, 1) * 2.0);
    }
}

#[test]
fn an_array_that_spills_the_same_values_leaves_its_readers_alone() {
    let mut narrow = engine(true);
    put(&mut narrow, "Sheet1", 1, 1, "3");
    put(&mut narrow, "Sheet1", 1, 2, "=SEQUENCE(4)*OFFSET($A$1,0,0)");
    for row in 1..=4 {
        put(&mut narrow, "Sheet1", row, 3, &format!("=B{row}+1"));
    }
    put(&mut narrow, "Sheet1", 1, 4, "=SUM(B1:B4)");
    computed(&mut narrow);
    assert_eq!(computed(&mut narrow), 1);
    assert_eq!(computed(&mut narrow), 1);
    put(&mut narrow, "Sheet1", 1, 1, "5");
    computed(&mut narrow);
    assert_eq!(number(&narrow, 4, 3), 21.0);
    assert_eq!(number(&narrow, 1, 4), 50.0);
    // A value typed over a spilled cell, equal to the one shown, still blocks the array.
    let mut wide = engine(false);
    for engine in [&mut narrow, &mut wide] {
        for (row, col, text) in [
            (1, 1, "5"),
            (1, 2, "=SEQUENCE(4)*OFFSET($A$1,0,0)"),
            (1, 4, "=SUM(B1:B4)"),
        ] {
            put(engine, "Sheet1", row, col, text);
        }
        computed(engine);
        put(engine, "Sheet1", 3, 2, "15");
        computed(engine);
        computed(engine);
    }
    for (row, col) in [(1, 2), (2, 2), (3, 2), (4, 2), (1, 4)] {
        assert_eq!(
            narrow.get_cell_value("Sheet1", row, col),
            wide.get_cell_value("Sheet1", row, col),
            "r{row}c{col}"
        );
    }
}

/// No edge says that an offset reads a cell an array is about to fill, and it may be evaluated
/// first: another pass reads the cell filled, and so does what reads the offset.
#[test]
fn an_offset_into_a_new_array_reads_it_filled() {
    let mut narrow = engine(true);
    put(&mut narrow, "Sheet1", 1, 1, "=OFFSET($F$1,2,0)");
    put(&mut narrow, "Sheet1", 1, 2, "=A1+1");
    put(&mut narrow, "Sheet1", 1, 3, "=SUM(B1:B2)");
    computed(&mut narrow);
    put(&mut narrow, "Sheet1", 1, 6, "=SEQUENCE(3)*10");
    computed(&mut narrow);
    assert_eq!(number(&narrow, 1, 1), 30.0);
    assert_eq!(number(&narrow, 1, 2), 31.0);
    assert_eq!(number(&narrow, 1, 3), 31.0);
    assert_eq!(computed(&mut narrow), 1, "nothing moved since");
}

/// Four sheets; what reads the third by a cell, a range, a name, a 3-D range and text, what asks
/// for the sheets, and what reads none of it.
fn four_sheets(narrow: bool) -> (Sheet, SheetId) {
    let mut engine = engine(narrow);
    engine.add_sheet("Data").unwrap();
    let doomed = engine.add_sheet("Gone").unwrap();
    engine.add_sheet("Last").unwrap();
    for sheet in ["Data", "Gone", "Last"] {
        for row in 1..=5 {
            put(&mut engine, sheet, row, 1, &(row * 2).to_string());
        }
    }
    for row in 1..=30 {
        put(
            &mut engine,
            "Sheet1",
            row,
            1,
            &format!("=SUM(Data!A1:A5)+{row}"),
        );
    }
    for (row, text) in (1..).zip([
        "=Gone!A1",
        "=SUM(Gone!A1:A5)",
        "=SUM(Gone!A:A)",
        "=SUM(Data:Last!A1:A5)",
        "=SUM(INDIRECT(\"Gone!A1:A5\"))",
        "=SHEETS()",
        "=SHEET(Last!A1)+0",
        "=IFERROR(Gone!A1,-1)",
        "=C1+1",
        "=C8*2",
    ]) {
        put(&mut engine, "Sheet1", row, 3, text);
    }
    computed(&mut engine);
    (engine, doomed)
}

#[test]
fn a_deleted_sheet_is_recalculated_for_what_read_it() {
    let (mut narrow, gone) = four_sheets(true);
    let (mut wide, also) = four_sheets(false);
    narrow.remove_sheet(gone).unwrap();
    wide.remove_sheet(also).unwrap();
    assert_eq!(
        narrow.get_cell_value("Sheet1", 1, 1),
        Some(LiteralValue::Number(31.0)),
        "what never read it keeps its value"
    );
    let (few, all) = (computed(&mut narrow), computed(&mut wide));
    assert!(all >= 40, "{all}");
    assert!(few <= 10, "{few}");
    for row in 1..=30 {
        for col in 1..=3 {
            assert_eq!(
                narrow.get_cell_value("Sheet1", row, col),
                wide.get_cell_value("Sheet1", row, col),
                "r{row}c{col}"
            );
        }
    }
    assert_eq!(number(&narrow, 6, 3), 3.0);
    assert_eq!(number(&narrow, 8, 3), -1.0);
}

/// A small generator with a fixed seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(sides)) as u32
    }
}

const SHEETS: [&str; 3] = ["Sheet1", "Two", "Three"];

/// A formula for a cell of column `col`, over the grid A1:F12 of the three sheets. `to_the_left`:
/// it reads only columns left of its own, so none reads itself; otherwise it may, and then none
/// says in text or by an offset what it reads, nor fills an array: no cycle is found through those.
fn formula(dice: &mut Dice, col: u32, to_the_left: bool) -> String {
    let wide = if to_the_left { (col - 1).min(6) } else { 6 };
    if wide == 0 {
        return dice.roll(9).to_string();
    }
    let cell = |dice: &mut Dice| {
        let col = char::from(b'A' + dice.roll(wide) as u8);
        format!("{col}{}", 1 + dice.roll(12))
    };
    let (a, b) = (cell(dice), cell(dice));
    let sheet = SHEETS[dice.roll(3) as usize];
    let row = 1 + dice.roll(12);
    match dice.roll(18) {
        0 => "=TODAY()".into(),
        1 => "=NOW()".into(),
        2 => "=RAND()".into(),
        3 if to_the_left => format!("=OFFSET($A$1,{},{})", dice.roll(12), dice.roll(wide)),
        4 if to_the_left => format!("=INDIRECT(\"{sheet}!{a}\")"),
        5 if to_the_left && wide > 1 => format!("=SUM(INDIRECT(\"A1:B{row}\"))"),
        6 => format!("=SUM(A1:INDEX(A1:A12,{row}))"),
        7 if to_the_left => format!("=SEQUENCE(2,2)+{a}"),
        8 if to_the_left => format!("=SEQUENCE(3)+MOD(TODAY(),{})", 1 + dice.roll(3)),
        9 if wide > 2 => format!("=SUM({sheet}!A1:C{row})"),
        10 if wide > 1 => format!("=SUMIFS({sheet}!B1:B12,{sheet}!A1:A12,\">\"&{a})"),
        11 => format!("=IF({a}>{b},{a},{sheet}!{b})"),
        12 => format!("=IFERROR({sheet}!{a}+{b},-1)"),
        13 => format!("=SHEETS()+{a}"),
        14 => format!("=COUNT({a}:{b})"),
        15 => format!("=MOD(ROUND({a},0),2)"),
        _ => format!("={a}+{b}*2"),
    }
}

/// The same edits on an engine of each kind, compared cell by cell after every recalculation.
#[test]
fn every_cell_holds_what_the_wider_recalculation_gives() {
    let (mut fewer, mut more) = (0usize, 0usize);
    'workbook: for seed in 1..=40u64 {
        let mut dice = Dice(seed * 7_919);
        let mut pair = [engine(true), engine(false)];
        for engine in &mut pair {
            engine.add_sheet("Two").unwrap();
            engine.add_sheet("Three").unwrap();
        }
        let mut hour = 0;
        let mut steps: Vec<String> = Vec::new();
        for step in 0..40 {
            for _ in 0..=dice.roll(if step == 0 { 60 } else { 3 }) {
                let sheet = SHEETS[dice.roll(3) as usize];
                let (row, col) = (1 + dice.roll(12), 1 + dice.roll(8));
                let kind = dice.roll(20);
                let text = match kind {
                    0..=8 => formula(&mut dice, col, seed % 3 != 0),
                    9..=14 => dice.roll(5).to_string(),
                    _ => String::new(),
                };
                let (count, before) = (1 + dice.roll(2), 1 + dice.roll(12));
                steps.push(format!(
                    "{kind} {sheet} r{row}c{col} {text} ({count} at {before})"
                ));
                // A row edit leaves an array's cells where they were until its host rebuilds the
                // engine, and is refused while a formula names a sheet that is gone.
                let rows_move = (pair.iter()).all(|e| {
                    e.graph.spill_registry_counts().0 == 0
                        && SHEETS.iter().all(|sheet| e.sheet_id(sheet).is_some())
                });
                // A value typed over a cell of an array can go blank at a later write beside it,
                // whatever the recalculation; a host rebuilds there.
                let array_there = pair.iter().any(|e| {
                    e.sheet_id(sheet).is_some_and(|id| {
                        let cell = CellRef::new(id, Coord::from_excel(row, col, true, true));
                        e.graph.spill_registry_anchor_for_cell(cell).is_some()
                    })
                });
                for engine in &mut pair {
                    if engine.sheet_id(sheet).is_none() {
                        engine.add_sheet(sheet).unwrap();
                        // A wide recalculation may keep a count of the sheets from before.
                        engine.graph.mark_readers_of_the_sheet_list_dirty();
                    }
                    match kind {
                        0..=15 if array_there => {}
                        0..=14 => put(engine, sheet, row, col, &text),
                        15 => {
                            engine
                                .set_cell_value(sheet, row, col, LiteralValue::Empty)
                                .unwrap();
                        }
                        16 if sheet != "Sheet1" => {
                            let id = engine.sheet_id(sheet).unwrap();
                            engine.remove_sheet(id).unwrap();
                        }
                        17 if rows_move => {
                            engine.insert_rows(sheet, before, count).unwrap();
                        }
                        18 if rows_move => {
                            engine.delete_rows(sheet, before, count).unwrap();
                        }
                        19 => {
                            // An error where the formula names a sheet that is gone.
                            let _ = engine.evaluate_cell(sheet, row, col);
                        }
                        _ => {}
                    }
                }
            }
            hour += [0, 0, 1, 24][dice.roll(4) as usize];
            for engine in &mut pair {
                at_hour(engine, hour);
            }
            steps.push("recalculated".into());
            let [few, many] = pair.each_mut().map(Engine::evaluate_all_with_delta);
            // Two arrays over the same cells can end a recalculation of either kind.
            let (Ok(few), Ok(many)) = (few, many) else {
                continue 'workbook;
            };
            fewer += few.0.computed_vertices;
            more += many.0.computed_vertices;
            // A wide recalculation can read an array's cell, by an offset or by its address in
            // text, before the array has filled it. The same recalculation done again reads it.
            for _ in 0..4 {
                pair[1].recalc_epoch -= 1;
                if pair[1].evaluate_all().is_err() {
                    continue 'workbook;
                }
            }
            let [narrow, wide] = &pair;
            let mut apart = Vec::new();
            for sheet in SHEETS {
                for row in 1..=16 {
                    for col in 1..=12 {
                        let [few, many] =
                            [narrow, wide].map(|engine| engine.get_cell_value(sheet, row, col));
                        if few != many {
                            apart.push(format!("{sheet} r{row}c{col}: {few:?}, wide {many:?}"));
                        }
                    }
                }
            }
            assert!(
                apart.is_empty(),
                "seed {seed}, step {step}:\n{}\n{}",
                apart.join("\n"),
                steps.join("\n")
            );
        }
    }
    assert!(fewer < more, "{fewer} of {more}");
}
