//! Whole columns (`A:A`) filled to different rows and read next to each other: the rows below the
//! shorter one are blank cells. Excel's answers, without arrays longer than the stored rows.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::named_range::{NameScope, NamedDefinition};
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::reference::{CellRef, Coord, RangeRef};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

const ROWS: u32 = 1_048_576;

fn num(n: f64) -> LiteralValue {
    LiteralValue::Number(n)
}

fn text(s: &str) -> LiteralValue {
    LiteralValue::Text(s.into())
}

/// `Data` with A, B and C filled down to these rows: A repeats 3, 2, "y", blank, 6; B is 1.5, 7, 2;
/// C counts its rows.
fn sheet(a: u32, b: u32, c: u32) -> Engine<TestWorkbook> {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for r in 1..=a {
        let value = match r % 5 {
            1 => num(3.0),
            2 => num(2.0),
            3 => text("y"),
            4 => continue,
            _ => num(6.0),
        };
        e.set_cell_value("Data", r, 1, value).unwrap();
    }
    for r in 1..=b {
        let value = [2.0, 1.5, 7.0][(r % 3) as usize];
        e.set_cell_value("Data", r, 2, num(value)).unwrap();
    }
    for r in 1..=c {
        e.set_cell_value("Data", r, 3, num(f64::from(r))).unwrap();
    }
    e.set_cell_value("Out", 1, 1, num(1.0)).unwrap();
    e
}

const AT: (u32, u32) = (5, 5);

fn answer(e: &mut Engine<TestWorkbook>, formula: &str) -> LiteralValue {
    e.set_cell_formula("Out", AT.0, AT.1, parse(formula).unwrap())
        .unwrap();
    e.evaluate_all().unwrap();
    value(e, AT.0, AT.1)
}

fn value(e: &Engine<TestWorkbook>, row: u32, col: u32) -> LiteralValue {
    match e.get_cell_value("Out", row, col) {
        Some(LiteralValue::Int(n)) => num(n as f64),
        Some(LiteralValue::Error(e)) => text(&e.kind.to_string()),
        value => value.unwrap_or(LiteralValue::Empty),
    }
}

/// `formula` has `A`, `B`, `C` and `A:B` for the columns of `Data`.
fn spelled(formula: &str, last_row: Option<u32>) -> String {
    let column = |first: &str, last: &str| match last_row {
        None => format!("Data!{first}:{last}"),
        Some(row) => format!("Data!{first}1:{last}{row}"),
    };
    let mut out = String::from("=");
    for (i, part) in formula.split('"').enumerate() {
        if i % 2 == 1 {
            out += &format!("\"{part}\"");
            continue;
        }
        let mut words = part.split_inclusive(|c: char| !c.is_ascii_alphanumeric() && c != ':');
        for word in &mut words {
            let end = word
                .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
                .len();
            out += &match &word[..end] {
                "A" => column("A", "A"),
                "B" => column("B", "B"),
                "C" => column("C", "C"),
                "A:B" => column("A", "B"),
                other => other.to_string(),
            };
            out += &word[end..];
        }
    }
    out
}

/// Three columns, each the longest once.
const LENGTHS: [(u32, u32, u32); 7] = [
    (12, 7, 9),
    (7, 12, 9),
    (7, 9, 12),
    (9, 9, 9),
    (0, 6, 3),
    (6, 0, 9),
    (0, 0, 8),
];

