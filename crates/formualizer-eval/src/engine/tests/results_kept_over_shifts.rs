//! A row or column put in or taken out leaves the result of each formula that reads the same
//! cells after it (`EvalConfig::narrow_recalculation`): what is evaluated is what can answer
//! otherwise, and every cell holds the formula and the value of an engine that evaluates all that
//! moved.

use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;
use formualizer_parse::pretty::canonical_formula;

use crate::engine::{Engine, EvalConfig};
use crate::test_workbook::TestWorkbook;

type Sheet = Engine<TestWorkbook>;

const SHEETS: [&str; 2] = ["Sheet1", "Two"];

fn engine(narrow: bool) -> Sheet {
    crate::builtins::load_builtins();
    let mut engine = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            narrow_recalculation: narrow,
            ..EvalConfig::default()
        },
    );
    engine.add_sheet("Two").unwrap();
    engine
}

fn put(engine: &mut Sheet, sheet: &str, row: u32, col: u32, text: &str) {
    match text.strip_prefix('=') {
        Some(_) => {
            // One that reads its own cell is refused, on both engines alike.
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

fn shown(engine: &Sheet, sheet: &str, row: u32, col: u32) -> Option<(String, String)> {
    let held = engine.get_cell(sheet, row, col);
    let formula = held.as_ref().and_then(|(formula, _)| formula.as_ref());
    assert_eq!(engine.holds_formula(sheet, row, col), formula.is_some());
    let (formula, value) = held?;
    let formula = formula.map_or(String::new(), |ast| canonical_formula(&ast));
    Some((formula, format!("{value:?}")))
}

/// 200 rows: two numbers, their product, a total of the row, a text, and totals of the columns.
fn rows_of_formulas(narrow: bool) -> Sheet {
    let mut engine = engine(narrow);
    for row in 1..=200 {
        put(&mut engine, "Sheet1", row, 1, &row.to_string());
        put(&mut engine, "Sheet1", row, 2, &(row % 7).to_string());
        put(&mut engine, "Sheet1", row, 3, &format!("=A{row}*B{row}"));
        put(
            &mut engine,
            "Sheet1",
            row,
            4,
            &format!("=SUM(A{row}:C{row})"),
        );
        put(
            &mut engine,
            "Sheet1",
            row,
            5,
            &format!("=IF(C{row}>$A$3,\"over\",\"\")&D{row}"),
        );
        put(&mut engine, "Two", row, 1, &format!("=Sheet1!C{row}+1"));
    }
    put(&mut engine, "Sheet1", 1, 7, "=SUM(C1:C200)");
    put(&mut engine, "Sheet1", 2, 7, "=SUM(C:C)");
    put(&mut engine, "Sheet1", 3, 7, "=G1+G2");
    put(&mut engine, "Sheet1", 1, 8, "=ROW(A150)");
    computed(&mut engine);
    engine
}

fn alike(narrow: &Sheet, wide: &Sheet, what: &str) {
    for sheet in SHEETS {
        for row in 1..=205 {
            for col in 1..=10 {
                assert_eq!(
                    shown(narrow, sheet, row, col),
                    shown(wide, sheet, row, col),
                    "{what}: {sheet} r{row}c{col}"
                );
            }
        }
    }
}

#[test]
fn only_what_can_answer_otherwise_is_evaluated() {
    let (mut narrow, mut wide) = (rows_of_formulas(true), rows_of_formulas(false));
    type Edit = fn(&mut Sheet);
    let edits: [(&str, Edit, usize, usize); 4] = [
        // The two totals of the column, the sum of the two and ROW().
        (
            "two rows in",
            |e| drop(e.insert_rows("Sheet1", 100, 2).unwrap()),
            4,
            400,
        ),
        // The same, and what read a row that is gone: on the other sheet.
        (
            "two rows out",
            |e| drop(e.delete_rows("Sheet1", 50, 2).unwrap()),
            6,
            500,
        ),
        // The totals of the rows span the new column, and the texts are made of them.
        (
            "a column in",
            |e| drop(e.insert_columns("Sheet1", 2, 1).unwrap()),
            0,
            0,
        ),
        (
            "a column out",
            |e| drop(e.delete_columns("Sheet1", 2, 1).unwrap()),
            0,
            0,
        ),
    ];
    for (what, edit, at_most, at_least) in edits {
        edit(&mut narrow);
        edit(&mut wide);
        let (few, all) = (computed(&mut narrow), computed(&mut wide));
        alike(&narrow, &wide, what);
        if at_most > 0 {
            assert!(few <= at_most, "{what}: {few} evaluated");
            assert!(all >= at_least, "{what}: {all} evaluated, wide");
        }
        assert_eq!(computed(&mut narrow), 0, "{what}: nothing is owed");
    }
    // And each still hears its cells.
    for engine in [&mut narrow, &mut wide] {
        for row in [10, 120] {
            put(engine, "Sheet1", row, 1, "1000");
        }
    }
    let few = computed(&mut narrow);
    computed(&mut wide);
    // Two rows of four formulas, two totals and their sum.
    assert_eq!(few, 11);
    alike(&narrow, &wide, "typed after");
}

#[test]
fn a_result_is_there_before_the_next_recalculation() {
    let mut narrow = rows_of_formulas(true);
    narrow.insert_rows("Sheet1", 100, 1).unwrap();
    assert_eq!(
        narrow.get_cell_value("Sheet1", 151, 3),
        Some(LiteralValue::Number(150.0 * 3.0))
    );
    assert_eq!(narrow.get_cell_value("Sheet1", 100, 3), None);
}

#[test]
fn a_formula_already_owed_stays_owed() {
    let mut narrow = rows_of_formulas(true);
    put(&mut narrow, "Sheet1", 150, 1, "1000");
    narrow.insert_rows("Sheet1", 100, 1).unwrap();
    computed(&mut narrow);
    let of = |row: u32, col: u32| narrow.get_cell_value("Sheet1", row, col);
    assert_eq!(of(151, 3), Some(LiteralValue::Number(3000.0)));
    assert_eq!(of(151, 4), Some(LiteralValue::Number(4003.0)));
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

const ROWS: u32 = 14;
const COLS: u32 = 8;

fn formula(dice: &mut Dice) -> String {
    let cell = |dice: &mut Dice| {
        let abs = |dice: &mut Dice| ["", "", "$"][dice.roll(3) as usize];
        let (a, b) = (abs(dice), abs(dice));
        let col = char::from(b'A' + dice.roll(COLS) as u8);
        format!("{a}{col}{b}{}", 1 + dice.roll(ROWS))
    };
    let (a, b, c) = (cell(dice), cell(dice), cell(dice));
    let on = ["", "", "Sheet1!", "Two!"][dice.roll(4) as usize];
    let (row, col) = (
        1 + dice.roll(ROWS),
        char::from(b'A' + dice.roll(COLS) as u8),
    );
    match dice.roll(24) {
        0..=4 => format!("={on}{a}+{b}*2"),
        5 | 6 => format!("=IF({on}{a}>{b},{c},-{b})"),
        7 | 8 => format!("=SUM({on}{a}:{b})"),
        9 => format!("=MAX({on}{a}:{b},{c})"),
        10 => format!("=COUNT({on}{a}:{b})&\"/\"&{c}"),
        11 => format!("=SUM({on}{col}:{col})"),
        12 => format!("=COUNT({on}{row}:{row})"),
        13 => format!("=ROW({a})+COLUMN()"),
        14 => format!("=IFERROR(1/{on}{a},{b})"),
        15 => format!("=SUMIF({on}{a}:{b},\">1\")"),
        16 => format!("=INDEX({on}$A$1:$C$9,2,{})", 1 + dice.roll(3)),
        17 => format!("=OFFSET($A$1,{},{})", dice.roll(ROWS), dice.roll(COLS)),
        18 => format!("=ROUND({a},1)&{on}{b}"),
        19 => format!("=Total+{a}"),
        20 => format!("=Here*2+{a}"),
        21 => format!("=MATCH({a},{on}{b}:{c},0)"),
        _ => format!("={on}{a}"),
    }
}

#[derive(Clone, Debug)]
enum Step {
    Put(&'static str, u32, u32, String),
    /// Lines put in (`true`) or taken out: sheet, rows or not, before, how many.
    Lines(&'static str, bool, bool, u32, u32),
    Recalculate,
}

/// What a person does to a small workbook, with a recalculation every few edits.
fn steps_of(seed: u64, named: bool) -> Vec<Step> {
    let mut dice = Dice(seed * 7_919);
    let mut steps = Vec::new();
    for round in 0..30 {
        for _ in 0..=dice.roll(if round == 0 { 90 } else { 3 }) {
            let kind = if round == 0 { 0 } else { dice.roll(14) };
            let sheet = SHEETS[dice.roll(2) as usize];
            let (row, col) = (1 + dice.roll(ROWS), 1 + dice.roll(COLS));
            let text = if dice.roll(5) < 3 {
                formula(&mut dice)
            } else {
                dice.roll(6).to_string()
            };
            let of_a_name = text.contains("Total") || text.contains("Here");
            let text = if of_a_name && !named {
                "7".to_string()
            } else {
                text
            };
            let (count, before) = (1 + dice.roll(2), 1 + dice.roll(ROWS));
            steps.push(match kind {
                0..=5 => Step::Put(sheet, row, col, text),
                // A name's own vertex is moved as a cell by an edit of lines.
                _ if named => continue,
                6..=8 => Step::Lines(sheet, true, true, before, count),
                9 | 10 => Step::Lines(sheet, true, false, before, count),
                11 | 12 => Step::Lines(sheet, false, true, before, count),
                _ => Step::Lines(sheet, false, false, before, count),
            });
        }
        steps.push(Step::Recalculate);
    }
    steps
}

fn take(engine: &mut Sheet, step: &Step) {
    match step {
        Step::Put(sheet, row, col, text) => put(engine, sheet, *row, *col, text),
        Step::Lines(sheet, true, true, at, n) => drop(engine.insert_rows(sheet, *at, *n).unwrap()),
        Step::Lines(sheet, true, false, at, n) => drop(engine.delete_rows(sheet, *at, *n).unwrap()),
        Step::Lines(sheet, false, true, at, n) => {
            drop(engine.insert_columns(sheet, *at, *n).unwrap());
        }
        Step::Lines(sheet, false, false, at, n) => {
            drop(engine.delete_columns(sheet, *at, *n).unwrap());
        }
        Step::Recalculate => {}
    }
}

fn started(narrow: bool, named: bool) -> Sheet {
    use crate::engine::named_range::{NameScope, NamedDefinition};
    use crate::reference::{CellRef, Coord, RangeRef};
    let mut engine = engine(narrow);
    if named {
        let two = engine.sheet_id("Two").unwrap();
        let at = |row, col| CellRef::new(two, Coord::from_excel(row, col, true, true));
        let over = NamedDefinition::Range(RangeRef::new(at(2, 1), at(6, 2)));
        for (name, of) in [("Total", over), ("Here", NamedDefinition::Cell(at(3, 3)))] {
            engine.define_name(name, of, NameScope::Workbook).unwrap();
        }
    }
    engine
}

type Place = (&'static str, u32, u32);

/// The cells `a` and `b` hold otherwise.
fn apart(a: &Sheet, b: &Sheet) -> Vec<Place> {
    let cells = SHEETS.into_iter().flat_map(|sheet| {
        (1..=ROWS + 24).flat_map(move |row| (1..=COLS + 20).map(move |col| (sheet, row, col)))
    });
    cells
        .filter(|&(sheet, row, col)| shown(a, sheet, row, col) != shown(b, sheet, row, col))
        .collect()
}

/// An engine given the cells `of` holds, as they stand.
fn built_again(of: &Sheet, named: bool) -> Sheet {
    let mut fresh = started(false, named);
    for sheet in SHEETS {
        for row in 1..=ROWS + 24 {
            for col in 1..=COLS + 20 {
                match of.get_cell(sheet, row, col) {
                    Some((Some(ast), _)) => {
                        put(&mut fresh, sheet, row, col, &canonical_formula(&ast))
                    }
                    Some((None, Some(value))) => {
                        fresh.set_cell_value(sheet, row, col, value).unwrap();
                    }
                    _ => {}
                }
            }
        }
    }
    let _ = fresh.evaluate_all_with_delta();
    fresh
}

/// A formula that lost a reference is entered again as it reads, as a host does before it
/// calculates: a lost reference the graph holds and one a text spells answer otherwise.
fn settle(engine: &mut Sheet) {
    for sheet in SHEETS {
        for row in 1..=ROWS + 24 {
            for col in 1..=COLS + 20 {
                let formula = shown(engine, sheet, row, col).map(|(formula, _)| formula);
                if let Some(formula) = formula.filter(|formula| formula.contains("#REF!")) {
                    put(engine, sheet, row, col, &formula);
                }
            }
        }
    }
}

/// The formulas each engine evaluated, or the cells the one that keeps results has wrong.
fn compared(steps: &[Step], named: bool) -> Result<(usize, usize), String> {
    let mut pair = [started(true, named), started(false, named)];
    let (mut fewer, mut more) = (0, 0);
    for step in steps {
        if !matches!(step, Step::Recalculate) {
            pair.iter_mut().for_each(|engine| take(engine, step));
            if matches!(step, Step::Lines(_, _, false, ..)) {
                pair.iter_mut().for_each(settle);
            }
            continue;
        }
        let [few, many] = pair.each_mut().map(Engine::evaluate_all_with_delta);
        let (Ok(few), Ok(many)) = (few, many) else {
            break;
        };
        fewer += few.0.computed_vertices;
        more += many.0.computed_vertices;
        let [narrow, wide] = &pair;
        let differ = apart(narrow, wide);
        if differ.is_empty() {
            continue;
        }
        // An engine that evaluates all that moved can lose a loop through a whole row or column
        // that did not move: what one built from the cells answers is what is right.
        let fresh = built_again(wide, named);
        let value = |engine: &Sheet, (sheet, row, col): Place| {
            format!("{:?}", engine.get_cell_value(sheet, row, col))
        };
        let wrong: Vec<String> = (differ.into_iter())
            .filter(|&at| value(narrow, at) != value(&fresh, at))
            .map(|at| {
                let formula = shown(narrow, at.0, at.1, at.2).map(|(formula, _)| formula);
                let [few, all, new] = [narrow, wide, &fresh].map(|engine| value(engine, at));
                format!("{at:?} {formula:?}: {few}, wide {all}, built again {new}")
            })
            .collect();
        if !wrong.is_empty() {
            return Err(wrong.join("\n"));
        }
    }
    Ok((fewer, more))
}

/// The same edits on an engine of each kind, compared cell by cell after each recalculation.
#[test]
fn every_cell_holds_what_evaluating_all_that_moved_gives() {
    let seeds = |name: &str| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok());
    let first = seeds("SHIFT_FIRST").unwrap_or(1);
    let (mut fewer, mut more) = (0usize, 0usize);
    let mut failed = Vec::new();
    for seed in first..first + seeds("SHIFT_SEEDS").unwrap_or(150) {
        // Names over cells of the second sheet, in a workbook whose lines stay.
        let named = seed % 3 == 0;
        let mut steps = steps_of(seed, named);
        match compared(&steps, named) {
            Ok((few, many)) => {
                fewer += few;
                more += many;
            }
            Err(mut how) => {
                // The fewest steps that still tell the two apart.
                let mut at = steps.len();
                while at > 0 {
                    at -= 1;
                    let mut without = steps.clone();
                    without.remove(at);
                    if let Err(still) = compared(&without, named) {
                        (steps, how) = (without, still);
                    }
                }
                failed.push(format!("seed {seed}: {how}\n{steps:#?}"));
                if failed.len() == 3 {
                    break;
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
    assert!(fewer < more, "{fewer} of {more}");
}
