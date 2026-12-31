//! An array is asked for its size before its values are built, and a function that goes through a
//! range cell by cell passes over the columns that hold nothing.

use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_eval::array_size::{
    MAX_ARRAY_VALUES, MAX_VALUES_AT_ONCE, check_array_size, check_held,
};
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

fn num(n: f64) -> LiteralValue {
    LiteralValue::Number(n)
}

/// `Data` with 0 to 6 going down columns A to C for `rows` rows, a text in D2 and TRUE in D3.
fn sheet(rows: u32) -> Engine<TestWorkbook> {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    let mut ab = e.begin_bulk_ingest_arrow();
    ab.add_sheet("Data", 4, 4_096);
    for r in 1..=rows {
        let d = match r {
            2 => LiteralValue::Text("x".into()),
            3 => LiteralValue::Boolean(true),
            _ => LiteralValue::Empty,
        };
        let row = [num(f64::from(r % 7)), num(1.0), num(2.0), d];
        ab.append_row("Data", &row).unwrap();
    }
    ab.finish().unwrap();
    e.set_cell_value("Out", 1, 30, LiteralValue::Empty).unwrap();
    e
}

/// What `formula` shows in row `row`, column `col` of a sheet of its own.
fn answer_at(e: &mut Engine<TestWorkbook>, row: u32, col: u32, formula: &str) -> LiteralValue {
    e.set_cell_formula("Out", row, col, parse(formula).unwrap())
        .unwrap();
    e.evaluate_all().unwrap();
    let got = e.get_cell_value("Out", row, col);
    e.set_cell_value("Out", row, col, LiteralValue::Empty)
        .unwrap();
    got.unwrap_or(LiteralValue::Empty)
}

fn kind(v: &LiteralValue) -> Option<ExcelErrorKind> {
    match v {
        LiteralValue::Error(e) => Some(e.kind),
        _ => None,
    }
}

#[test]
fn a_size_is_counted_in_64_bits_and_only_too_many_values_are_an_error() {
    let ok = |r: usize, c: usize| check_array_size(r, c).is_ok();
    assert!(ok(1, 1) && ok(0, 0) && ok(1_048_576, 48));
    assert!(
        ok(48, 1_048_576),
        "wider than a sheet, for SUM(TRANSPOSE(…))"
    );
    assert!(!ok(1_048_576, 49));
    // 2^34, 2^32 and 2^32 values: each is 0 in 32 bits.
    assert!(!ok(1_048_576, 16_384) && !ok(1_048_576, 4_096) && !ok(262_144, 16_384));
    assert!(!ok(usize::MAX, usize::MAX));
    let column = (1_048_576, 1);
    assert!(check_held(&[(1_048_576, 47), column], (1_048_576, 48)).is_ok());
    assert!(check_held(&[(1_048_576, 48), column], (1_048_576, 48)).is_err());
    assert_eq!(MAX_VALUES_AT_ONCE, 2 * MAX_ARRAY_VALUES);
}

#[test]
fn an_array_too_large_to_build_is_an_error_at_once() {
    let mut e = sheet(1_000);
    for f in [
        "=#",
        "=#*2",
        "=-#",
        "=#&\"x\"",
        "=2^#",
        "=#=3",
        "=#*#",
        "=IF(#=3,1,0)",
        "=IF(TRUE,#)",
        "=IFERROR(#,0)",
        "=LEN(#)",
        "=ABS(#)",
        "=ISBLANK(#)",
        "=ROUND(#,1)",
    ] {
        let f = f.replace('#', "Data!A1:XFD1048576");
        // From A1 on it would fit, from C3 on it would not.
        let got = [answer_at(&mut e, 1, 1, &f), answer_at(&mut e, 3, 3, &f)];
        assert_eq!(
            got.each_ref().map(kind),
            [Some(ExcelErrorKind::Num), Some(ExcelErrorKind::Spill)],
            "{f}"
        );
    }
    for f in [
        "=SUM(#*2)",
        "=SUM(IF(#=3,1,0))",
        "=SUMPRODUCT((#=3)*1)",
        "=SUM(LEN(#))",
        "=SUM(TRANSPOSE(#))",
        "=ROWS(SORT(#))",
        "=ROWS(SORTBY(#,Data!A1:A1048576))",
        "=ROWS(VSTACK(#,1))",
        "=ROWS(HSTACK(#,1))",
        "=ROWS(TOCOL(#))",
        "=SUM(CHOOSEROWS(#,1)*#)",
        "=ROWS(EXPAND(1,1048576,16384))",
        "=ROWS(WRAPROWS({1,2,3},999999999))",
        "=ROWS(WRAPCOLS({1,2,3},999999999))",
        "=LET(a,#,ROWS(a*1))",
        "=SUM(MAP(#,LAMBDA(x,x)))",
        "=SUM(#)+SUM(#*2)",
        "=SUM(Data!A1:A1048576*Data!A1:XFD1)",
    ] {
        let f = f.replace('#', "Data!A1:XFD1048576");
        assert_eq!(
            kind(&answer_at(&mut e, 3, 3, &f)),
            Some(ExcelErrorKind::Num),
            "{f}"
        );
    }
}