/// Each spelling with an end two rows below the data: those rows change none of these answers.
#[test]
fn columns_of_different_length_answer_what_ranges_answer() {
    for (a, b, c) in LENGTHS {
        let mut e = sheet(a, b, c);
        for formula in [
            "SUMPRODUCT((A=3)*(B=1.5)*C)",
            "SUMPRODUCT((A=\"\")*(B>0))",
            "SUMPRODUCT(--(A=3),B)",
            "SUMPRODUCT(A,B,C)",
            "SUM(IF(A=3,B))",
            "SUM(IF((A=\"\")*(C>2),B,0))",
            "MAX(IF(A=\"\",B,0))",
            "SUM((A&B=\"31.5\")*1)",
            "SUM(FILTER(C,A=3,0))",
            "SUM(FILTER(C,(A=\"\")*(B>0),0))",
            "SUM(FILTER(A:B,C>2))",
            "TEXTJOIN(\",\",TRUE,IF(A=3,B,\"\"))",
            "TEXTJOIN(\",\",TRUE,SORTBY(B,C))",
            "SUM(SORT(IF(A=\"\",B,0))*C)",
            "SUM(IFERROR(B/A,0))",
            "SUM(SWITCH(A,3,B,6,C,0))",
            "SUM(CHOOSE((A=3)+1,B,C))",
            "SUM(COUNTIF(A,B)*(B>0)*(C>0))",
            "SUM(SUMIF(A,A,B)*(A<>\"\")*(B>2))",
            "MATCH(1,(A=3)*(B=1.5),0)",
            "INDEX(C,MATCH(1,(A=3)*(B>0),0))",
            "XLOOKUP(1,(A=3)*(B>0),C)",
            "XLOOKUP(\"3\",A&\"\",B&\"\",\"none\")",
            "XLOOKUP(7,B*1,IF(B>0,C))",
            "LOOKUP(2,1/((A=3)*(B>0)),C)",
            "LET(a,A,b,B,SUMPRODUCT((a=\"\")*(b>0)))",
            "LET(blank,A=\"\",SUMPRODUCT(blank*(B>0)))",
            "LET(x,SORT(B),SUM(x*(A=\"\")))",
            "SUM(MAP(A,B,LAMBDA(x,y,IF(x=3,y,0))))",
            "CORREL(B,C)",
            "SUMXMY2(B,C)",
            "SLOPE(B,C)",
        ] {
            let open = answer(&mut e, &spelled(formula, None));
            let ended = answer(&mut e, &spelled(formula, Some(a.max(b).max(c) + 2)));
            match (&open, &ended) {
                (LiteralValue::Number(open), LiteralValue::Number(ended)) => assert!(
                    (open - ended).abs() < 1e-9,
                    "{formula} over {a}, {b} and {c} rows: {open}, not {ended}"
                ),
                _ => assert_eq!(open, ended, "{formula} over {a}, {b} and {c} rows"),
            }
        }
    }
}

/// Where no array is made, every row of the sheet counts.
#[test]
fn the_blank_rows_of_a_whole_column_are_counted_and_reached() {
    let all = f64::from(ROWS);
    for (a, b, c) in LENGTHS {
        let mut e = sheet(a, b, c);
        let filled = f64::from(a - a / 5 - u32::from(a % 5 == 4));
        for (formula, expected) in [
            ("ROWS(A)", all),
            ("COUNTBLANK(A)", all - filled),
            ("COUNTBLANK(A:B)", 2.0 * all - filled - f64::from(b)),
            ("COUNTIF(A,\"\")", all - filled),
            ("COUNTIF(A,\"<>\")", filled),
            ("COUNTIF(B,\"<>1.5\")", all - f64::from((b + 2) / 3)),
            ("COUNTIFS(A,\"\",B,\"\")", {
                let both = (1..=b).filter(|r| *r > a || r % 5 == 4).count();
                all - filled - both as f64
            }),
            (
                "COUNTIFS(A,\"\",B,\">0\")",
                (1..=b).filter(|r| *r > a || r % 5 == 4).count() as f64,
            ),
            ("SUM(INDEX(A,7000))", 0.0),
            ("SUM(INDEX(A,1048576))", 0.0),
            ("SUM(INDEX(A:B,900,2))", 0.0),
        ] {
            assert_eq!(
                answer(&mut e, &spelled(formula, None)),
                num(expected),
                "{formula} over {a}, {b} and {c} rows"
            );
        }
        assert_eq!(answer(&mut e, "=INDEX(Data!A:A,1048577)"), text("#REF!"));
    }
}

#[test]
fn rows_mean_what_columns_mean() {
    let mut e = sheet(3, 0, 0);
    for (col, v) in [(1, num(3.0)), (2, text("x")), (4, num(5.0))] {
        e.set_cell_value("Rows", 1, col, v).unwrap();
    }
    e.set_cell_value("Rows", 2, 6, num(2.0)).unwrap();
    for (formula, expected) in [
        ("=COLUMNS(1:1)", 16_384.0),
        ("=COUNTBLANK(1:1)", 16_381.0),
        ("=COUNTIF(1:1,\"\")", 16_381.0),
        ("=SUMPRODUCT((1:1=\"\")*(2:2=2))", 1.0),
        ("=SUM(IF(1:1=\"\",2:2,1))", 5.0),
        ("=SUM(INDEX(1:1,16384))", 0.0),
    ] {
        let formula = formula
            .replace("1:1", "Rows!1:1")
            .replace("2:2", "Rows!2:2");
        assert_eq!(answer(&mut e, &formula), num(expected), "{formula}");
    }
}

