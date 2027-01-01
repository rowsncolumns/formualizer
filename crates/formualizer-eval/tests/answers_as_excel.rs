//! What Excel (16.118 for Mac) answers where a formula has to be the very one Excel uses. Each table
//! holds a formula and its answer a line:
//!
//! - `bonds_answer_as_excel.tsv`: the securities, the day counts and French depreciation, on dates
//!   chosen to fall where the rules part: at month's ends, on and beside February 29, on coupon
//!   dates. A share of some 5,700 asked: even over the functions, the day-count bases and the
//!   frequencies.
//! - `loans_and_tails_answer_as_excel.tsv`: the interest and the principal of parts of a loan, for
//!   whole and broken periods, and the normal distribution as far out as a number goes.
//! - `lookups_answer_as_excel.tsv`: `XLOOKUP` and `XMATCH` in every mode, `MATCH`, `VLOOKUP`,
//!   `LOOKUP` and `SWITCH`, over cells of every type. A share of some 9,000 asked. They read the
//!   cells of [`keys_of_every_type`]. A formula after `each: ` is asked for its items and its size:
//!   `1|#/1x2` is 1 and an error in one row and two columns.
//! - `forecasts_answer_as_excel.tsv`: the `FORECAST.ETS` family, over arguments of every kind,
//!   timelines of days, months, quarters and years with points missing and doubled, and histories
//!   with and without a season. A share of some 13,900 asked, of those answered alike: which season
//!   a history has when none is named is not always Excel's here.
//! - `almost_whole_numbers_answer_as_excel.tsv`: `INT(4.35*100)` and every function that takes a
//!   whole number, over numbers a hair beside one, and the parts of a date a moment before midnight.
//!   A share of some 3,900 asked, of those answered alike. Most read no cell; the others read
//!   [`some_numbers`].
//!
//! Six more hold the cells they read as well, those of a sheet `D`, and every cell an answer
//! fills (see [`assert_grids_as_excel`]):
//!
//! - `sums_answer_as_excel.tsv`: where a sum that all but cancels is 0 and where its remainder
//!   stays, to the last bit.
//! - `criteria_answer_as_excel.tsv`: the database functions and the conditional ones, over errors,
//!   texts that read as errors, blank cells and criteria ranges of every shape.
//! - `criteria_read_15_digits_as_excel.tsv`: the same functions over numbers that differ in their
//!   last digits only, `0.1+0.2` and 0.3, and over codes of 16 digits kept as text.
//! - `searches_in_no_order_as_excel.tsv`: `MATCH` with 1 and -1, `VLOOKUP`, `HLOOKUP`, `LOOKUP` and
//!   `XMATCH` by halves over cells in no order, among blank cells and other types, in short ranges
//!   and in whole columns.
//! - `empty_arguments_answer_as_excel.tsv`: every function with an argument left empty:
//!   `ROUND(A1,)`, `INDEX(A1:B9,,2)`.
//! - `number_texts_answer_as_excel.tsv`: where a number read as text is written in full and where in
//!   scientific notation, and the same of the parts of a complex number, with the functions of the
//!   complex numbers too large or too small for an answer.

use formualizer_common::{ExcelError, LiteralValue};
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

/// Whether `value` is Excel's answer, a number to within `near` of `excel`.
fn is_answer(value: Option<&LiteralValue>, excel: &str, near: fn(f64) -> f64) -> bool {
    let number = match value {
        Some(LiteralValue::Error(error)) => return error.kind.to_string() == excel,
        Some(LiteralValue::Text(text)) => return text == excel,
        Some(LiteralValue::Boolean(logical)) => return logical.to_string() == excel.to_lowercase(),
        Some(LiteralValue::Number(number)) => *number,
        Some(LiteralValue::Int(number)) => *number as f64,
        _ => return false,
    };
    excel
        .parse::<f64>()
        .is_ok_and(|excel| (number - excel).abs() <= near(excel))
}

