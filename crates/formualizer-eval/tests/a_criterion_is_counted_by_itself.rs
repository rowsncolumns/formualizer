//! `COUNTIF` and its family keep the cells a criterion matched for the next formula with the
//! same criterion over the same range. Two criteria that match different cells may not share
//! them: which of two formulas is calculated first is not the same at every load, so the answer
//! would not be either.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

/// The answers of `formulas`, written on a sheet of their own, in a workbook that calculates
/// them in the order written. A1:A4 of the first sheet hold 3, 3, 3.0000000000000004 and 5;
/// B1:B4 hold 10, 200, 3000 and 40000.
fn answers(formulas: &[&str]) -> Vec<Option<LiteralValue>> {
    let mut e = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            enable_parallel: false,
            ..Default::default()
        },
    );
    for (r, a, b) in [
        (1, 3.0, 10.0),
        (2, 3.0, 200.0),
        (3, 0.1 * 3.0 * 10.0, 3000.0),
        (4, 5.0, 40000.0),
    ] {
        for (c, v) in [(1, a), (2, b)] {
            e.set_cell_value("Sheet1", r, c, LiteralValue::Number(v))
                .unwrap();
        }
    }
    for (i, text) in formulas.iter().enumerate() {
        // Each reads the one above it, so it is calculated after it.
        let text = match i {
            0 => format!("={text}"),
            i => format!("={text}+0*D{i}"),
        };
        e.set_cell_formula("Sheet2", i as u32 + 1, 4, parse(&text).unwrap())
            .unwrap();
    }
    e.evaluate_all().unwrap();
    (1..=formulas.len() as u32)
        .map(|r| e.get_cell_value("Sheet2", r, 4))
        .collect()
}

#[test]
fn two_criteria_a_hair_apart_are_answered_the_same_whichever_is_asked_first() {
    for (formula, whole_answer, hair_answer) in [
        ("COUNTIF({A},{})", 2.0, 1.0),
        ("COUNTIFS({A},{},{B},\">0\")", 2.0, 1.0),
        ("SUMIF({A},{},{B})", 210.0, 3000.0),
        ("SUMIFS({B},{A},{})", 210.0, 3000.0),
        ("AVERAGEIF({A},{},{B})", 105.0, 3000.0),
        ("AVERAGEIFS({B},{A},{})", 105.0, 3000.0),
    ] {
        let formula = formula
            .replace("{A}", "Sheet1!A1:A4")
            .replace("{B}", "Sheet1!B1:B4");
        let (whole, hair) = (
            formula.replace("{}", "3"),
            formula.replace("{}", "0.1*3*10"),
        );
        let expected = |n: f64| Some(LiteralValue::Number(n));
        assert_eq!(
            answers(&[&whole, &hair]),
            [expected(whole_answer), expected(hair_answer)],
            "{whole}, then {hair}"
        );
        assert_eq!(
            answers(&[&hair, &whole]),
            [expected(hair_answer), expected(whole_answer)],
            "{hair}, then {whole}"
        );
    }
}