/// An array that is the formula's own answer goes down to the last stored row of the columns it
/// reads. Excel's goes on to the end of the sheet; here it does not, on purpose.
#[test]
fn an_array_in_cells_ends_where_its_columns_are_stored() {
    let mut e = sheet(3, 5, 8);
    for (formula, rows, last) in [
        ("IF(A=\"\",\"none\",A)", 3, text("y")),
        ("A=\"\"", 3, LiteralValue::Boolean(false)),
        ("A*2", 3, text("#VALUE!")),
        ("IF(A=\"\",\"none\",B)", 5, text("none")),
        ("A&B", 5, text("7")),
        ("COUNTIF(B,B)", 5, num(2.0)),
    ] {
        let formula = spelled(formula, None);
        // Written at the top, where it has room for whole columns.
        e.set_cell_formula("Top", 1, 1, parse(&formula).unwrap())
            .unwrap();
        e.evaluate_all().unwrap();
        let at = |row| match e.get_cell_value("Top", row, 1) {
            Some(LiteralValue::Int(n)) => num(n as f64),
            Some(LiteralValue::Error(e)) => text(&e.kind.to_string()),
            value => value.unwrap_or(LiteralValue::Empty),
        };
        assert_eq!(at(rows), last, "{formula} in its last row");
        assert_eq!(at(rows + 1), LiteralValue::Empty, "{formula} below it");
        e.set_cell_value("Top", 1, 1, LiteralValue::Empty).unwrap();
    }
}

/// A column with nothing in it goes as far as the filled one beside it, not to the end of the
/// sheet; where all of them are empty nothing changes.
#[test]
fn an_empty_column_has_no_end_of_its_own() {
    let mut e = sheet(0, 900, 0);
    for (formula, expected) in [
        ("ROWS(A&B)", 900.0),
        ("ROWS(B*(A=\"\")*(C=\"\"))", 900.0),
        ("ROWS(IF(A=\"\",B,0))", 900.0),
        ("ROWS(FILTER(B,A=\"\"))", 900.0),
        ("SUMPRODUCT((A=3)*B)", 0.0),
        ("SUMPRODUCT((A=\"\")*(B>0))", 900.0),
        ("LET(a,A,SUMPRODUCT((a=\"\")*(B>0)))", 900.0),
        ("COUNTIFS(A,\"\",B,\">0\")", 900.0),
        ("ROWS(A&C)", f64::from(ROWS)),
        ("SUMPRODUCT((A=\"\")*(C=\"\"))", f64::from(ROWS)),
        ("ROWS(A*2)", f64::from(ROWS)),
    ] {
        let got = answer(&mut e, &spelled(formula, None));
        assert_eq!(got, num(expected), "{formula}");
    }
    // Data only above the rows that are read.
    for formula in [
        "=ROWS(Data!B950:B&Data!A950:A)",
        "=SUM(Data!B950:B*Data!C950:C)",
    ] {
        assert!(
            matches!(answer(&mut e, formula), LiteralValue::Number(_)),
            "{formula}"
        );
    }
}

/// Each blank cell among several criteria is what a single one is.
#[test]
fn blank_cells_among_the_criteria_match_no_blank_row() {
    // A blank cell as the criterion is 0 to Excel, not blank.
    let mut e = sheet(12, 7, 9);
    for (row, b, c) in [(1, 7.0, 2.0), (3, 1.5, 1.0), (4, 2.0, 4.0)] {
        e.set_cell_value("Out", row, 26, num(b)).unwrap();
        e.set_cell_value("Out", row, 27, num(c)).unwrap();
    }
    for (formula, expected) in [
        // B holds no blank, so a blank criterion counts nothing.
        ("COUNTIF(B,Out!Z99)", 0.0),
        ("COUNTIFS(B,Out!Z99,A,\"\")", 0.0),
        ("SUM(COUNTIF(B,Out!Z1:Z5))", 7.0),
        ("INDEX(COUNTIF(B,Out!Z1:Z5),2)", 0.0),
        ("SUM(COUNTIFS(B,Out!Z1:Z5))", 7.0),
        ("SUM(COUNTIFS(B,Out!Z1:Z5,C,Out!AA1:AA5))", 2.0),
        ("SUM(COUNTIFS(B,Out!Z1:Z5,A,\"\"))", 1.0),
        ("SUM(COUNTIF(B,Out!Z:Z))", 7.0),
        ("SUMPRODUCT(1/COUNTIF(C,C))", 9.0),
        // The two blank cells inside A are one kind, as they are over `A1:A12`.
        ("SUMPRODUCT(1/COUNTIF(A,A))", 5.0),
    ] {
        let got = answer(&mut e, &spelled(formula, None));
        let LiteralValue::Number(got) = got else {
            panic!("{formula}: {got:?}")
        };
        assert!((got - expected).abs() < 1e-9, "{formula}: {got}");
    }
}

