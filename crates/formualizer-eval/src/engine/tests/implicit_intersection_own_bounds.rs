//! `@` reads the one cell of its operand on the formula's row or column by the operand's own
//! bounds, not by the cells in use: past the data `=@A:A` reads an empty cell, as `=A10` does,
//! and an empty cell stays blank inside the formula. A name, a table column, another sheet and
//! a call that answers a reference (`INDIRECT`) are read the same way, and so is the function
//! spelling a file stores, `SINGLE(…)`.

use crate::engine::named_range::{NameScope, NamedDefinition};
use crate::engine::{Engine, EvalConfig};
use crate::reference::{CellRef, Coord, RangeRef};
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::parse;

/// Sheet1 and Data hold 10, 20, … 50 in A1:A5 and in A1:E1; the table `Sales` is Data!C2:D9,
/// its first column `Qty` filled in rows 3 to 5.
fn engine(parallel: bool) -> Engine<TestWorkbook> {
    let mut e = Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            enable_parallel: parallel,
            ..Default::default()
        },
    );
    for sheet in ["Sheet1", "Data"] {
        let _ = e.add_sheet(sheet);
        for n in 1..=5u32 {
            let value = LiteralValue::Number(f64::from(n) * 10.0);
            e.set_cell_value(sheet, n, 1, value.clone()).unwrap();
            e.set_cell_value(sheet, 1, n, value).unwrap();
        }
    }
    for (row, qty) in [(3, 7.0), (4, 8.0), (5, 9.0)] {
        e.set_cell_value("Data", row, 3, LiteralValue::Number(qty))
            .unwrap();
    }
    let area = |e: &Engine<TestWorkbook>, sheet: &str, from: (u32, u32), to: (u32, u32)| {
        let sheet = e.sheet_id(sheet).unwrap();
        let cell = |(row, col)| CellRef::new(sheet, Coord::from_excel(row, col, true, true));
        RangeRef::new(cell(from), cell(to))
    };
    let sales = area(&e, "Data", (2, 3), (9, 4));
    e.define_table(
        "Sales",
        sales,
        true,
        vec!["Qty".into(), "Price".into()],
        false,
    )
    .unwrap();
    let whole = area(&e, "Data", (1, 1), (1_048_576, 1));
    let row = area(&e, "Data", (1, 1), (1, 16_384));
    let own = area(&e, "Data", (3, 1), (4, 1));
    let sheet1 = e.sheet_id("Sheet1").unwrap();
    let formula = |text: &str| NamedDefinition::Formula {
        ast: parse(text).unwrap(),
        dependencies: Vec::new(),
        range_deps: Vec::new(),
    };
    for (name, definition, scope) in [
        ("Whole", NamedDefinition::Range(whole), NameScope::Workbook),
        ("Row", NamedDefinition::Range(row), NameScope::Workbook),
        ("Open", formula("=Data!$A:$A"), NameScope::Workbook),
        ("Sold", formula("=Sales[Qty]"), NameScope::Workbook),
        (
            "Rate",
            NamedDefinition::Literal(LiteralValue::Number(0.5)),
            NameScope::Workbook,
        ),
        ("Own", NamedDefinition::Range(whole), NameScope::Workbook),
        ("Own", NamedDefinition::Range(own), NameScope::Sheet(sheet1)),
    ] {
        e.define_name(name, definition, scope).unwrap();
    }
    e
}

fn text(value: Option<LiteralValue>) -> String {
    match value {
        None | Some(LiteralValue::Empty) => "blank".into(),
        Some(LiteralValue::Number(n)) => n.to_string(),
        Some(LiteralValue::Int(n)) => n.to_string(),
        Some(LiteralValue::Boolean(b)) => b.to_string().to_uppercase(),
        Some(LiteralValue::Text(s)) => format!("{s:?}"),
        Some(LiteralValue::Error(e)) => e.kind.to_string(),
        Some(other) => format!("{other:?}"),
    }
}

/// Each formula alone in the cell given, with and without threads.
fn check(cases: &[((u32, u32), &str, &str)]) {
    for parallel in [false, true] {
        for ((row, col), formula, expected) in cases {
            let mut e = engine(parallel);
            e.set_cell_formula("Sheet1", *row, *col, parse(formula).unwrap())
                .unwrap();
            e.evaluate_all().unwrap();
            assert_eq!(
                text(e.get_cell_value("Sheet1", *row, *col)),
                *expected,
                "{formula} in row {row}, column {col}"
            );
        }
    }
}

const IN: (u32, u32) = (4, 8);
const PAST: (u32, u32) = (20, 8);

#[test]
fn a_column_is_read_on_the_formulas_row_past_the_data_too() {
    check(&[
        (IN, "=@A:A", "40"),
        (PAST, "=@A:A", "0"),
        (IN, "=@A1:A30", "40"),
        (PAST, "=@A1:A30", "0"),
        ((40, 8), "=@A1:A30", "#VALUE!"),
        (PAST, "=@A3:A", "0"),
        ((2, 8), "=@A3:A", "#VALUE!"),
        (PAST, "=SUM(@A:A,1)", "1"),
        ((1_048_576, 8), "=@A:A", "0"),
    ]);
}

