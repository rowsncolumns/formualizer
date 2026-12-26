//! A sheet stores its rows down to the last one holding something, and stores more as soon as a
//! calculation writes a result below that. A range reaching past the stored rows is blank there,
//! and no answer may depend on where they end: the rows are stored earlier or later in a
//! calculation by the order its formulas are taken in, which is not the same at every load.

use formualizer_common::LiteralValue;
use formualizer_eval::engine::{Engine, EvalConfig};
use formualizer_eval::test_workbook::TestWorkbook;
use formualizer_parse::parser::parse;

fn number(n: f64) -> LiteralValue {
    LiteralValue::Number(n)
}

fn engine() -> Engine<TestWorkbook> {
    Engine::new(
        TestWorkbook::new(),
        EvalConfig {
            enable_parallel: false,
            ..Default::default()
        },
    )
}

/// Rows 1 to 5 stored: A holds 1 to 5; F3:F5 hold 1, 2, 3 and G3:G5 texts, both blank below;
/// H is blank. `deep` stores the sheet's rows down to 40 by a value no formula here reads.
fn seed(e: &mut Engine<TestWorkbook>, deep: bool) {
    let mut set = |r: u32, c: u32, v: LiteralValue| {
        e.set_cell_value("Sheet1", r, c, v).unwrap();
    };
    for r in 1..=5u32 {
        set(r, 1, number(f64::from(r)));
    }
    for r in 3..=5u32 {
        set(r, 6, number(f64::from(r - 2)));
        set(r, 7, LiteralValue::Text(format!("t{r}")));
    }
    if deep {
        set(40, 30, number(1.0));
    }
}

fn shown(v: Option<LiteralValue>) -> String {
    match v {
        None | Some(LiteralValue::Empty) => "blank".into(),
        // A sum of nothing may be -0.
        Some(LiteralValue::Number(n)) => (n + 0.0).to_string(),
        Some(LiteralValue::Int(n)) => n.to_string(),
        Some(LiteralValue::Boolean(b)) => b.to_string(),
        Some(LiteralValue::Text(s)) => format!("{s:?}"),
        Some(LiteralValue::Error(e)) => e.kind.to_string(),
        Some(other) => format!("{other:?}"),
    }
}

/// Every function whose answer once followed the stored rows, with `SUMIFS`, `AVERAGEIFS`,
/// `VLOOKUP` and `HLOOKUP` beside them, each with the answer it has in Excel (the four of
/// `FORECAST.ETS` with the one they have here where no row is missing).
const ANSWERS: &[(&str, &str)] = &[
    ("COUNTBLANK(H7:H11)", "5"),
    ("COUNTBLANK(F3:G11)", "12"),
    ("COUNTBLANK(Z:Z)", "1048576"),
    ("COUNTIF(H7:H11,\"\")", "5"),
    ("COUNTIF(F3:F11,\"<>x\")", "9"),
    ("COUNTIFS(F3:F11,\"\",G3:G11,\"\")", "6"),
    ("COUNTIFS(F3:F11,\"\",G3:G11,\"t3\")", "0"),
    ("SUMIF(H7:H11,\"\",A1:A5)", "15"),
    ("SUMIFS(Sheet2!A1:A60,F1:F60,\"\")", "57"),
    ("AVERAGEIF(H7:H11,\"\",A1:A5)", "3"),
    ("AVERAGEIFS(Sheet2!A1:A60,F1:F60,\"\")", "1"),
    ("MATCH(D3,H7:H11,0)", "#N/A"),
    ("MATCH(9,F3:F11,1)", "3"),
    ("MATCH(D3,H7:H11,1)", "#N/A"),
    ("VLOOKUP(D3,H7:I11,2,FALSE)", "#N/A"),
    ("HLOOKUP(D3,H10:J11,2,FALSE)", "#N/A"),
    ("XLOOKUP(D3,F3:F11,Sheet2!A1:A9)", "1"),
    ("XLOOKUP(D3,F10:H10,Sheet2!B1:D1)", "2"),
    ("XMATCH(D3,H7:H11)", "1"),
    ("XMATCH(D3,F3:F11)", "4"),
    ("XMATCH(D3,F10:H10)", "1"),
    ("TEXTJOIN(\"-\",FALSE,F3:F7)", "\"1-2-3--\""),
    ("CORREL(Sheet2!B1:B9,F3:F11)", "1"),
    ("PEARSON(Sheet2!B1:B9,F3:F11)", "1"),
    ("RSQ(Sheet2!B1:B9,F3:F11)", "1"),
    ("COVARIANCE.P(Sheet2!B1:B9,F3:F11)", "1.3333333333333333"),
    ("COVARIANCE.S(Sheet2!B1:B9,F3:F11)", "2"),
    ("SLOPE(Sheet2!B1:B9,F3:F11)", "2"),
    ("INTERCEPT(Sheet2!B1:B9,F3:F11)", "0"),
    ("STEYX(Sheet2!B1:B9,F3:F11)", "0"),
    ("FORECAST.LINEAR(5,Sheet2!B1:B9,F3:F11)", "10"),
    ("SUMX2MY2(Sheet2!B1:B9,F3:F11)", "42"),
    ("SUMX2PY2(Sheet2!B1:B9,F3:F11)", "70"),
    ("SUMXMY2(Sheet2!B1:B9,F3:F11)", "14"),
    ("FORECAST.ETS(8,Sheet2!B1:B9,F3:F11)", "16"),
    ("FORECAST.ETS.CONFINT(8,Sheet2!B1:B9,F3:F11)", "0"),
    ("FORECAST.ETS.SEASONALITY(Sheet2!B1:B9,F3:F11)", "1"),
    ("FORECAST.ETS.STAT(Sheet2!B1:B9,F3:F11,1)", "0.1"),
];