/// Ranges that do not cover the same rows are as they were: Excel answers `#N/A` where one of
/// them has no row, which no last row makes up for.
#[test]
fn ranges_of_other_rows_keep_their_length() {
    let mut e = sheet(12, 7, 9);
    for (formula, expected) in [
        ("=SUMPRODUCT((Data!A:A=3)*Data!B1:B9)", text("#N/A")),
        ("=SUMPRODUCT((Data!B:B>0)*{1;2})", text("#N/A")),
        ("=ROWS(Data!A:A*Data!B1:B40)", num(40.0)),
        ("=SUM((Data!B:B>0)*{1,2})", num(21.0)),
        ("=SUM((Data!A:A=3)*Data!B1)", num(4.5)),
        ("=SUM((Data!B2:B>0)*(Data!C2:C>0))", num(6.0)),
        // One column alone, and one that is only asked for its size.
        ("=ROWS(FILTER(Data!A:A,Data!A:A=3))", num(3.0)),
        (
            "=LET(a,Data!B:B,ROWS(a)+SUM(a*Data!A:A*0))",
            text("#VALUE!"),
        ),
        (
            "=LET(a,Data!B:B,ROWS(a)+SUM(a*(Data!A:A=3)*0))",
            num(1_048_576.0),
        ),
    ] {
        assert_eq!(answer(&mut e, formula), expected, "{formula}");
    }
}

/// The last row belongs to the calculation, not to the formula.
#[test]
fn an_edit_moves_the_last_row() {
    let mut e = sheet(4, 7, 9);
    for (i, formula) in [
        "SUMPRODUCT((A=\"\")*(B>0))",
        "COUNTIFS(A,\"\",B,\">0\")",
        "SUM(IF(A=\"\",B,0))",
    ]
    .iter()
    .enumerate()
    {
        let formula = parse(&spelled(formula, None)).unwrap();
        e.set_cell_formula("Out", 10, 1 + i as u32, formula)
            .unwrap();
    }
    let shown = |e: &mut Engine<TestWorkbook>| {
        e.evaluate_all().unwrap();
        [1, 2, 3].map(|col| value(e, 10, col))
    };
    // B4 to B7 stand beside blanks: 1.5, 7, 2, 1.5.
    assert_eq!(shown(&mut e), [4.0, 4.0, 12.0].map(num));
    // One row longer and back, by B, then by A.
    for (col, cell, expected) in [
        (2, num(5.0), [5.0, 5.0, 17.0]),
        (2, LiteralValue::Empty, [4.0, 4.0, 12.0]),
        (2, num(5.0), [5.0, 5.0, 17.0]),
        (1, num(1.0), [4.0, 4.0, 12.0]),
        (1, LiteralValue::Empty, [5.0, 5.0, 17.0]),
    ] {
        e.set_cell_value("Data", 8, col, cell).unwrap();
        assert_eq!(shown(&mut e), expected.map(num));
    }
    // Deleted at the last filled row, and one inserted above it.
    e.delete_rows("Data", 8, 1).unwrap();
    assert_eq!(shown(&mut e), [4.0, 4.0, 12.0].map(num));
    e.insert_rows("Data", 6, 1).unwrap();
    assert_eq!(shown(&mut e), [4.0, 4.0, 12.0].map(num));
    e.set_cell_value("Data", 6, 2, num(1.0)).unwrap();
    assert_eq!(shown(&mut e), [5.0, 5.0, 13.0].map(num));
}

