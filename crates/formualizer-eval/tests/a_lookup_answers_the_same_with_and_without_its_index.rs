//! The first three lookups in a long range walk its cells, the later ones ask an index built
//! from them. Which formula of a workbook comes first is not the same at every load, so the two
//! have to give one answer.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

/// `Sheet1` with 100 cells down column A and the same 100 along row 200: n + 0.25 in the n-th,
/// but for `cells`. The answers of `formula`, asked eight times on another sheet.
fn asked(cells: &[(u32, LiteralValue)], formula: &str) -> Vec<Option<LiteralValue>> {
    let mut e = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            enable_parallel: false,
            ..Default::default()
        },
    );
    for n in 1..=100u32 {
        let value = cells
            .iter()
            .find(|(at, _)| *at == n)
            .map_or(LiteralValue::Number(f64::from(n) + 0.25), |(_, v)| {
                v.clone()
            });
        e.set_cell_value("Sheet1", n, 1, value.clone()).unwrap();
        e.set_cell_value("Sheet1", 200, n, value).unwrap();
        // What a lookup returns: the place it found.
        for (r, c) in [(n, 2), (201, n)] {
            e.set_cell_value("Sheet1", r, c, LiteralValue::Number(f64::from(n)))
                .unwrap();
        }
    }
    for r in 1..=8 {
        e.set_cell_formula("Sheet2", r, 1, parse(formula).unwrap())
            .unwrap();
    }
    e.evaluate_all().unwrap();
    (1..=8).map(|r| e.get_cell_value("Sheet2", r, 1)).collect()
}

#[test]
fn what_a_walk_finds_the_index_finds() {
    let noon = LiteralValue::from_serial_number(46_000.5);
    assert!(matches!(noon, LiteralValue::DateTime(_)), "{noon:?}");
    let text = |s: &str| LiteralValue::Text(s.into());
    let cells = [
        (40, LiteralValue::Number(0.3)),
        (41, LiteralValue::Number(-0.0)),
        (42, LiteralValue::Number(3.0)),
        (43, noon),
        (44, LiteralValue::from_serial_number(46_001.0)),
        (45, LiteralValue::Number(0.1 + 0.2)),
        (46, LiteralValue::Number(20_000.000_000_000_004)),
        (47, text("Inf")),
        (48, text("nan")),
        (49, LiteralValue::Number(-7.0 - 5e-13)),
        (50, LiteralValue::Boolean(true)),
    ];
    for (needle, place) in [
        // 0.30000000000000004 is 0.3 to a lookup, and the first cell holding either is found.
        ("(0.1+0.2)", 40),
        ("0.3", 40),
        ("0", 41),
        ("(0.1*3*10)", 42),
        ("46000.5", 43),
        ("46001", 44),
        ("(20000+0.000000000004)", 46),
        ("\"inf\"", 47),
        ("\"NaN\"", 48),
        ("(0-7)", 49),
        ("TRUE", 50),
        ("7.25", 7),
        // No cell is that near.
        ("7.250000000002", 0),
        ("20000", 0),
        ("1", 0),
        ("\"0.3\"", 0),
        ("\"true\"", 0),
    ] {
        for formula in [
            "IFERROR(MATCH({},Sheet1!$A$1:$A$100,0),0)",
            "IFERROR(MATCH({},Sheet1!$A$200:$CV$200,0),0)",
            "IFERROR(VLOOKUP({},Sheet1!$A$1:$B$100,2,FALSE),0)",
            "IFERROR(HLOOKUP({},Sheet1!$A$200:$CV$201,2,FALSE),0)",
            "XLOOKUP({},Sheet1!$A$1:$A$100,Sheet1!$B$1:$B$100,0)",
        ] {
            let formula = format!("={}", formula.replace("{}", needle));
            let answers: Vec<f64> = asked(&cells, &formula)
                .into_iter()
                .map(|v| match v {
                    Some(LiteralValue::Number(n)) => n,
                    Some(LiteralValue::Int(n)) => n as f64,
                    other => panic!("{formula}: {other:?}"),
                })
                .collect();
            assert_eq!(answers, [f64::from(place); 8], "{formula}");
        }
    }
}

/// The first of two cells a hair apart is found, in whichever order they are.
#[test]
fn the_index_finds_the_first_of_two_numbers_a_hair_apart() {
    for base in [0.3, 1.0 / 3.0, 5.0, 1234.5, -2.7] {
        for hair in [-9e-13, -4e-13, 4e-13, 9e-13] {
            let cells = [
                (60, LiteralValue::Number(base + hair)),
                (70, LiteralValue::Number(base)),
            ];
            let formula = format!("=MATCH({base:?},Sheet1!$A$1:$A$100,0)");
            let answers = asked(&cells, &formula);
            assert!(
                answers
                    .iter()
                    .all(|v| *v == answers[0] && *v == Some(LiteralValue::Number(60.0))),
                "{formula} beside {hair}: {answers:?}"
            );
        }
    }
}