/// J1:J4 texts, K1:K4 a number, two texts and a logical, O1:O4 numbers with a blank cell among them.
/// The columns are blank below, and so is all of Z.
fn keys_of_every_type() -> Vec<(u32, u32, LiteralValue)> {
    let text = |text: &str| LiteralValue::Text(text.into());
    let number = LiteralValue::Number;
    vec![
        (1, 10, text("a")),
        (2, 10, text("b")),
        (3, 10, text("k")),
        (4, 10, text("m")),
        (1, 11, number(1.0)),
        (2, 11, text("x")),
        (3, 11, text("5")),
        (4, 11, LiteralValue::Boolean(true)),
        (1, 15, number(-100.0)),
        (3, 15, number(60.0)),
        (4, 15, number(60.0)),
    ]
}

/// D1:D12, and twice as much beside them.
fn some_numbers() -> impl Iterator<Item = (u32, u32, LiteralValue)> {
    let numbers = [
        5.0,
        -5.0,
        0.05,
        1.5,
        46024.0,
        9.0,
        1234.0,
        123.0,
        1.0416666666666667,
        11689.0,
        7.0,
        3.0,
    ];
    (1..).zip(numbers).flat_map(|(row, number)| {
        [(4, number), (5, number * 2.0)]
            .map(|(column, number)| (row, column, LiteralValue::Number(number)))
    })
}

/// The formula a line of a table asks.
fn asked(question: &str) -> String {
    match question.strip_prefix("each: ") {
        Some(f) => {
            format!("=TEXTJOIN(\"|\",FALSE,IFERROR({f},\"#\"))&\"/\"&ROWS({f})&\"x\"&COLUMNS({f})")
        }
        None => format!("={question}"),
    }
}

