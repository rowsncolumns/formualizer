//! `LOOKUP`, `VLOOKUP` and `HLOOKUP` with TRUE and `MATCH` with 1 and -1 pass over the blank cells
//! and the errors of the range they search, and the position they find is a position in the whole
//! range. They pass over the values of another type than the one looked up as well, and in a range
//! in no order they end where Excel's search ends: by halving, or with -1 from the first cell on.
//!
//! `XLOOKUP` and `XMATCH` for the next smaller or the next larger item pass over nothing: they have
//! every cell in one order, numbers, text, logicals, errors and blank cells.

use formualizer_common::{ExcelErrorKind, LiteralValue};
use formualizer_eval::engine::named_range::{NameScope, NamedDefinition};
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::reference::{CellRef, Coord, RangeRef};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

type Book = Engine<TestWorkbook>;

fn number(n: f64) -> LiteralValue {
    LiteralValue::Number(n)
}

fn text(s: &str) -> LiteralValue {
    LiteralValue::Text(s.into())
}

fn put(book: &mut Book, row: u32, col: u32, value: LiteralValue) {
    book.set_cell_value("Sheet1", row, col, value).unwrap();
}

fn rows(book: &Book, first: u32, last: u32, cols: (u32, u32)) -> RangeRef {
    let sheet = book.sheet_id("Sheet1").unwrap();
    let cell = |row: u32, col: u32| CellRef::new(sheet, Coord::from_excel(row, col, true, true));
    RangeRef::new(cell(first, cols.0), cell(last, cols.1))
}

/// 10, 20 … 60 in C1:C6 with v1 … v6 beside them, and the same in rows 300 and 301 from column X.
/// F1:F8 holds 10, a blank, 20, an error, 30, a blank, 40, 50 with w1 … w8 beside them.
/// NAMED is C1:D50, and TABLE holds the same in T101:U150, headings in its first row.
fn book() -> Book {
    let mut book = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for i in 1..=6u32 {
        for (row, col) in [(i, 3), (300, 23 + i), (101 + i, 20)] {
            put(&mut book, row, col, number(f64::from(i) * 10.0));
        }
        for (row, col) in [(i, 4), (301, 23 + i), (101 + i, 21)] {
            put(&mut book, row, col, text(&format!("v{i}")));
        }
    }
    for (row, n) in [(1, 10.0), (3, 20.0), (5, 30.0), (7, 40.0), (8, 50.0)] {
        put(&mut book, row, 6, number(n));
    }
    book.set_cell_formula("Sheet1", 4, 6, parse("=1/0").unwrap())
        .unwrap();
    for row in 1..=8u32 {
        put(&mut book, row, 7, text(&format!("w{row}")));
    }
    let named = rows(&book, 1, 50, (3, 4));
    book.define_name("NAMED", NamedDefinition::Range(named), NameScope::Workbook)
        .unwrap();
    let table = rows(&book, 101, 150, (20, 21));
    book.define_table(
        "TABLE",
        table,
        true,
        vec!["key".into(), "val".into()],
        false,
    )
    .unwrap();
    book
}

fn answers(book: &mut Book, formulas: &[&str]) -> Vec<String> {
    for (i, formula) in formulas.iter().enumerate() {
        book.set_cell_formula("Sheet1", 200 + i as u32, 30, parse(formula).unwrap())
            .unwrap();
    }
    book.evaluate_all().unwrap();
    (0..formulas.len())
        .map(
            |i| match book.get_cell_value("Sheet1", 200 + i as u32, 30) {
                Some(LiteralValue::Text(s)) => s,
                Some(LiteralValue::Number(n)) => n.to_string(),
                Some(LiteralValue::Int(n)) => n.to_string(),
                Some(LiteralValue::Error(e)) => e.kind.to_string(),
                other => format!("{other:?}"),
            },
        )
        .collect()
}

