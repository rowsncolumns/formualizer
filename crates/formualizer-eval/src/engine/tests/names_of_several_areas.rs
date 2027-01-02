//! A defined name that stands for several areas (`Both := =A1:A2,C1:C2`) reads, as the argument of
//! a function, as the areas in brackets do.

use crate::engine::named_range::{NameScope, NamedDefinition};
use crate::engine::{Engine, EvalConfig};
use crate::test_workbook::TestWorkbook;
use formualizer_common::{ExcelErrorKind, LiteralValue};
use formualizer_parse::parser::parse;

fn engine_of(names: &[(&str, &str)]) -> Engine<TestWorkbook> {
    let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (row, col, value) in [
        (1, 1, 1.0),
        (2, 1, 2.0),
        (1, 3, 4.0),
        (2, 3, 5.0),
        (1, 5, 30.0),
    ] {
        let value = LiteralValue::Number(value);
        engine.set_cell_value("Sheet1", row, col, value).unwrap();
    }
    for (name, formula) in names {
        define(&mut engine, name, formula, NameScope::Workbook);
    }
    engine
}

fn define(engine: &mut Engine<TestWorkbook>, name: &str, formula: &str, scope: NameScope) {
    let definition = NamedDefinition::Formula {
        ast: parse(formula).unwrap(),
        dependencies: Vec::new(),
        range_deps: Vec::new(),
    };
    engine.define_name(name, definition, scope).unwrap();
}

fn shown(engine: &mut Engine<TestWorkbook>, formulas: &[String]) -> Vec<Option<LiteralValue>> {
    for (row, formula) in (1..).zip(formulas) {
        let formula = parse(formula).unwrap();
        engine.set_cell_formula("Sheet1", row, 8, formula).unwrap();
    }
    engine.evaluate_all().unwrap();
    let rows = 1..=formulas.len() as u32;
    rows.map(|row| engine.get_cell_value("Sheet1", row, 8))
        .collect()
}

fn number(value: f64) -> Option<LiteralValue> {
    Some(LiteralValue::Number(value))
}

#[test]
fn reads_as_the_areas_in_brackets() {
    // Excel for Mac 16, 2 January 2027: both of them alike.
    let asked = [
        ("SUM(?)", "12"),
        ("SUM(?,E1)", "42"),
        ("SUM((?,E1))", "42"),
        ("COUNT(?)", "4"),
        ("COUNTA(?)", "4"),
        ("MAX(?)", "5"),
        ("MIN(?)", "1"),
        ("AVERAGE(?)", "3"),
        ("PRODUCT(?)", "40"),
        ("MEDIAN(?)", "3"),
        ("LARGE(?,2)", "4"),
        ("SMALL(?,2)", "2"),
        ("VARP(?)", "2.5"),
        ("RANK(C1,?)", "2"),
        ("QUARTILE(?,1)", "1.75"),
        ("SUBTOTAL(9,?)", "12"),
        ("SUMSQ(?)", "46"),
        ("DEVSQ(?)", "10"),
        ("AND(?)", "TRUE"),
        ("SUM(IF(TRUE,?))", "12"),
        ("SUM(CHOOSE(1,?))", "12"),
        ("AREAS(?)", "2"),
        ("INDEX(?,2,1)", "2"),
        ("INDEX(?,2,1,2)", "5"),
        ("SUM(INDEX(?,0,1,2))", "9"),
        ("INDEX(?,1,1,3)", "#REF!"),
        ("ISREF(?)", "TRUE"),
        ("ROWS(?)", "#REF!"),
        ("COLUMNS(?)", "#REF!"),
        ("ROW(?)", "#REF!"),
        ("COLUMN(?)", "#REF!"),
        ("?", "#VALUE!"),
        ("?+1", "#VALUE!"),
        ("SUM(?+0)", "#VALUE!"),
    ];
    let mut engine = engine_of(&[("Both", "=Sheet1!$A$1:$A$2,Sheet1!$C$1:$C$2")]);
    for areas in ["Both", "(A1:A2,C1:C2)"] {
        let formulas = asked.map(|(call, _)| format!("={}", call.replace('?', areas)));
        let shown = shown(&mut engine, &formulas);
        for ((_, excel), (formula, shown)) in asked.iter().zip(formulas.iter().zip(shown)) {
            let shown = match shown {
                Some(LiteralValue::Number(number)) => number.to_string(),
                Some(LiteralValue::Boolean(value)) => value.to_string().to_uppercase(),
                Some(LiteralValue::Error(error)) => error.kind.to_string(),
                other => format!("{other:?}"),
            };
            assert_eq!(&shown, excel, "{formula}");
        }
    }
}

#[test]
fn follows_an_edit_in_either_area() {
    let mut engine = engine_of(&[("Both", "=Sheet1!$A$1:$A$2,Sheet1!$C$1:$C$2")]);
    let formulas = ["=SUM(Both)".to_string(), "=H1*2".to_string()];
    assert_eq!(shown(&mut engine, &formulas), [number(12.0), number(24.0)]);
    for ((row, col), total) in [((2, 1), 20.0), ((1, 3), 26.0)] {
        let value = LiteralValue::Number(10.0);
        engine.set_cell_value("Sheet1", row, col, value).unwrap();
        engine.evaluate_all().unwrap();
        let read = |row| engine.get_cell_value("Sheet1", row, 8);
        assert_eq!([read(1), read(2)], [number(total), number(total * 2.0)]);
    }
}

#[test]
fn a_name_among_the_areas_is_its_own() {
    let names = [
        ("Left", "=Sheet1!$A$1:$A$2"),
        ("Both", "=Left,Sheet1!$C$1:$C$2"),
        ("All", "=Both,Sheet1!$E$1"),
    ];
    let mut engine = engine_of(&names);
    let formulas = ["=SUM(All)", "=AREAS(All)", "=INDEX(All,1,1,3)"].map(String::from);
    assert_eq!(
        shown(&mut engine, &formulas),
        [number(42.0), number(3.0), number(30.0)]
    );
}

#[test]
fn a_local_of_the_same_name_goes_first() {
    let mut engine = engine_of(&[("Both", "=Sheet1!$A$1:$A$2,Sheet1!$C$1:$C$2")]);
    let formulas = ["=LET(Both,7,SUM(Both))", "=LET(Both,A1:A2,SUM(Both))"].map(String::from);
    assert_eq!(shown(&mut engine, &formulas), [number(7.0), number(3.0)]);
}

#[test]
fn the_sheets_own_name_goes_before_the_workbooks() {
    let mut engine = engine_of(&[("Both", "=Sheet1!$A$1:$A$2,Sheet1!$C$1:$C$2")]);
    let sheet = engine.sheet_id("Sheet1").unwrap();
    let own = "=Sheet1!$A$1,Sheet1!$E$1";
    define(&mut engine, "Both", own, NameScope::Sheet(sheet));
    let formulas = ["=SUM(Both)".to_string()];
    assert_eq!(shown(&mut engine, &formulas), [number(31.0)]);
}

#[test]
fn an_area_that_is_gone_is_its_error() {
    let mut engine = engine_of(&[("Both", "=Sheet1!$A$1:$A$2,#REF!")]);
    let formulas = ["=SUM(Both)".to_string()];
    let shown = shown(&mut engine, &formulas);
    let Some(LiteralValue::Error(error)) = &shown[0] else {
        panic!("{shown:?}");
    };
    assert_eq!(error.kind, ExcelErrorKind::Ref);
}