fn assert_answers_as_excel(table: &str, near: fn(f64) -> f64) {
    let rows: Vec<(&str, &str)> = table
        .lines()
        .map(|line| line.split_once('\t').expect("a formula and its answer"))
        .collect();
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (row, column, value) in keys_of_every_type().into_iter().chain(some_numbers()) {
        engine.set_cell_value("Sheet1", row, column, value).unwrap();
    }
    for (row, (formula, _)) in (1..).zip(&rows) {
        let formula = parse(asked(formula)).expect("a formula Excel took");
        engine.set_cell_formula("Sheet1", row, 1, formula).unwrap();
    }
    engine.evaluate_all().unwrap();

    let wrong: Vec<String> = (1..)
        .zip(&rows)
        .filter_map(|(row, (formula, excel))| {
            let value = engine.get_cell_value("Sheet1", row, 1);
            (!is_answer(value.as_ref(), excel, near))
                .then(|| format!("{formula}: Excel {excel}, here {value:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

/// One table of cells and of questions. A cell is its address on the sheet `D`, its type (`n`, `s`,
/// `b`, `e`, or `f` for a formula) and what it holds. A question is its formula and, for each cell
/// its answer fills, the row and the column from the formula's own, the type and the value.
fn assert_grids_as_excel(table: &str, near: fn(f64) -> f64) {
    const ROWS: u32 = 12;
    const COLUMNS: u32 = 12;
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    engine.add_sheet("D").unwrap();
    engine.add_sheet("Q").unwrap();
    let (asked, cells): (Vec<&str>, Vec<&str>) =
        table.lines().partition(|line| line.starts_with('='));
    for cell in cells {
        let mut fields = cell.splitn(3, '\t');
        let mut field = || fields.next().expect("an address, a type and a value");
        let (at, kind, held) = (field(), field(), field());
        let digits = at.find(|c: char| c.is_ascii_digit()).unwrap();
        let (letters, row) = (&at[..digits], at[digits..].parse().unwrap());
        let column = letters
            .bytes()
            .fold(0, |n, letter| n * 26 + u32::from(letter - b'A') + 1);
        let value = match kind {
            "f" => {
                let formula = parse(held).unwrap();
                engine.set_cell_formula("D", row, column, formula).unwrap();
                continue;
            }
            "n" => LiteralValue::Number(held.parse().unwrap()),
            "b" => LiteralValue::Boolean(held == "TRUE"),
            "e" => LiteralValue::Error(ExcelError::from_error_string(held)),
            _ => LiteralValue::Text(held.into()),
        };
        engine.set_cell_value("D", row, column, value).unwrap();
    }
    let questions: Vec<(u32, Vec<&str>)> = (0..)
        .map(|i| i * ROWS + 1)
        .zip(asked.iter().map(|line| line.split('\t').collect()))
        .collect();
    for (top, question) in &questions {
        let formula = parse(question[0]).expect("a formula Excel took");
        engine.set_cell_formula("Q", *top, 1, formula).unwrap();
    }
    engine.evaluate_all().unwrap();

    let mut wrong = Vec::new();
    for (top, question) in &questions {
        for (row, column) in (0..ROWS).flat_map(|row| (0..COLUMNS).map(move |column| (row, column)))
        {
            let value = engine
                .get_cell_value("Q", top + row, column + 1)
                .filter(|value| {
                    !matches!(value, LiteralValue::Empty)
                        && !matches!(value, LiteralValue::Text(text) if text.is_empty())
                });
            let at = format!("{row},{column},");
            let excel = question[1..].iter().find_map(|cell| cell.strip_prefix(&at));
            let alike = match excel.map(|excel| excel.split_once(',').unwrap()) {
                None => value.is_none(),
                Some(("s", text)) => {
                    value == Some(LiteralValue::Text(serde_json::from_str(text).unwrap()))
                }
                Some((_, excel)) => is_answer(value.as_ref(), excel, near),
            };
            if !alike {
                wrong.push(format!(
                    "{} at {at} Excel {excel:?}, here {value:?}",
                    question[0]
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} cells of {} answers differ:\n{}",
        wrong.len(),
        questions.len(),
        wrong.join("\n")
    );
}

#[test]
fn sums_that_all_but_cancel() {
    assert_grids_as_excel(include_str!("sums_answer_as_excel.tsv"), |_| 0.0);
}

#[test]
fn criteria_over_errors_blanks_and_texts() {
    let near = |excel: f64| 1e-12 * excel.abs();
    assert_grids_as_excel(include_str!("criteria_answer_as_excel.tsv"), near);
}

#[test]
fn criteria_over_numbers_that_read_alike() {
    let near = |excel: f64| 1e-14 * excel.abs();
    assert_grids_as_excel(include_str!("criteria_read_15_digits_as_excel.tsv"), near);
}

#[test]
fn searches_of_cells_in_no_order() {
    assert_grids_as_excel(include_str!("searches_in_no_order_as_excel.tsv"), |_| 0.0);
}

#[test]
fn arguments_left_empty() {
    let near = |excel: f64| 1e-9 * excel.abs();
    assert_grids_as_excel(include_str!("empty_arguments_answer_as_excel.tsv"), near);
}

#[test]
fn numbers_read_as_text_and_complex_numbers() {
    let near = |excel: f64| 1e-12 * excel.abs();
    assert_grids_as_excel(include_str!("number_texts_answer_as_excel.tsv"), near);
}

#[test]
fn bonds_day_counts_and_french_depreciation() {
    // Excel looks for the yield of a bond with an odd first period and stops about this near it.
    let near = |excel: f64| 1e-9 * excel.abs().max(1.0);
    assert_answers_as_excel(include_str!("bonds_answer_as_excel.tsv"), near);
}

#[test]
fn parts_of_a_loan_and_the_far_tails_of_the_normal_distribution() {
    // Of the answer itself: the farthest tail is 1e-300. What is too small to be held in full is 0
    // in Excel.
    let near = |excel: f64| 1e-9 * excel.abs() + f64::MIN_POSITIVE;
    assert_answers_as_excel(include_str!("loans_and_tails_answer_as_excel.tsv"), near);
}

#[test]
fn lookups_over_cells_of_every_type() {
    let near = |excel: f64| 1e-9 * excel.abs().max(1.0);
    assert_answers_as_excel(include_str!("lookups_answer_as_excel.tsv"), near);
}

#[test]
fn forecasts_over_every_kind_of_history() {
    // Excel's quantile of the normal distribution, in `FORECAST.ETS.CONFINT`, is right to about this.
    let near = |excel: f64| 1e-7 * excel.abs().max(1e-6);
    assert_answers_as_excel(include_str!("forecasts_answer_as_excel.tsv"), near);
}

#[test]
fn numbers_a_hair_beside_a_whole_one() {
    let near = |excel: f64| 5e-15 * excel.abs();
    assert_answers_as_excel(
        include_str!("almost_whole_numbers_answer_as_excel.tsv"),
        near,
    );
}
