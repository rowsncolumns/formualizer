//! A text criterion of `COUNTIF` and its family matches texts alone, as in Excel: no number and
//! no logical is one, however its cell came by it. A value typed or calculated since the sheet
//! was loaded is kept apart from the loaded ones until it is folded in with them, so an answer
//! that told the two apart would change when a workbook is opened again.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

const ROWS: u32 = 12;

/// Down the column: a text, a blank, a number, a logical, and again.
fn value(row: u32) -> LiteralValue {
    match row % 4 {
        1 => LiteralValue::Text(format!("item 3 of {row}")),
        2 => LiteralValue::Empty,
        3 => LiteralValue::Number(f64::from(row) + 0.3),
        _ => LiteralValue::Boolean(true),
    }
}

/// `formula` over A1:A12 of a workbook where the values were loaded, typed after the load, or
/// calculated; B1:B12 hold 1 each.
fn answer(how: &str, formula: &str) -> Option<LiteralValue> {
    let mut e = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            enable_parallel: false,
            ..Default::default()
        },
    );
    let mut load = e.begin_bulk_ingest_arrow();
    load.add_sheet("Sheet1", 2, 1024);
    for r in 1..=ROWS {
        let a = match how {
            "loaded" => value(r),
            _ => LiteralValue::Empty,
        };
        load.append_row("Sheet1", &[a, LiteralValue::Number(1.0)])
            .unwrap();
    }
    load.finish().unwrap();
    for r in 1..=ROWS {
        match (how, value(r)) {
            ("loaded", _) | (_, LiteralValue::Empty) => {}
            ("typed", v) => e.set_cell_value("Sheet1", r, 1, v).unwrap(),
            (_, v) => {
                let text = match v {
                    LiteralValue::Text(t) => format!("=\"{t}\""),
                    LiteralValue::Boolean(_) => "=1=1".to_string(),
                    LiteralValue::Number(n) => format!("={n}"),
                    other => panic!("{other:?}"),
                };
                e.set_cell_formula("Sheet1", r, 1, parse(&text).unwrap())
                    .unwrap();
            }
        }
    }
    e.set_cell_formula("Sheet2", 1, 1, parse(formula).unwrap())
        .unwrap();
    e.evaluate_all().unwrap();
    e.get_cell_value("Sheet2", 1, 1)
}

#[test]
fn a_loaded_a_typed_and_a_calculated_value_are_matched_alike() {
    for (criterion, matched) in [
        ("*", 3.0),
        ("*3*", 3.0),
        ("item*", 3.0),
        ("tru?", 0.0),
        ("?.3", 0.0),
        ("<>*3*", 9.0),
        ("<>item 3 of 1", 11.0),
        ("item 3 of 1", 1.0),
    ] {
        for formula in [
            "=COUNTIF(Sheet1!A1:A12,\"{}\")",
            "=COUNTIFS(Sheet1!B1:B12,1,Sheet1!A1:A12,\"{}\")",
            "=SUMIF(Sheet1!A1:A12,\"{}\",Sheet1!B1:B12)",
            "=SUMIFS(Sheet1!B1:B12,Sheet1!A1:A12,\"{}\")",
            "=IFERROR(AVERAGEIF(Sheet1!A1:A12,\"{}\",Sheet1!B1:B12)*COUNTIF(Sheet1!A1:A12,\"{}\"),0)",
        ] {
            let formula = formula.replace("{}", criterion);
            for how in ["loaded", "typed", "calculated"] {
                assert_eq!(
                    answer(how, &formula),
                    Some(LiteralValue::Number(matched)),
                    "{formula} over {how} values"
                );
            }
        }
    }
}