#[test]
fn an_array_that_can_be_built_is_as_before() {
    let mut e = sheet(200);
    for (f, expected) in [
        ("=SUM(Data!A:C*2)", 2.0 * (598.0 + 200.0 + 400.0)),
        ("=SUM(Data!A1:C1048576*2)", 2.0 * (598.0 + 200.0 + 400.0)),
        ("=SUM(--(Data!A:XFD=1))", 29.0 + 200.0),
        ("=SUM(Data!A1:A200*Data!B1:B200)", 598.0),
        ("=SUM(Data!A1:A200*Data!B1:C1)", 3.0 * 598.0),
        ("=SUM(IFERROR(Data!A1:A3*Data!B1:B2,10))", 13.0),
        ("=SUM(IF(Data!A1:C200=1,Data!C1:C200,0))", 2.0 * 229.0),
        ("=SUM(TRANSPOSE(Data!A1:A20000))", 598.0),
        ("=SUM(2-Data!B1:C3)", 3.0),
        // A part of a range is a range, which is not built.
        ("=ROWS(TAKE(Data!A1:XFD1048576,1000000))", 1_000_000.0),
        ("=ROWS(DROP(Data!A1:XFD1048576,1))", 1_048_575.0),
    ] {
        assert_eq!(answer_at(&mut e, 3, 3, f), num(expected), "{f}");
    }
    // Every column of the used rows: it is built, and does not fit from column C on.
    let got = answer_at(&mut e, 3, 3, "=Data!A:XFD*2");
    assert_eq!(kind(&got), Some(ExcelErrorKind::Spill));
}

#[test]
fn a_function_that_reads_cell_by_cell_answers_over_every_column_as_over_the_used_ones() {
    let mut e = sheet(3_000);
    // Alone, far to the right and far down.
    e.set_cell_value("Data", 1_000_000, 300, num(50.0)).unwrap();
    e.set_cell_value("Data", 9, 16_384, num(-3.0)).unwrap();
    for f in [
        "=PRODUCT(#)",
        "=SUMSQ(#)",
        "=STDEV(#)",
        "=STDEVA(#)",
        "=VAR.P(#)",
        "=MEDIAN(#)",
        "=MODE(#)",
        "=LARGE(#,2)",
        "=SMALL(#,1)",
        "=PERCENTILE(#,0.9)",
        "=GEOMEAN(#)",
        "=AVEDEV(#)",
        "=SUBTOTAL(9,#)",
        "=SUBTOTAL(3,#)",
        "=SUBTOTAL(4,#)",
        "=AGGREGATE(9,6,#)",
        "=AND(#)",
        "=OR(#)",
        "=XOR(#)",
        "=LEN(TEXTJOIN(\",\",TRUE,#))",
        "=AVERAGEA(#)",
    ] {
        // The same cells in the same order, asked for one by one.
        let apart = f.replace('#', "Data!A1:D3000,Data!XFD9,Data!KN1000000");
        let whole = answer_at(&mut e, 3, 3, &f.replace('#', "Data!A:XFD"));
        let bounded = answer_at(&mut e, 3, 3, &f.replace('#', "Data!A1:XFD1048576"));
        assert_eq!(whole, bounded, "{f}");
        if !["LARGE", "SMALL", "PERCENTILE"]
            .iter()
            .any(|n| f.contains(n))
        {
            let (LiteralValue::Number(a), LiteralValue::Number(b)) =
                (&whole, answer_at(&mut e, 3, 3, &apart))
            else {
                assert_eq!(whole, answer_at(&mut e, 3, 3, &apart), "{f}");
                continue;
            };
            assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{f}: {a} and {b}");
        }
    }
    assert_eq!(answer_at(&mut e, 3, 3, "=LARGE(Data!A:XFD,1)"), num(50.0));
    assert_eq!(answer_at(&mut e, 3, 3, "=SMALL(Data!A:XFD,1)"), num(-3.0));
}

