//! What Excel (16.118 for Mac) answers where a formula has to be the very one Excel uses. Each table
//! holds a formula and its answer a line:
//!
//! - `bonds_answer_as_excel.tsv`: the securities, the day counts and French depreciation, on dates
//!   chosen to fall where the rules part: at month's ends, on and beside February 29, on coupon
//!   dates. A share of some 5,700 asked: even over the functions, the day-count bases and the
//!   frequencies.
//! - `loans_and_tails_answer_as_excel.tsv`: the interest and the principal of parts of a loan, for
//!   whole and broken periods, and the normal distribution as far out as a number goes.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

/// Whether `value` is Excel's answer, a number to within `near` of `excel`.
fn is_answer(value: Option<&LiteralValue>, excel: &str, near: fn(f64) -> f64) -> bool {
    let number = match value {
        Some(LiteralValue::Error(error)) => return error.kind.to_string() == excel,
        Some(LiteralValue::Number(number)) => *number,
        Some(LiteralValue::Int(number)) => *number as f64,
        _ => return false,
    };
    excel
        .parse::<f64>()
        .is_ok_and(|excel| (number - excel).abs() <= near(excel))
}

fn assert_answers_as_excel(table: &str, near: fn(f64) -> f64) {
    let rows: Vec<(&str, &str)> = table
        .lines()
        .map(|line| line.split_once('\t').expect("a formula and its answer"))
        .collect();
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (row, (formula, _)) in (1..).zip(&rows) {
        let formula = parse(format!("={formula}")).expect("a formula Excel took");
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
