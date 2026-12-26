//! What a lookup finds for a blank lookup value, and what a blank cell of its range answers to.
//!
//! Excel reads a blank lookup value of `MATCH`, `VLOOKUP` and `HLOOKUP` as 0, and in their exact
//! match no lookup value ever finds a blank cell: a blank looked up in blanks is `#N/A`.
//! `XLOOKUP` and `XMATCH` have a rule of their own: a blank lookup value finds the first blank
//! cell, and so does a 0 when no cell holds one.
//!
//! Each question is asked eight times over a short range and over one long enough to be
//! indexed (the index is built from the fourth question on), and every answer has to be the same.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

fn number(n: f64) -> LiteralValue {
    LiteralValue::Number(n)
}

/// Columns A to C of `Sheet1`, from row 1: A all blank · B `x`, blank, 0, blank, 7 · C 1 to
/// `rows`. Rows 101 to 103 hold the same three turned on their side. E1 is blank.
fn seeded(rows: u32) -> Engine<TestWorkbook> {
    let mut e = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            enable_parallel: false,
            ..Default::default()
        },
    );
    let mut set = |r: u32, c: u32, v: LiteralValue| {
        e.set_cell_value("Sheet1", r, c, v).unwrap();
    };
    for (at, value) in [
        (1, LiteralValue::Text("x".into())),
        (3, number(0.0)),
        (5, number(7.0)),
    ] {
        set(at, 2, value.clone());
        set(102, at, value);
    }
    for i in 1..=rows {
        set(i, 3, number(f64::from(i)));
        set(103, i, number(f64::from(i)));
    }
    e
}

fn shown(v: Option<LiteralValue>) -> String {
    match v {
        None | Some(LiteralValue::Empty) => "blank".into(),
        Some(LiteralValue::Number(n)) => n.to_string(),
        Some(LiteralValue::Int(n)) => n.to_string(),
        Some(LiteralValue::Error(e)) => e.kind.to_string(),
        Some(other) => format!("{other:?}"),
    }
}

/// `formula` with `{A}`, `{B}`, `{C}` written as the first `len` cells of the three columns and
/// `{ROW A}`, `{ROW B}`, `{ROW C}` as those of the three rows, asked eight times.
fn asked(formula: &str, len: u32) -> String {
    let last = formualizer_common::coord::col_letters_from_1based(len).unwrap();
    let mut text = formula.to_string();
    for (row, column) in [(101, "A"), (102, "B"), (103, "C")] {
        text = text
            .replace(
                &format!("{{{column}}}"),
                &format!("Sheet1!${column}$1:${column}${len}"),
            )
            .replace(
                &format!("{{ROW {column}}}"),
                &format!("Sheet1!$A${row}:${last}${row}"),
            )
            .replace("E1", "Sheet1!$E$1");
    }
    let mut e = seeded(len);
    for r in 1..=8 {
        e.set_cell_formula("Sheet2", r, 1, parse(&text).unwrap())
            .unwrap();
    }
    e.evaluate_all().unwrap();
    let answers: Vec<String> = (1..=8)
        .map(|r| shown(e.get_cell_value("Sheet2", r, 1)))
        .collect();
    assert!(
        answers.iter().all(|a| *a == answers[0]),
        "{text} answers {answers:?}"
    );
    answers[0].clone()
}

fn assert_answers(cases: &[(&str, &str)]) {
    for &(formula, expected) in cases {
        for len in [20, 90] {
            assert_eq!(asked(formula, len), expected, "{formula} over {len} cells");
        }
    }
}

#[test]
fn a_blank_finds_no_blank_cell_in_match_vlookup_and_hlookup() {
    assert_answers(&[
        ("=MATCH(E1,{A},0)", "#N/A"),
        ("=MATCH(E1,{ROW A},0)", "#N/A"),
        ("=VLOOKUP(E1,{A},1,FALSE)", "#N/A"),
        ("=HLOOKUP(E1,{ROW A},1,FALSE)", "#N/A"),
        ("=MATCH(E1,{C},0)", "#N/A"),
    ]);
}

#[test]
fn a_blank_finds_a_zero_in_match_vlookup_and_hlookup() {
    assert_answers(&[
        ("=MATCH(E1,{B},0)", "3"),
        ("=MATCH(E1,{ROW B},0)", "3"),
        ("=VLOOKUP(E1,{B},1,FALSE)", "0"),
        ("=HLOOKUP(E1,{ROW B},1,FALSE)", "0"),
        ("=MATCH(E1,{1;0;2},0)", "2"),
        ("=VLOOKUP(E1,{1,5;0,6},2,FALSE)", "6"),
        ("=HLOOKUP(E1,{1,0;5,6},2,FALSE)", "6"),
    ]);
}

#[test]
fn a_zero_finds_no_blank_cell_in_match_vlookup_and_hlookup() {
    assert_answers(&[
        ("=MATCH(0,{A},0)", "#N/A"),
        ("=MATCH(0,{ROW A},0)", "#N/A"),
        ("=MATCH(0,{B},0)", "3"),
        ("=VLOOKUP(0,{A},1,FALSE)", "#N/A"),
        ("=HLOOKUP(0,{ROW A},1,FALSE)", "#N/A"),
    ]);
}

#[test]
fn xlookup_and_xmatch_keep_their_own_rule() {
    assert_answers(&[
        ("=XMATCH(E1,{A})", "1"),
        ("=XMATCH(E1,{ROW A})", "1"),
        ("=XMATCH(E1,{B})", "2"),
        ("=XMATCH(E1,{ROW B})", "2"),
        ("=XLOOKUP(E1,{B},{C})", "2"),
        ("=XLOOKUP(E1,{ROW B},{ROW C})", "2"),
        ("=XMATCH(E1,{C})", "#N/A"),
        ("=XLOOKUP(E1,{C},{C})", "#N/A"),
        ("=XMATCH(E1,{C},0,-1)", "#N/A"),
        // A 0 finds a 0 before it finds a blank.
        ("=XMATCH(0,{B})", "3"),
        ("=XLOOKUP(0,{B},{C})", "3"),
        ("=XMATCH(0,{A})", "1"),
        ("=XLOOKUP(0,{A},{C})", "1"),
        ("=XLOOKUP(0,{ROW A},{ROW C})", "1"),
    ]);
}

#[test]
fn a_blank_in_an_approximate_match_is_still_zero() {
    assert_answers(&[
        ("=MATCH(E1,{C},1)", "#N/A"),
        ("=MATCH(E1,{0;1;2},1)", "1"),
        ("=VLOOKUP(E1,{0,5;1,6},2,TRUE)", "5"),
    ]);
}