/// One formula and a column of them, after values below the shorter column's last row, below
/// both, and in a column that was empty.
#[test]
fn values_below_the_data_and_in_an_empty_column_are_seen() {
    let mut e = sheet(4, 7, 0);
    let formulas = |row: u32| {
        [
            format!("=SUMPRODUCT((Data!$A:$A=\"\")*(Data!$B:$B>0)*{row})"),
            format!("=SUMPRODUCT((Data!$C:$C=5)*Data!$B:$B)+{row}"),
            format!("=COUNTIFS(Data!$A:$A,\"\",Data!$B:$B,\">0\")+{row}"),
            format!("=COUNTIFS(Data!$C:$C,\"<>5\",Data!$B:$B,\">\"&{row})"),
        ]
    };
    for row in 1..=40 {
        for (i, formula) in formulas(row).iter().enumerate() {
            e.set_cell_formula("Down", row, 1 + i as u32, parse(formula).unwrap())
                .unwrap();
        }
    }
    let mut kept: Vec<(u32, u32, f64)> = (1..=4).map(|r| (r, 1, 3.0)).collect();
    kept.extend((1..=7).map(|r| (r, 2, [2.0, 1.5, 7.0][(r % 3) as usize])));
    kept.retain(|(r, c, _)| !(*c == 1 && r % 5 == 4));
    for (row, col, v) in [
        (0, 0, 0.0),
        (6, 1, 9.0),
        (9, 2, 4.0),
        (12, 2, 3.0),
        (3, 3, 5.0),
        (20, 3, 5.0),
        (20, 2, 8.0),
        (25, 1, 1.0),
    ] {
        if row > 0 {
            e.set_cell_value("Data", row, col, num(v)).unwrap();
            kept.push((row, col, v));
        }
        e.evaluate_all().unwrap();
        let at = |row: u32, col: u32| {
            kept.iter()
                .find(|(r, c, _)| (*r, *c) == (row, col))
                .map(|(_, _, v)| *v)
        };
        let beside_blank = (1..=30)
            .filter(|r| at(*r, 1).is_none() && at(*r, 2).is_some())
            .count() as f64;
        let fives: f64 = (1..=30)
            .filter(|r| at(*r, 3) == Some(5.0))
            .filter_map(|r| at(r, 2))
            .sum();
        for down in [1u32, 2, 17, 40] {
            let n = f64::from(down);
            let above = (1..=30)
                .filter(|r| at(*r, 3) != Some(5.0) && at(*r, 2).is_some_and(|b| b > n))
                .count() as f64;
            let expected = [beside_blank * n, fives + n, beside_blank + n, above];
            for (i, expected) in expected.into_iter().enumerate() {
                assert_eq!(
                    e.get_cell_value("Down", down, 1 + i as u32),
                    Some(num(expected)),
                    "{} after {v} in row {row} of column {col}",
                    formulas(down)[i]
                );
            }
        }
    }
}

/// Formulas filled down share one shape: their own rows move, the last row does not.
#[test]
fn formulas_filled_down_read_to_the_same_last_row() {
    let mut e = sheet(4, 700, 9);
    for row in 1..=600u32 {
        let formula = format!(
            "=SUMPRODUCT((Data!$A:$A=\"\")*(Data!$B:$B=Data!B{row})*{})",
            row % 2 + 1
        );
        e.set_cell_formula("Down", row, 1, parse(&formula).unwrap())
            .unwrap();
    }
    e.evaluate_all().unwrap();
    for row in [1u32, 2, 3, 300, 599, 600] {
        let beside = (4..=700).filter(|r| r % 3 == row % 3).count();
        let expected = num(beside as f64 * f64::from(row % 2 + 1));
        assert_eq!(
            e.get_cell_value("Down", row, 1),
            Some(expected),
            "row {row}"
        );
    }
}

#[test]
fn names_over_whole_columns() {
    let mut e = sheet(7, 12, 9);
    let data = e.sheet_id_mut("Data");
    for (name, col) in [("Kinds", 1), ("Prices", 2)] {
        let cell = |row| CellRef::new(data, Coord::from_excel(row, col, true, true));
        let range = NamedDefinition::Range(RangeRef::new(cell(1), cell(ROWS)));
        e.define_name(name, range, NameScope::Workbook).unwrap();
    }
    for (formula, same) in [
        ("SUMPRODUCT((Kinds=3)*Prices)", "SUMPRODUCT((A=3)*B)"),
        ("SUMPRODUCT((Kinds=3)*B)", "SUMPRODUCT((A=3)*B)"),
        (
            "SUMPRODUCT((Kinds=\"\")*(Prices>0))",
            "SUMPRODUCT((A=\"\")*(B>0))",
        ),
        ("COUNTBLANK(Kinds)", "COUNTBLANK(A)"),
        // A name of the formula hides the workbook's.
        ("LET(Kinds,B,SUM((Kinds>2)*C))", "SUM((B>2)*C)"),
        ("LET(Kinds,C*1,SUM((B>2)*Kinds))", "SUM((B>2)*C)"),
    ] {
        let expected = answer(&mut e, &spelled(same, None));
        let got = answer(&mut e, &spelled(formula, None));
        assert_eq!(got, expected, "{formula}");
    }
}