/// With one cell in use the view of `A:A` is that one cell; it is not on the formula's row.
#[test]
fn a_column_with_only_its_first_cell_filled_is_blank_below_it() {
    for formula in ["=@F:F", "=SINGLE(F:F)"] {
        let mut e = engine(false);
        e.set_cell_value("Sheet1", 1, 6, LiteralValue::Text("Title".into()))
            .unwrap();
        e.set_cell_formula("Sheet1", 4, 8, parse(formula).unwrap())
            .unwrap();
        e.evaluate_all().unwrap();
        assert_eq!(text(e.get_cell_value("Sheet1", 4, 8)), "0", "{formula}");
    }
}

#[test]
fn a_row_is_read_in_the_formulas_column_past_the_data_too() {
    check(&[
        ((7, 3), "=@1:1", "30"),
        (IN, "=@1:1", "0"),
        (IN, "=@A1:J1", "0"),
        ((7, 12), "=@A1:J1", "#VALUE!"),
    ]);
}

#[test]
fn a_block_needs_the_formula_inside_it() {
    check(&[
        (IN, "=@A:B", "#VALUE!"),
        ((4, 1), "=@Data!A:B", "40"),
        ((4, 2), "=@Data!A:B", "0"),
        ((20, 1), "=@Data!A:B", "0"),
        ((20, 3), "=@Data!A:B", "#VALUE!"),
        ((9, 8), "=@Data!C2:D8", "#VALUE!"),
    ]);
}

#[test]
fn an_empty_cell_stays_blank_inside_the_formula() {
    check(&[
        (PAST, "=ISBLANK(@A:A)", "TRUE"),
        (PAST, "=ISBLANK(@A1:A30)", "TRUE"),
        (PAST, "=@A1:A30&\"/\"", "\"/\""),
        (PAST, "=@A:A=\"\"", "TRUE"),
        (PAST, "=IF(@A:A=\"\",\"none\",@A:A*2)", "\"none\""),
        (PAST, "=@A:A*2", "0"),
        (PAST, "=@A20=\"\"", "TRUE"),
        (IN, "=ISBLANK(@A:A)", "FALSE"),
        (PAST, "=ISBLANK(@Whole)", "TRUE"),
        (PAST, "=ISBLANK(SINGLE(A:A))", "TRUE"),
    ]);
}

#[test]
fn a_name_is_read_as_the_range_it_stands_for() {
    check(&[
        (IN, "=@Whole", "40"),
        (PAST, "=@Whole", "0"),
        ((7, 3), "=@Row", "30"),
        (IN, "=@Row", "0"),
        (IN, "=@Open", "40"),
        (PAST, "=@Open", "0"),
        (IN, "=@Sold", "8"),
        ((7, 8), "=@Sold", "0"),
        (PAST, "=@Sold", "#VALUE!"),
        (IN, "=@Rate", "0.5"),
        (IN, "=@Nothing", "#NAME?"),
        // The sheet's own name before the workbook's.
        (IN, "=@Own", "40"),
        ((5, 8), "=@Own", "#VALUE!"),
    ]);
}

#[test]
fn a_table_column_another_sheet_and_a_call_are_read_the_same() {
    check(&[
        (IN, "=@Sales[Qty]", "8"),
        ((7, 8), "=@Sales[Qty]", "0"),
        ((7, 8), "=ISBLANK(@Sales[Qty])", "TRUE"),
        (PAST, "=@Sales[Qty]", "#VALUE!"),
        (IN, "=@Data!A:A", "40"),
        (PAST, "=@Data!A:A", "0"),
        (IN, "=@INDIRECT(\"A:A\")", "40"),
        (PAST, "=@INDIRECT(\"A:A\")", "0"),
        (IN, "=@INDIRECT(\"Sold\")", "8"),
        (PAST, "=@OFFSET(A1,0,0,30,1)", "0"),
        (IN, "=@INDEX(A1:B30,0,1)", "40"),
    ]);
}

/// What is no reference keeps its first value.
#[test]
fn an_array_answers_its_first_value() {
    check(&[
        (PAST, "=@{3,4}", "3"),
        (PAST, "=@SEQUENCE(3)", "1"),
        (PAST, "=@(A1:A5*2)", "20"),
        (PAST, "=@#REF!", "#REF!"),
    ]);
}

#[test]
fn a_cell_filled_past_the_old_data_reaches_the_formula() {
    for narrow in [false, true] {
        let mut e = engine(false);
        e.config.narrow_recalculation = narrow;
        let formulas = [
            "=@A:A",
            "=IF(@A:A=\"\",\"none\",@A:A*2)",
            "=SINGLE(A:A)",
            "=@Data!A:A",
            "=@Whole",
            "=@Open",
            "=@INDIRECT(\"A:A\")",
            "=@A3:A",
        ];
        for (i, formula) in formulas.iter().enumerate() {
            e.set_cell_formula("Sheet1", 20, 8 + i as u32, parse(formula).unwrap())
                .unwrap();
        }
        e.evaluate_all().unwrap();
        for sheet in ["Sheet1", "Data"] {
            e.set_cell_value(sheet, 20, 1, LiteralValue::Number(6.0))
                .unwrap();
        }
        e.evaluate_all().unwrap();
        for (i, formula) in formulas.iter().enumerate() {
            let expected = if formula.contains("*2") { "12" } else { "6" };
            assert_eq!(
                text(e.get_cell_value("Sheet1", 20, 8 + i as u32)),
                expected,
                "{formula}"
            );
        }
    }
}