#[test]
fn a_blank_cell_still_counts_where_it_did() {
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    e.set_cell_value("Data", 1, 1, num(1.0)).unwrap();
    e.set_cell_value("Data", 3, 1, num(3.0)).unwrap();
    let text = |s: &str| LiteralValue::Text(s.into());
    for (f, expected) in [
        ("=TEXTJOIN(\"-\",FALSE,Data!A1:A3)", text("1--3")),
        ("=TEXTJOIN(\"-\",TRUE,Data!A1:A3)", text("1-3")),
        ("=CONCAT(Data!A1:A3)", text("13")),
        ("=AND(Data!A1:A3)", LiteralValue::Boolean(true)),
        (
            "=AND(Data!A2)",
            LiteralValue::Error(ExcelError::new_value()),
        ),
        ("=MULTINOMIAL(Data!A1:A3)", num(4.0)),
        ("=SUMXMY2(Data!A1:A3,{0;0;0})", num(10.0)),
    ] {
        let got = answer_at(&mut e, 3, 3, f);
        match (&got, &expected) {
            (LiteralValue::Error(a), LiteralValue::Error(b)) => assert_eq!(a.kind, b.kind, "{f}"),
            _ => assert_eq!(got, expected, "{f}"),
        }
    }
}

#[test]
fn cells_paired_by_their_place_answer_over_a_whole_sheet_as_over_the_used_part() {
    let mut e = sheet(300);
    e.set_cell_value("Data", 900_000, 1, num(5.0)).unwrap();
    e.set_cell_value("Data", 900_000, 2, num(7.0)).unwrap();
    e.set_cell_value("Data", 900_000, 3, num(9.0)).unwrap();
    // `#` and `~` have one shape; the second formula leaves out only cells that are blank.
    for f in [
        "=SUMX2MY2(#,~)",
        "=SUMX2PY2(#,~)",
        "=SUMXMY2(#,~)",
        "=CORREL(#,~)",
        "=SLOPE(#,~)",
        "=INTERCEPT(#,~)",
        "=RSQ(#,~)",
        "=STEYX(#,~)",
        "=COVARIANCE.P(#,~)",
        "=FORECAST(3,#,~)",
    ] {
        let used = f
            .replace('#', "VSTACK(Data!A1:B300,Data!A900000:B900000)")
            .replace('~', "VSTACK(Data!B1:C300,Data!B900000:C900000)");
        let used = answer_at(&mut e, 3, 3, &used);
        for (a, b) in [
            ("Data!A1:B1048576", "Data!B1:C1048576"),
            ("Data!A:B", "Data!B:C"),
        ] {
            let got = answer_at(&mut e, 3, 3, &f.replace('#', a).replace('~', b));
            assert_eq!(got, used, "{f} over {a}");
        }
    }
    // Every cell of a sheet beside itself, and beside a range of another size.
    let whole = "Data!A1:XFD1048576";
    let same = format!("=SUMXMY2({whole},{whole})");
    assert_eq!(answer_at(&mut e, 3, 3, &same), num(0.0));
    for f in ["SUMXMY2", "CORREL", "FORECAST.ETS.SEASONALITY"] {
        let got = answer_at(&mut e, 3, 3, &format!("={f}({whole},Data!A1:XFD1048575)"));
        assert_eq!(kind(&got), Some(ExcelErrorKind::Na), "{f}");
    }
    // The place of a coefficient is its power.
    let mut e = Engine::new(TestWorkbook::new(), EvalConfig::default());
    for (row, v) in [(1, 1.0), (4, 2.0)] {
        e.set_cell_value("Data", row, 1, num(v)).unwrap();
    }
    for range in [
        "Data!A1:A5",
        "Data!A1:A1048576",
        "Data!A:A",
        "Data!A1:XFD1048576",
    ] {
        let power = if range.contains("XFD") { 3 * 16_384 } else { 3 };
        let got = answer_at(&mut e, 3, 3, &format!("=SERIESSUM(1.0001,0,1,{range})"));
        let expected = num(1.0 + 2.0 * 1.0001f64.powf(f64::from(power)));
        assert_eq!(got, expected, "{range}");
    }
}