/// Each question before and after a formula lower on the sheet is calculated, in one workbook:
/// the lower formula reads the first answer, and the second question waits for the lower result.
#[test]
fn one_calculation_answers_a_question_the_same_before_and_after_a_lower_result() {
    let apart: Vec<String> = ANSWERS
        .iter()
        .filter_map(|(question, expected)| {
            let mut e = engine();
            seed(&mut e, false);
            for r in 1..=60u32 {
                e.set_cell_value("Sheet2", r, 1, number(1.0)).unwrap();
            }
            for r in 1..=3u32 {
                e.set_cell_value("Sheet2", r, 2, number(f64::from(2 * r)))
                    .unwrap();
            }
            let asked = asked_from_another_sheet(question);
            for (sheet, r, c, text) in [
                ("Sheet3", 1, 1, format!("={asked}")),
                ("Sheet1", 40, 12, "=ISERROR(Sheet3!A1)".to_string()),
                (
                    "Sheet3",
                    1,
                    2,
                    format!("=IF(ISLOGICAL(Sheet1!L40),{asked},0)"),
                ),
            ] {
                e.set_cell_formula(sheet, r, c, parse(&text).unwrap())
                    .unwrap();
            }
            e.evaluate_all().unwrap();
            let early = shown(e.get_cell_value("Sheet3", 1, 1));
            let late = shown(e.get_cell_value("Sheet3", 1, 2));
            (early != *expected || late != *expected)
                .then(|| format!("{question}: {early} before the lower result, {late} after"))
        })
        .collect();
    assert!(apart.is_empty(), "{apart:#?}");
}

/// `question` with every bare range naming `Sheet1`.
fn asked_from_another_sheet(question: &str) -> String {
    let mut out = String::new();
    let bytes = question.as_bytes();
    let mut i = 0;
    let mut quoted = false;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        quoted ^= ch == '"';
        let starts = !quoted
            && ch.is_ascii_uppercase()
            && (i == 0 || matches!(bytes[i - 1], b'(' | b','))
            && {
                let rest: String = question[i..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                let letters = rest.chars().take_while(char::is_ascii_uppercase).count();
                letters <= 2 && rest[letters..].chars().all(|c| c.is_ascii_digit())
            };
        if starts {
            out.push_str("Sheet1!");
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn answer(deep: bool, formula: &str) -> Option<String> {
    let ast = parse(formula).ok()?;
    let mut e = engine();
    seed(&mut e, deep);
    e.set_cell_formula("Sheet1", 1, 12, ast).ok()?;
    e.evaluate_all().ok()?;
    let mut out = String::new();
    for r in 1..=12u32 {
        for c in 12..=15u32 {
            out.push_str(&shown(e.get_cell_value("Sheet1", r, c)));
            out.push(' ');
        }
    }
    Some(out)
}

/// Every registered function, over ranges that end below the stored rows, that lie below them
/// and that hold a text column: a function added later is asked the same.
#[test]
fn every_function_answers_the_same_whatever_rows_the_sheet_stores() {
    const WORKERS: usize = 4;
    const BY_CHANCE: [&str; 5] = ["RAND", "RANDBETWEEN", "RANDARRAY", "NOW", "TODAY"];
    const ARGUMENTS: [&str; 10] = [
        "H7:H11", "F3:F11", "G3:G11", "F7:G11", "D3", "0", "1", "\"\"", "TRUE", "{1;2;3}",
    ];
    formualizer_eval::builtins::load_builtins();
    let mut names: Vec<String> = formualizer_eval::function_registry::snapshot_registered()
        .into_iter()
        .map(|(_, name, _)| name)
        .filter(|name| !BY_CHANCE.contains(&name.as_str()))
        .collect();
    names.sort();
    names.dedup();
    assert!(names.len() > 400, "{} functions", names.len());

    let mut lists: Vec<Vec<&str>> = ARGUMENTS.iter().map(|a| vec![*a]).collect();
    for a in ARGUMENTS {
        lists.extend(ARGUMENTS.iter().map(|b| vec![a, *b]));
    }
    // Longer lists: a fixed walk over the choices.
    let mut at = 7usize;
    for len in [3, 3, 3, 4] {
        for _ in 0..12 {
            lists.push(
                (0..len)
                    .map(|_| {
                        at = (at * 31 + 17) % 9973;
                        ARGUMENTS[at % ARGUMENTS.len()]
                    })
                    .collect(),
            );
        }
    }
    lists.retain(|list| list.iter().any(|a| a.contains(':')));

    // A function that panics on an argument it does not expect is not what is asked here.
    // The threads that ask have no name; the other test's failure is still told.
    let loud = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name().is_some() {
            loud(info);
        }
    }));
    let (names, lists) = (&names, &lists);
    let apart: Vec<String> = std::thread::scope(|scope| {
        let shares: Vec<_> = (0..WORKERS)
            .map(|share| {
                scope.spawn(move || {
                    let mut apart = Vec::new();
                    for name in names.iter().skip(share).step_by(WORKERS) {
                        apart.extend(lists.iter().find_map(|list| {
                            let formula = format!("={name}({})", list.join(","));
                            let ask =
                                |deep| std::panic::catch_unwind(|| answer(deep, &formula)).ok();
                            (ask(false) != ask(true)).then_some(formula)
                        }));
                    }
                    apart
                })
            })
            .collect();
        shares.into_iter().flat_map(|s| s.join().unwrap()).collect()
    });
    drop(std::panic::take_hook());
    assert!(apart.is_empty(), "answered by the stored rows: {apart:#?}");
}
