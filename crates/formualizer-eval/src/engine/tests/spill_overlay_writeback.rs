use super::common::arrow_eval_config;
use crate::engine::Engine;
use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;

#[test]
fn spill_overlay_writeback_visible_via_arrow() {
    let cfg = arrow_eval_config();
    let mut engine = Engine::new(TestWorkbook::new(), cfg.clone());

    // Build a 1-column sheet with empty base values
    let sheet = "SpillSheet";
    {
        let mut ab = engine.begin_bulk_ingest_arrow();
        ab.add_sheet(sheet, 2, 8);
        for _ in 0..4 {
            ab.append_row(sheet, &[LiteralValue::Empty, LiteralValue::Empty])
                .unwrap();
        }
        ab.finish().unwrap();
    }

    // Place a VSTACK that spills 2x1 into column 1 starting at A2
    // =VSTACK(1,2)
    let ast = formualizer_parse::parser::parse("=VSTACK(1,2)").unwrap();
    engine.set_cell_formula(sheet, 2, 1, ast).unwrap();
    let _ = engine.evaluate_all().unwrap();

    // Read via Arrow directly to confirm values are mirrored into overlay
    let asheet = engine.sheet_store().sheet(sheet).expect("arrow sheet");
    let av = asheet.range_view(0, 0, 3, 1); // rows 0..=3, cols 0..=1
    // Expect row 1 col 0 = 1, row 2 col 0 = 2
    match av.get_cell(1, 0) {
        LiteralValue::Number(n) => assert!((n - 1.0).abs() < 1e-9),
        other => panic!("expected 1.0 at (2,1) from overlay, got {other:?}"),
    }
    match av.get_cell(2, 0) {
        LiteralValue::Number(n) => assert!((n - 2.0).abs() < 1e-9),
        other => panic!("expected 2.0 at (3,1) from overlay, got {other:?}"),
    }
}

/// An array longer and wider than the sheet it lands on, over the end of a chunk of the store:
/// every value is read back, nothing is read past it, and the column that was there keeps its own.
#[test]
fn an_array_past_the_sheets_end_is_read_back_whole() {
    let mut engine = Engine::new(TestWorkbook::new(), arrow_eval_config());
    let sheet = "Sheet1";
    for row in 1..=3 {
        engine
            .set_cell_value(sheet, row, 1, LiteralValue::Number(100.0 + row as f64))
            .unwrap();
    }
    let rows = 33_000u32; // a chunk holds 32,768
    let ast = formualizer_parse::parser::parse(format!("=SEQUENCE({rows},3)")).unwrap();
    engine.set_cell_formula(sheet, 2, 3, ast).unwrap();
    let ast = formualizer_parse::parser::parse("=SUM(C1:E40000)").unwrap();
    engine.set_cell_formula(sheet, 1, 7, ast).unwrap();
    let _ = engine.evaluate_all().unwrap();

    let number = |engine: &Engine<TestWorkbook>, row: u32, col: u32| match engine
        .get_cell_value(sheet, row, col)
    {
        Some(LiteralValue::Number(n)) => Some(n),
        Some(LiteralValue::Int(n)) => Some(n as f64),
        None | Some(LiteralValue::Empty) => None,
        other => panic!("({row},{col}) reads {other:?}"),
    };
    for row in 0..rows {
        for col in 0..3 {
            let want = f64::from(row * 3 + col + 1);
            assert_eq!(number(&engine, row + 2, col + 3), Some(want));
        }
    }
    assert_eq!(number(&engine, rows + 2, 3), None);
    assert_eq!(number(&engine, 1, 3), None);
    for row in 1..=3 {
        assert_eq!(number(&engine, row, 1), Some(100.0 + f64::from(row)));
    }
    let count = f64::from(rows) * 3.0;
    assert_eq!(number(&engine, 1, 7), Some(count * (count + 1.0) / 2.0));
}

/// An array that gets longer when its input changes, then shorter again: what it no longer covers
/// is empty.
#[test]
fn an_array_that_grows_and_shrinks_leaves_nothing_behind() {
    let mut engine = Engine::new(TestWorkbook::new(), arrow_eval_config());
    let sheet = "Sheet1";
    engine
        .set_cell_value(sheet, 1, 1, LiteralValue::Number(5.0))
        .unwrap();
    let ast = formualizer_parse::parser::parse("=SEQUENCE(A1)").unwrap();
    engine.set_cell_formula(sheet, 1, 2, ast).unwrap();
    for rows in [5u32, 40_000, 10] {
        engine
            .set_cell_value(sheet, 1, 1, LiteralValue::Number(f64::from(rows)))
            .unwrap();
        let _ = engine.evaluate_all().unwrap();
        for row in [1, rows / 2, rows, rows + 1, 32_768, 32_769, 40_000] {
            let got = engine.get_cell_value(sheet, row, 2);
            if row <= rows {
                assert_eq!(
                    got,
                    Some(LiteralValue::Number(f64::from(row))),
                    "{rows}: {row}"
                );
            } else {
                assert!(
                    matches!(got, None | Some(LiteralValue::Empty)),
                    "{rows}: row {row} reads {got:?}"
                );
            }
        }
    }
}