#[test]
fn a_text_that_keeps_blanks_ends_where_a_cell_is_full() {
    let mut e = sheet(5);
    let text = |s: &str| LiteralValue::Text(s.into());
    for (f, expected) in [
        ("=TEXTJOIN(\",\",FALSE,Data!C4:D5)", text("2,,2,")),
        (
            "=TEXTJOIN(\",\",FALSE,Data!D1:D7,\"z\")",
            text(",x,TRUE,,,,,z"),
        ),
        ("=LEN(TEXTJOIN(\",\",FALSE,Data!D10:D32777))", num(32_767.0)),
        ("=TEXTJOIN(\"\",FALSE,Data!D1:XFD1048576)", text("xTRUE")),
        ("=TEXTJOIN(\",\",TRUE,Data!D1:XFD1048576)", text("x,TRUE")),
    ] {
        assert_eq!(answer_at(&mut e, 3, 3, f), expected, "{f}");
    }
    for f in [
        "=LEN(TEXTJOIN(\",\",FALSE,Data!D10:D32778))",
        "=TEXTJOIN(\",\",FALSE,Data!A1:XFD1048576)",
        "=TEXTJOIN(\",\",FALSE,Data!A:A,Data!A1:XFD1048576)",
    ] {
        let got = answer_at(&mut e, 3, 3, f);
        assert_eq!(kind(&got), Some(ExcelErrorKind::Value), "{f}");
    }
    // An error among the texts is the answer, however far down it stands.
    e.set_cell_formula("Data", 1_000_000, 4, parse("=1/0").unwrap())
        .unwrap();
    let got = answer_at(&mut e, 3, 3, "=TEXTJOIN(\",\",FALSE,Data!A1:XFD1048576)");
    assert_eq!(kind(&got), Some(ExcelErrorKind::Div));
}

#[test]
fn an_array_fills_as_many_cells_as_the_engine_can_hold() {
    let mut e = sheet(5);
    // One column more than fits the bound: read by a function it is an array like any other.
    let many = "SEQUENCE(1024,1537)";
    assert_eq!(
        answer_at(&mut e, 3, 3, &format!("=MAX({many})")),
        num(1_573_888.0)
    );
    let got = answer_at(&mut e, 3, 3, &format!("={many}"));
    assert_eq!(kind(&got), Some(ExcelErrorKind::Num));
    // Where the cells are used, or are not there, it is the error a smaller array gets.
    e.set_cell_value("Out", 1_026, 1_539, num(1.0)).unwrap();
    let got = answer_at(&mut e, 3, 3, &format!("={many}"));
    assert_eq!(kind(&got), Some(ExcelErrorKind::Spill));
    // A formula is in the way before it has a value.
    let lower = parse("=1+1").unwrap();
    e.set_cell_formula("Out", 900, 2_000, lower).unwrap();
    let got = answer_at(&mut e, 3, 1_000, &format!("={many}"));
    assert_eq!(kind(&got), Some(ExcelErrorKind::Spill));
    // So it is for an array that isn't built at all.
    let got = answer_at(&mut e, 1, 1_999, "=Data!A1:AX1048576*2");
    assert_eq!(kind(&got), Some(ExcelErrorKind::Spill));
    let got = answer_at(&mut e, 1, 3_000, "=Data!A1:AX1048576*2");
    assert_eq!(kind(&got), Some(ExcelErrorKind::Num));
    let got = answer_at(&mut e, 3, 15_000, &format!("={many}"));
    assert_eq!(kind(&got), Some(ExcelErrorKind::Spill));
}

#[test]
fn unique_compares_the_lines_of_a_whole_sheet_by_their_filled_cells() {
    let mut e = sheet(5);
    for (f, expected) in [
        // Five rows, no two alike, and the blank ones below.
        ("=ROWS(UNIQUE(Data!A1:XFD1048576))", 6.0),
        ("=ROWS(UNIQUE(Data!A1:D9))", 6.0),
        ("=ROWS(UNIQUE(Data!A1:XFD1048576,FALSE,TRUE))", 5.0),
        ("=COLUMNS(UNIQUE(Data!A1:XFD9,TRUE))", 5.0),
        ("=COLUMNS(UNIQUE(Data!A1:XFD1048576,TRUE))", 5.0),
        ("=COUNT(UNIQUE(Data!A1:XFD1048576,TRUE))", 15.0),
        ("=INDEX(UNIQUE(Data!A1:XFD1048576),4,3)", 2.0),
    ] {
        assert_eq!(answer_at(&mut e, 3, 3, f), num(expected), "{f}");
    }
}

#[test]
fn an_array_without_values_stays_one_beside_a_value() {
    let mut e = sheet(5);
    for f in [
        "=UNIQUE(Data!B1:B2,FALSE,TRUE)",
        "=UNIQUE(Data!B1:B2,FALSE,TRUE)+1",
        "=1&UNIQUE(Data!B1:B2,FALSE,TRUE)",
        "=IF(UNIQUE(Data!B1:B2,FALSE,TRUE)=1,1,2)",
    ] {
        let got = answer_at(&mut e, 3, 3, f);
        assert_eq!(kind(&got), Some(ExcelErrorKind::Calc), "{f}");
    }
}