fn check(book: &mut Book, expected: &[(&str, &str)]) {
    let formulas: Vec<&str> = expected.iter().map(|(f, _)| *f).collect();
    let got = answers(book, &formulas);
    let wrong: Vec<String> = expected
        .iter()
        .zip(&got)
        .filter(|((_, want), got)| want != got)
        .map(|((f, want), got)| format!("{f} is {got}, not {want}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_range_longer_than_its_values_answers_like_the_values_alone() {
    let mut book = book();
    check(
        &mut book,
        &[
            ("=VLOOKUP(35,C1:D6,2)", "v3"),
            ("=VLOOKUP(35,C1:D100,2)", "v3"),
            ("=VLOOKUP(35,C1:D100,2,TRUE)", "v3"),
            ("=VLOOKUP(35,C:D,2,TRUE)", "v3"),
            ("=VLOOKUP(5,C1:D6,2)", "#N/A"),
            ("=VLOOKUP(5,C1:D100,2)", "#N/A"),
            ("=VLOOKUP(99,C1:D100,2)", "v6"),
            ("=HLOOKUP(35,X300:AZ301,2)", "v3"),
            ("=HLOOKUP(5,X300:AZ301,2)", "#N/A"),
            ("=LOOKUP(35,C1:C100,D1:D100)", "v3"),
            ("=LOOKUP(35,C1:D100)", "v3"),
            ("=LOOKUP(9E99,C1:C100)", "60"),
            ("=LOOKUP(5,C1:C100,D1:D100)", "#N/A"),
            ("=LOOKUP(35,X300:AZ300,X301:AZ301)", "v3"),
            ("=MATCH(35,C1:C100)", "3"),
            ("=MATCH(5,C1:C100)", "#N/A"),
            ("=XLOOKUP(35,C1:C100,D1:D100,,-1)", "v3"),
            ("=XLOOKUP(35,C1:C100,D1:D100,,1)", "v4"),
            ("=XLOOKUP(5,C1:C100,D1:D100,\"none\",-1)", "none"),
            ("=XMATCH(35,C1:C100,-1)", "3"),
            ("=XMATCH(35,C1:C100,1,-1)", "4"),
            ("=XMATCH(35,C1:C100,-1,2)", "3"),
            ("=XMATCH(5,C1:C100,-1)", "#N/A"),
            ("=XMATCH(-5,C1:C100,1)", "1"),
        ],
    );
}

#[test]
fn a_blank_and_an_error_among_the_values_are_passed_over() {
    let mut book = book();
    check(
        &mut book,
        &[
            ("=VLOOKUP(25,F1:G8,2)", "w3"),
            ("=VLOOKUP(15,F1:G8,2)", "w1"),
            ("=VLOOKUP(35,F1:G8,2)", "w5"),
            ("=VLOOKUP(99,F1:G20,2)", "w8"),
            ("=LOOKUP(45,F1:F8,G1:G8)", "w7"),
            ("=MATCH(25,F1:F8)", "3"),
            ("=MATCH(9,F1:F8)", "#N/A"),
            ("=XLOOKUP(25,F1:F8,G1:G8,,1)", "w5"),
            ("=XMATCH(25,F1:F8,-1)", "3"),
            // The halving meets the error in F4 and the blank F2, both larger than any number.
            ("=XMATCH(25,F1:F8,-1,2)", "1"),
            ("=XMATCH(60,F1:F8,1)", "4"),
            ("=XMATCH(60,F1:F8,1,-1)", "4"),
            // The last value for which something holds: an error stands where it does not.
            ("=LOOKUP(2,1/(F1:F3<>\"\"),G1:G3)", "w3"),
            ("=LOOKUP(2,1/(C1:C100<>\"\"),D1:D100)", "v6"),
            ("=LOOKUP(2,1/((C1:C100>15)*(C1:C100<45)),D1:D100)", "v4"),
            ("=MATCH(2,1/(C1:C100=20))", "2"),
            ("=MATCH(2,1/(C1:C100=21))", "#N/A"),
            ("=LOOKUP(2,1/(C1:C100=21),D1:D100)", "#N/A"),
        ],
    );
}

#[test]
fn a_name_a_table_column_and_an_array_are_searched_the_same_way() {
    let mut book = book();
    check(
        &mut book,
        &[
            ("=VLOOKUP(35,NAMED,2)", "v3"),
            ("=LOOKUP(35,NAMED)", "v3"),
            ("=VLOOKUP(35,TABLE,2)", "v3"),
            ("=LOOKUP(35,TABLE[key],TABLE[val])", "v3"),
            ("=MATCH(35,TABLE[key])", "3"),
            ("=XLOOKUP(35,TABLE[key],TABLE[val],,1)", "v4"),
            ("=XMATCH(5,TABLE[key],-1)", "#N/A"),
            ("=VLOOKUP(35,HSTACK(C1:C20,D1:D20),2)", "v3"),
            ("=MATCH(35,TAKE(C1:C20,15))", "3"),
            // Ascending values read as descending ones: the first is below 35 already.
            ("=MATCH(35,TAKE(C1:C20,15),-1)", "#N/A"),
            ("=MATCH(35,C1:C20,-1)", "#N/A"),
            ("=MATCH(5,C1:C20,-1)", "6"),
            ("=MATCH(35,C20:C1)", "3"),
            ("=VLOOKUP(35,D20:C1,2)", "v3"),
            ("=LOOKUP(35,C20:C1,D20:D1)", "v3"),
            ("=LOOKUP(35,TAKE(C1:C20,15),D1:D15)", "v3"),
            ("=XMATCH(5,TAKE(C1:C20,15),-1)", "#N/A"),
        ],
    );
}

#[test]
fn a_descending_range_may_be_longer_than_its_values() {
    let mut book = book();
    for i in 0..10u32 {
        put(&mut book, 1 + i, 9, number(f64::from(100 - i * 10)));
        if i != 4 {
            put(&mut book, 1 + i, 10, number(f64::from(100 - i * 10)));
        }
    }
    check(
        &mut book,
        &[
            ("=MATCH(35,I1:I10,-1)", "7"),
            ("=MATCH(35,I1:I90,-1)", "7"),
            ("=MATCH(-5,I1:I90,-1)", "10"),
            ("=MATCH(101,I1:I90,-1)", "#N/A"),
            ("=MATCH(35,J1:J90,-1)", "7"),
            ("=MATCH(55,J1:J10,-1)", "4"),
            // A blank cell is larger than any number, so these cells do not descend for it.
            ("=XMATCH(35,J1:J90,1,-2)", "90"),
            ("=XMATCH(35,J1:J90,-1,-2)", "#N/A"),
            ("=XMATCH(35,I1:I10,1,-2)", "7"),
            ("=XMATCH(35,I1:I10,-1,-2)", "8"),
        ],
    );
}

#[test]
fn nothing_but_blanks_or_errors_is_found_only_as_a_larger_item() {
    let mut book = book();
    for row in 1..=3 {
        book.set_cell_formula("Sheet1", row, 12, parse("=1/0").unwrap())
            .unwrap();
    }
    check(
        &mut book,
        &[
            ("=LOOKUP(5,M1:M9)", "#N/A"),
            ("=VLOOKUP(5,M1:N90,2)", "#N/A"),
            ("=MATCH(0,M1:M9)", "#N/A"),
            ("=XMATCH(0,M1:M9,-1)", "#N/A"),
            ("=XMATCH(0,M1:M9,1)", "1"),
            ("=XMATCH(0,M1:M9,1,-1)", "9"),
            ("=XLOOKUP(5,M:M,D:D,\"none\",-1)", "none"),
            ("=LOOKUP(5,L1:L3)", "#N/A"),
            ("=MATCH(5,L1:L3)", "#N/A"),
            ("=XMATCH(5,L1:L3,-1)", "#N/A"),
            ("=XMATCH(5,L1:L3,1)", "1"),
        ],
    );
}

#[test]
fn an_empty_text_is_text_and_a_type_is_searched_for_among_its_own() {
    let mut book = book();
    // A heading, two numbers and what a formula shows as nothing, down to row 40.
    put(&mut book, 1, 15, text("Limit"));
    for (row, n) in [(2, 10.0), (3, 20.0)] {
        put(&mut book, row, 15, number(n));
    }
    for row in 4..=39 {
        book.set_cell_formula("Sheet1", row, 15, parse("=\"\"").unwrap())
            .unwrap();
    }
    for row in 1..=40 {
        put(&mut book, row, 16, number(f64::from(row)));
    }
    check(
        &mut book,
        &[
            ("=VLOOKUP(99,O1:P40,2)", "3"),
            ("=VLOOKUP(15,O1:P40,2)", "2"),
            ("=VLOOKUP(5,O1:P40,2)", "#N/A"),
            ("=MATCH(99,O1:O40)", "3"),
            ("=LOOKUP(TRUE,O1:O40,P1:P40)", "#N/A"),
            ("=LOOKUP(\"\",O4:O40,P4:P40)", "39"),
            ("=LOOKUP(\"a\",C1:C100,D1:D100)", "#N/A"),
        ],
    );
}

/// What Excel for Mac 16.118 answers over these cells. A whole column is halved over all its
/// 1,048,576 rows, so every middle but the last ones falls below the values and the search ends
/// elsewhere than over the rows that hold something.
#[test]
fn a_whole_column_in_no_order_is_halved_over_all_its_rows() {
    for (cells, answers) in [
        (
            "11 9 18 14 1 21 26 29 3 9 21",
            &[
                ("=MATCH(29.5,A:A)", "11"),
                ("=MATCH(5,A:A)", "#N/A"),
                ("=MATCH(3.5,A:A)", "#N/A"),
                ("=MATCH(99,A:A)", "11"),
                ("=VLOOKUP(5,A:A,1)", "#N/A"),
                ("=LOOKUP(5,A:A)", "#N/A"),
            ][..],
        ),
        (
            "_ 17 27 29 4 8 27",
            &[
                ("=MATCH(24.5,A:A)", "2"),
                ("=MATCH(10,A:A)", "#N/A"),
                ("=MATCH(22.5,A:A)", "2"),
                ("=MATCH(99,A:A)", "7"),
                ("=VLOOKUP(24.5,A:A,1)", "17"),
                ("=LOOKUP(24.5,A:A)", "17"),
                ("=VLOOKUP(10,A:A,1)", "#N/A"),
                ("=LOOKUP(10,A:A)", "#N/A"),
                ("=VLOOKUP(99,A:A,1)", "27"),
                ("=LOOKUP(99,A:A)", "27"),
            ][..],
        ),
        (
            "_ _ _ _ 15 22 1 _ _ 16",
            &[
                ("=MATCH(8.5,A:A)", "#N/A"),
                ("=MATCH(26,A:A)", "10"),
                ("=MATCH(11.5,A:A)", "#N/A"),
                ("=MATCH(99,A:A)", "10"),
                ("=VLOOKUP(8.5,A:A,1)", "#N/A"),
                ("=LOOKUP(8.5,A:A)", "#N/A"),
                ("=VLOOKUP(11.5,A:A,1)", "#N/A"),
                ("=LOOKUP(11.5,A:A)", "#N/A"),
            ][..],
        ),
    ] {
        let mut book = Engine::new(TestWorkbook::new(), EvalConfig::default());
        for (row, cell) in (1..).zip(cells.split(' ')) {
            match cell.parse() {
                Ok(n) => put(&mut book, row, 1, number(n)),
                Err(_) if cell == "_" => {}
                Err(_) => put(&mut book, row, 1, text(cell)),
            }
        }
        check(&mut book, answers);
    }
}

#[test]
fn a_range_in_no_order_ends_where_the_halving_ends() {
    let mut book = book();
    for (row, n) in [(1, 30.0), (2, 10.0), (3, 20.0), (4, 50.0), (5, 40.0)] {
        put(&mut book, row, 18, number(n));
        put(&mut book, row, 19, number(f64::from(row)));
    }
    // 60, 50 … 10 with d1 … d6 beside them.
    for i in 1..=6u32 {
        put(&mut book, i, 24, number(f64::from(70 - i * 10)));
        put(&mut book, i, 25, text(&format!("d{i}")));
    }
    check(
        &mut book,
        &[
            ("=VLOOKUP(25,R1:S5,2)", "3"),
            ("=LOOKUP(9E99,R1:R5)", "40"),
            ("=MATCH(25,R1:R5)", "3"),
            ("=MATCH(25,R1:R50)", "3"),
            ("=MATCH(25,{30;10;20;50;40})", "3"),
            ("=MATCH(25,R1:R5,-1)", "1"),
            ("=MATCH(15,R1:R5,-1)", "1"),
            ("=MATCH(0,{3,2,2},-1)", "3"),
            // A block of rows and columns is searched in order or not at all.
            ("=MATCH(25,R1:S5)", "#N/A"),
            // The nearest value needs no order.
            ("=XLOOKUP(25,R1:R5,S1:S5,,1)", "1"),
            ("=XLOOKUP(25,R1:R5,S1:S5,,-1)", "3"),
            ("=XLOOKUP(35,X1:X6,Y1:Y6,,-1)", "d4"),
            ("=XLOOKUP(35,X1:X6,Y1:Y6,,1)", "d3"),
            ("=XLOOKUP(35,X1:X90,Y1:Y90,\"none\",1)", "d3"),
            ("=XLOOKUP(65,X1:X6,Y1:Y6,\"none\",1)", "none"),
            ("=XMATCH(35,X1:X6,1)", "3"),
            // The last of two equal ones when the search starts at the end.
            ("=XLOOKUP(2,{1,2,2,3},{1,2,3,4},,-1,-1)", "3"),
            ("=XLOOKUP(2,{1,2,2,3},{1,2,3,4},,-1)", "2"),
            // Search modes 2 and -2 halve too.
            ("=XLOOKUP(35,X1:X6,Y1:Y6,,1,-2)", "d3"),
            ("=XLOOKUP(35,X1:X6,Y1:Y6,,-1,-2)", "d4"),
            (
                "=XLOOKUP(46523,{9700;\"xyz\";\"xyz\";160726;204100;510300},{10;22;24;32;35;37},0,1,2)",
                "22",
            ),
        ],
    );
}

#[test]
fn a_value_of_another_type_is_not_found() {
    let mut book = book();
    check(
        &mut book,
        &[
            ("=VLOOKUP(\"x\",C1:D6,2)", "#N/A"),
            ("=VLOOKUP(\"x\",C1:D100,2)", "#N/A"),
            ("=VLOOKUP(5,D1:D6,1)", "#N/A"),
            ("=HLOOKUP(\"x\",X300:AC301,2)", "#N/A"),
            ("=LOOKUP(\"a\",C1:C6,D1:D6)", "#N/A"),
            ("=MATCH(\"a\",C1:C6)", "#N/A"),
            ("=MATCH(TRUE,C1:C6)", "#N/A"),
            ("=XLOOKUP(\"a\",C1:C6,D1:D6,\"none\")", "none"),
            // Any number is smaller than any text.
            ("=XLOOKUP(\"a\",C1:C6,D1:D6,\"none\",-1)", "v6"),
            ("=XLOOKUP(\"a\",C1:C6,D1:D6,\"none\",1)", "none"),
            ("=XLOOKUP(\"a\",C1:C7,D1:D7,\"none\",1)&\"\"", ""),
            // A blank lookup value is 0.
            ("=LOOKUP(Z99,C1:C6,D1:D6)", "#N/A"),
            ("=MATCH(Z99,{-1;1})", "1"),
        ],
    );
}

#[test]
fn a_lookup_value_that_is_an_error_is_the_answer() {
    let mut book = book();
    let formulas = [
        "=VLOOKUP(1/0,C1:D6,2)",
        "=VLOOKUP(1/0,C1:D6,2,FALSE)",
        "=VLOOKUP(1/0,{1,2;3,4},2)",
        "=HLOOKUP(1/0,X300:AC301,2)",
        "=HLOOKUP(1/0,X300:AC301,2,FALSE)",
        "=LOOKUP(1/0,C1:C6)",
        "=MATCH(1/0,C1:C6)",
        "=XLOOKUP(1/0,C1:C6,D1:D6,\"none\",-1)",
        "=XMATCH(1/0,C1:C6,1)",
    ];
    check(&mut book, &formulas.map(|f| (f, "#DIV/0!")));
    check(&mut book, &[("=VLOOKUP(NA(),C1:D6,2)", "#N/A")]);
}

/// Many formulas share what is known about a range; an edit in it is seen by all of them.
#[test]
fn an_edit_in_a_range_many_formulas_search_is_seen() {
    let mut book = Engine::new(TestWorkbook::new(), EvalConfig::default());
    book.add_sheet("Out").unwrap();
    for row in 1..=100u32 {
        put(&mut book, row, 1, number(f64::from(row)));
        put(&mut book, row, 2, number(f64::from(row * 2)));
    }
    for row in 1..=20u32 {
        let formula = format!("=VLOOKUP({row}.5,Sheet1!$A$1:$B$300,2)");
        book.set_cell_formula("Out", row, 1, parse(&formula).unwrap())
            .unwrap();
    }
    let at = |book: &Book, row| book.get_cell_value("Out", row, 1);
    book.evaluate_all().unwrap();
    assert_eq!(at(&book, 10), Some(number(20.0)));

    put(&mut book, 10, 1, LiteralValue::Empty);
    book.evaluate_all().unwrap();
    assert_eq!(at(&book, 10), Some(number(18.0)));
    assert_eq!(at(&book, 11), Some(number(22.0)));

    book.set_cell_formula("Sheet1", 1, 1, parse("=1/0").unwrap())
        .unwrap();
    book.evaluate_all().unwrap();
    match at(&book, 1) {
        Some(LiteralValue::Error(e)) => assert_eq!(e.kind, ExcelErrorKind::Na),
        other => panic!("{other:?}"),
    }

    put(&mut book, 10, 1, number(10.0));
    put(&mut book, 1, 1, number(1.0));
    book.evaluate_all().unwrap();
    assert_eq!(at(&book, 10), Some(number(20.0)));
    assert_eq!(at(&book, 1), Some(number(2.0)));
}
