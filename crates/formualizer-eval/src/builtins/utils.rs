use crate::args::{ArgSchema, CoercionPolicy, ShapeKind};
use crate::coercion::compare_as_shown;
use crate::compute_prelude::{boolean, cmp};
use arrow_array::{BooleanArray, Float64Array};
use formualizer_common::{ExcelError, LiteralValue};
use std::cmp::Ordering;
use std::sync::LazyLock;

/// Small epsilon used to detect near-zero denominators in trig/hyperbolic functions.
pub const EPSILON_NEAR_ZERO: f64 = 1e-12;

/// Final non-finite guard for numeric aggregate results (SUM/MIN/MAX/...):
/// Excel never surfaces inf/NaN — an overflowed aggregate is `#NUM\!`, the
/// same parity rule operators already apply via `coercion::sanitize_numeric`.
/// One branch per aggregate CALL (apply to the finished reduction, never per
/// element — arrow kernels stay untouched).
pub fn aggregate_result(n: f64) -> LiteralValue {
    if n.is_finite() {
        LiteralValue::Number(n)
    } else {
        LiteralValue::Error(ExcelError::new_num())
    }
}

/// Coerce a `LiteralValue` to `f64` using Excel semantics.
/// - Number/Int map to f64
/// - Boolean maps to 1.0/0.0
/// - Empty maps to 0.0
/// - Numeric text and full date/time text parse to their value
/// - Others -> `#VALUE!`
///
/// Clock-less: year-less date text (`"1/2"`) needs the evaluation clock's year and is `#VALUE!`
/// here. Use [`coerce_num_in`] / [`coerce_num_for`] wherever a `FunctionContext` or the
/// argument's handle is at hand — every scalar-argument path a user can reach should.
pub fn coerce_num(value: &LiteralValue) -> Result<f64, ExcelError> {
    crate::coercion::to_number_lenient(value)
}

/// [`coerce_num`] with the evaluation context: identical, plus Excel's year-less date text
/// resolved in the clock's year (`"1/2"` → January 2 of this year, the year `TODAY()` reports).
pub fn coerce_num_in(
    ctx: &dyn crate::traits::FunctionContext<'_>,
    value: &LiteralValue,
) -> Result<f64, ExcelError> {
    crate::coercion::to_number_lenient_with_clock(value, &ctx.locale(), ctx.clock())
}

/// [`coerce_num_in`] for a value read from `arg` — the argument handle carries the interpreter
/// whose locale and clock apply.
pub(crate) fn coerce_num_for(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
    value: &LiteralValue,
) -> Result<f64, ExcelError> {
    arg.lenient_number(value)
}

/// The argument at `index`, or `None` where the call ends before it or leaves its place empty
/// (`ADDRESS(5,3,,TRUE)`): Excel then takes the function's own default. A blank cell is an argument
/// like any other.
pub(crate) fn given<'h, 'a, 'b>(
    args: &'h [crate::traits::ArgumentHandle<'a, 'b>],
    index: usize,
) -> Option<&'h crate::traits::ArgumentHandle<'a, 'b>> {
    args.get(index).filter(|arg| !arg.is_skipped())
}

/// The whole number a count, a position or an index argument gives: the number Excel reads, cut
/// toward zero (`as i64` saturates).
pub(crate) fn whole_number_for(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
    value: &LiteralValue,
) -> Result<i64, ExcelError> {
    Ok(coerce_num_for(arg, value)?.trunc() as i64)
}

/// [`crate::coercion::whole_count`] of a value read from `arg` (`as i64` saturates).
pub(crate) fn whole_count_for(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
    value: &LiteralValue,
) -> Result<i64, ExcelError> {
    Ok(crate::coercion::whole_count(coerce_num_for(arg, value)?) as i64)
}

/// [`crate::coercion::whole_count_from_zero`] of a value read from `arg`.
pub(crate) fn whole_count_from_zero_for(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
    value: &LiteralValue,
) -> Result<i64, ExcelError> {
    Ok(crate::coercion::whole_count_from_zero(coerce_num_for(arg, value)?) as i64)
}

/// [`crate::coercion::whole_digits`] of a value read from `arg`.
pub(crate) fn whole_digits_for(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
    value: &LiteralValue,
) -> Result<i32, ExcelError> {
    Ok(crate::coercion::whole_digits(coerce_num_for(arg, value)?) as i32)
}

/// [`whole_count_for`] of the argument's own value.
pub(crate) fn whole_count_arg(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
) -> Result<i64, ExcelError> {
    whole_count_for(arg, &arg.value()?.into_literal())
}

/// [`whole_number_for`] of the argument's own value.
pub(crate) fn whole_number_arg(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
) -> Result<i64, ExcelError> {
    whole_number_for(arg, &arg.value()?.into_literal())
}

/// A number argument of a function Excel took over from its Analysis ToolPak (`EFFECT`, `MROUND`,
/// `DEC2BIN`, `PRICE` …): read as in any other function, but TRUE and FALSE, typed or in a cell,
/// are no numbers to them.
pub(crate) fn toolpak_num_for(
    arg: &crate::traits::ArgumentHandle<'_, '_>,
    value: &LiteralValue,
) -> Result<f64, ExcelError> {
    match value {
        LiteralValue::Boolean(_) => Err(ExcelError::new_value()),
        other => coerce_num_for(arg, other),
    }
}

/// A yes-or-no argument as Excel reads it: a logical, a number, or the text `TRUE` / `FALSE`. A
/// blank is FALSE and any other text, `"1"` included, is `#VALUE!`.
pub(crate) fn logical_arg(arg: &crate::traits::ArgumentHandle<'_, '_>) -> Result<bool, ExcelError> {
    crate::coercion::to_logical(&arg.value()?.into_literal())
}

/// Get a single numeric argument, with count and error checks.
pub fn unary_numeric_arg(
    args: &[crate::traits::ArgumentHandle<'_, '_>],
) -> Result<f64, ExcelError> {
    if args.len() != 1 {
        return Err(ExcelError::new_value()
            .with_message(format!("Expected 1 argument, got {}", args.len())));
    }
    let v = args[0].value()?.into_literal();
    match v {
        LiteralValue::Error(e) => Err(e),
        other => coerce_num_for(&args[0], &other),
    }
}

/// Get two numeric arguments, with count and error checks.
pub fn binary_numeric_args(
    args: &[crate::traits::ArgumentHandle<'_, '_>],
) -> Result<(f64, f64), ExcelError> {
    if args.len() != 2 {
        return Err(ExcelError::new_value()
            .with_message(format!("Expected 2 arguments, got {}", args.len())));
    }
    let a = args[0].value()?.into_literal();
    let b = args[1].value()?.into_literal();
    let a_num = match a {
        LiteralValue::Error(e) => return Err(e),
        other => coerce_num_for(&args[0], &other)?,
    };
    let b_num = match b {
        LiteralValue::Error(e) => return Err(e),
        other => coerce_num_for(&args[1], &other)?,
    };
    Ok((a_num, b_num))
}

fn calc_from_literal<'b>(
    v: LiteralValue,
    date_system: crate::engine::DateSystem,
) -> crate::traits::CalcValue<'b> {
    match v {
        LiteralValue::Array(rows) => crate::traits::CalcValue::Range(
            crate::engine::range_view::RangeView::from_owned_rows(rows, date_system),
        ),
        other => crate::traits::CalcValue::Scalar(other),
    }
}

pub fn unary_numeric_elementwise<'b, F>(
    args: &[crate::traits::ArgumentHandle<'_, 'b>],
    ctx: &dyn crate::traits::FunctionContext<'b>,
    mut f: F,
) -> Result<crate::traits::CalcValue<'b>, ExcelError>
where
    F: FnMut(f64) -> Result<LiteralValue, ExcelError>,
{
    if args.len() != 1 {
        return Err(ExcelError::new_value()
            .with_message(format!("Expected 1 argument, got {}", args.len())));
    }

    let shape = if let Ok(rv) = args[0].range_view() {
        rv.dims()
    } else if let Ok(cv) = args[0].value() {
        match cv.into_literal() {
            LiteralValue::Array(arr) => (arr.len(), arr.first().map(|r| r.len()).unwrap_or(0)),
            _ => (1, 1),
        }
    } else {
        (1, 1)
    };

    if shape != (1, 1) {
        crate::array_size::check_array_size(shape.0, shape.1)?;
        let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(shape.0);
        if let Ok(view) = args[0].range_view() {
            view.for_each_row(&mut |row| {
                let mut out_row: Vec<LiteralValue> = Vec::with_capacity(row.len());
                for cell in row.iter() {
                    let num_opt = match cell {
                        LiteralValue::Error(e) => return Err(e.clone()),
                        other => crate::coercion::to_number_lenient_with_clock(
                            other,
                            &ctx.locale(),
                            ctx.clock(),
                        )
                        .ok(),
                    };
                    match num_opt {
                        Some(n) => out_row.push(f(n)?),
                        None => out_row.push(LiteralValue::Error(
                            ExcelError::new_value()
                                .with_message("Element is not coercible to number"),
                        )),
                    }
                }
                out.push(out_row);
                Ok(())
            })?;
        } else {
            let v = args[0].value()?.into_literal();
            let LiteralValue::Array(arr) = v else {
                // Defensive: if shape says array but value isn't, treat as scalar.
                let x = unary_numeric_arg(args)?;
                return Ok(calc_from_literal(f(x)?, ctx.date_system()));
            };

            for row in arr {
                let mut out_row: Vec<LiteralValue> = Vec::with_capacity(row.len());
                for cell in row {
                    let num_opt = match &cell {
                        LiteralValue::Error(e) => return Err(e.clone()),
                        other => crate::coercion::to_number_lenient_with_clock(
                            other,
                            &ctx.locale(),
                            ctx.clock(),
                        )
                        .ok(),
                    };
                    match num_opt {
                        Some(n) => out_row.push(f(n)?),
                        None => out_row.push(LiteralValue::Error(
                            ExcelError::new_value()
                                .with_message("Element is not coercible to number"),
                        )),
                    }
                }
                out.push(out_row);
            }
        }

        return Ok(calc_from_literal(
            LiteralValue::Array(out),
            ctx.date_system(),
        ));
    }

    let x = unary_numeric_arg(args)?;
    Ok(calc_from_literal(f(x)?, ctx.date_system()))
}

pub fn binary_numeric_elementwise<'b, F>(
    args: &[crate::traits::ArgumentHandle<'_, 'b>],
    ctx: &dyn crate::traits::FunctionContext<'b>,
    mut f: F,
) -> Result<crate::traits::CalcValue<'b>, ExcelError>
where
    F: FnMut(f64, f64) -> Result<LiteralValue, ExcelError>,
{
    if args.len() != 2 {
        return Err(ExcelError::new_value()
            .with_message(format!("Expected 2 arguments, got {}", args.len())));
    }

    use crate::broadcast::{broadcast_shape, project_index};

    enum Grid<'b> {
        Range(crate::engine::range_view::RangeView<'b>),
        Array(Vec<Vec<LiteralValue>>),
        Scalar(LiteralValue),
    }

    impl<'b> Grid<'b> {
        fn shape(&self) -> (usize, usize) {
            match self {
                Grid::Range(rv) => rv.dims(),
                Grid::Array(arr) => (arr.len(), arr.first().map(|r| r.len()).unwrap_or(0)),
                Grid::Scalar(_) => (1, 1),
            }
        }

        fn get(&self, r: usize, c: usize) -> LiteralValue {
            match self {
                Grid::Range(rv) => rv.get_cell(r, c),
                Grid::Array(arr) => arr
                    .get(r)
                    .and_then(|row| row.get(c))
                    .cloned()
                    .unwrap_or(LiteralValue::Empty),
                Grid::Scalar(v) => v.clone(),
            }
        }
    }

    fn to_grid<'a, 'b>(ah: &crate::traits::ArgumentHandle<'a, 'b>) -> Result<Grid<'b>, ExcelError> {
        if let Ok(rv) = ah.range_view() {
            return Ok(Grid::Range(rv));
        }
        let v = ah.value()?.into_literal();
        Ok(match v {
            LiteralValue::Array(arr) => Grid::Array(arr),
            other => Grid::Scalar(other),
        })
    }

    let g0 = to_grid(&args[0])?;
    let g1 = to_grid(&args[1])?;
    let s0 = g0.shape();
    let s1 = g1.shape();
    let target = broadcast_shape(&[s0, s1])?;

    if target != (1, 1) {
        let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(target.0);
        for r in 0..target.0 {
            let mut out_row = Vec::with_capacity(target.1);
            for c in 0..target.1 {
                let (r0, c0) = project_index((r, c), s0);
                let (r1, c1) = project_index((r, c), s1);
                let lv0 = g0.get(r0, c0);
                let lv1 = g1.get(r1, c1);

                let n0 = match &lv0 {
                    LiteralValue::Error(e) => return Err(e.clone()),
                    other => crate::coercion::to_number_lenient_with_clock(
                        other,
                        &ctx.locale(),
                        ctx.clock(),
                    )
                    .ok(),
                };
                let n1 = match &lv1 {
                    LiteralValue::Error(e) => return Err(e.clone()),
                    other => crate::coercion::to_number_lenient_with_clock(
                        other,
                        &ctx.locale(),
                        ctx.clock(),
                    )
                    .ok(),
                };

                let out_cell = match (n0, n1) {
                    (Some(a), Some(b)) => f(a, b)?,
                    _ => LiteralValue::Error(
                        ExcelError::new_value()
                            .with_message("Elements are not coercible to numbers"),
                    ),
                };
                out_row.push(out_cell);
            }
            out.push(out_row);
        }
        return Ok(calc_from_literal(
            LiteralValue::Array(out),
            ctx.date_system(),
        ));
    }

    let (a, b) = binary_numeric_args(args)?;
    Ok(calc_from_literal(f(a, b)?, ctx.date_system()))
}

/// Lift a scalar function element-wise over range/array arguments with Excel
/// broadcast semantics (the behavior Excel applies inside array context, e.g.
/// `SUMPRODUCT(--ISNUMBER(SEARCH("x", A1:A10)))`).
///
/// Scalar arguments broadcast against range/array arguments. The per-element
/// closure receives one `LiteralValue` per argument and returns the element
/// result; element failures must be encoded as `LiteralValue::Error` so a bad
/// element doesn't poison the rest of the array.
///
/// Range arguments are materialized once up front (same policy as SUMPRODUCT)
/// rather than fetched cell-by-cell, so large-sheet ranges stay O(n). Elements
/// are handed to the closure by reference — no per-element clones — so the
/// closure runs ~400k times on a full-column range without allocator churn.
pub fn lift_elementwise<'b, F>(
    args: &[crate::traits::ArgumentHandle<'_, 'b>],
    ctx: &dyn crate::traits::FunctionContext<'b>,
    mut f: F,
) -> Result<crate::traits::CalcValue<'b>, ExcelError>
where
    F: FnMut(&[&LiteralValue]) -> LiteralValue,
{
    use crate::broadcast::{broadcast_shape, project_index};

    static EMPTY: LiteralValue = LiteralValue::Empty;

    enum Input {
        Scalar(LiteralValue),
        Grid(Vec<Vec<LiteralValue>>),
    }

    impl Input {
        fn shape(&self) -> (usize, usize) {
            match self {
                Input::Grid(g) => (g.len(), g.first().map(|r| r.len()).unwrap_or(0)),
                Input::Scalar(_) => (1, 1),
            }
        }

        fn get(&self, r: usize, c: usize) -> &LiteralValue {
            match self {
                Input::Grid(g) => g.get(r).and_then(|row| row.get(c)).unwrap_or(&EMPTY),
                Input::Scalar(v) => v,
            }
        }
    }

    let mut inputs: Vec<Input> = Vec::with_capacity(args.len());
    let mut shapes: Vec<(usize, usize)> = Vec::with_capacity(args.len());
    for ah in args {
        let input = if let Ok(rv) = ah.range_view() {
            Input::Grid(rv.owned_rows()?)
        } else {
            match ah.value()?.into_literal() {
                LiteralValue::Array(arr) => Input::Grid(arr),
                other => Input::Scalar(other),
            }
        };
        shapes.push(input.shape());
        inputs.push(input);
    }

    let target = match broadcast_shape(&shapes) {
        Ok(t) => t,
        Err(_) => {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
    };

    let mut elems: Vec<&LiteralValue> = Vec::with_capacity(inputs.len());
    if target == (1, 1) {
        for input in &inputs {
            elems.push(input.get(0, 0));
        }
        return Ok(crate::traits::CalcValue::Scalar(f(&elems)));
    }

    let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(target.0);
    for r in 0..target.0 {
        let mut out_row: Vec<LiteralValue> = Vec::with_capacity(target.1);
        for c in 0..target.1 {
            elems.clear();
            for (input, &shape) in inputs.iter().zip(shapes.iter()) {
                let (rr, cc) = project_index((r, c), shape);
                elems.push(input.get(rr, cc));
            }
            out_row.push(f(&elems));
        }
        out.push(out_row);
    }
    Ok(calc_from_literal(
        LiteralValue::Array(out),
        ctx.date_system(),
    ))
}

/// Forward-looking: clamp numeric result to Excel-friendly finite values.
/// Converts NaN to `#NUM!` and +/-Inf to large finite sentinels if desired.
pub fn sanitize_numeric_result(n: f64) -> Result<f64, ExcelError> {
    crate::coercion::sanitize_numeric(n)
}

/// Forward-looking: try converting text that looks like a number (Excel often parses text numbers).
pub fn coerce_text_to_number_maybe(value: &LiteralValue) -> Option<f64> {
    match value {
        LiteralValue::Text(_) => crate::coercion::to_number_lenient(value).ok(),
        _ => None,
    }
}

/// Forward-looking: common rounding strategy for functions requiring specific rounding.
pub fn round_to_precision(n: f64, digits: i32) -> f64 {
    if digits <= 0 {
        return n.round();
    }
    let factor = 10f64.powi(digits);
    (n * factor).round() / factor
}

pub fn collapse_if_scalar(
    rows: Vec<Vec<LiteralValue>>,
    date_system: crate::engine::DateSystem,
) -> crate::traits::CalcValue<'static> {
    // A lone text, logical or blank stays an array of one: a function over a list passes it over
    // in an array and reads it as a value of the formula's own (`SUM(UNIQUE(A1:A9))`).
    let reads_the_same_alone = !matches!(
        rows.first().and_then(|row| row.first()),
        Some(LiteralValue::Text(_) | LiteralValue::Boolean(_) | LiteralValue::Empty)
    );
    if rows.len() == 1 && rows[0].len() == 1 && reads_the_same_alone {
        crate::traits::CalcValue::Scalar(rows[0][0].clone())
    } else {
        crate::traits::CalcValue::Range(crate::engine::range_view::RangeView::from_owned_rows(
            rows,
            date_system,
        ))
    }
}

// ─────────────────────────────── Criteria helpers (shared by *IF* aggregators) ───────────────────────────────

/// Match a value against a parsed `CriteriaPredicate` (see `crate::args::CriteriaPredicate`).
/// Implements Excel-style semantics for equality (case-insensitive text, lenient numeric),
/// inequality comparisons with numeric coercion, wildcard text matching, and type tests.
/// The one place that decides whether a cell satisfies a criterion. Every
/// vectorised fast path (Arrow masks in `criteria_aggregates` and
/// `compute_criteria_mask`) must agree with this function; when a chunk holds
/// values the fast path cannot classify it falls back here per cell.
///
/// Excel semantics: numeric criteria compare against numbers (and numeric
/// text for `=`/`<>`), as both read at 15 digits; booleans only equal booleans; text equality is
/// case-insensitive and never matches numbers; wildcards match text only;
/// `<>` is the exact complement of `=` (so it also matches blanks and cells of
/// another type).
pub fn criteria_match(pred: &crate::args::CriteriaPredicate, v: &LiteralValue) -> bool {
    use crate::args::CriteriaPredicate as P;
    match pred {
        P::Eq(t) => criteria_equal(t, v),
        P::EqYearless { serial, today } => equals_number(*serial, v, Some(*today)),
        // `<>n` excludes the cells that hold that number and no others: Excel counts text that
        // reads as it (`"1"` is not excluded by `"<>1"`), though `=1` matches the same text.
        P::Ne(t @ (LiteralValue::Number(_) | LiteralValue::Int(_))) => {
            numeric_cell(v).is_none() || !criteria_equal(t, v)
        }
        P::Ne(t) => !criteria_equal(t, v),
        P::Gt(n) => compared_number(v, *n).is_some_and(Ordering::is_gt),
        P::Ge(n) => compared_number(v, *n).is_some_and(Ordering::is_ge),
        P::Lt(n) => compared_number(v, *n).is_some_and(Ordering::is_lt),
        P::Le(n) => compared_number(v, *n).is_some_and(Ordering::is_le),
        P::TextGt(s) => text_cell(v).is_some_and(|t| text_cmp(t, s).is_gt()),
        P::TextGe(s) => text_cell(v).is_some_and(|t| text_cmp(t, s).is_ge()),
        P::TextLt(s) => text_cell(v).is_some_and(|t| text_cmp(t, s).is_lt()),
        P::TextLe(s) => text_cell(v).is_some_and(|t| text_cmp(t, s).is_le()),
        P::TextLike {
            pattern,
            case_insensitive,
        } => text_like_match(pattern, *case_insensitive, v),
        P::NotLike(inner) => !criteria_match(inner, v),
        P::IsBlank => matches!(v, LiteralValue::Empty),
        P::IsNotBlank => !matches!(v, LiteralValue::Empty),
        P::IsBlankOrEmptyText => match v {
            LiteralValue::Empty => true,
            LiteralValue::Text(t) => t.is_empty(),
            _ => false,
        },
        P::IsNumber => numeric_cell(v).is_some(),
        P::IsText => matches!(v, LiteralValue::Text(_)),
        P::IsLogical => matches!(v, LiteralValue::Boolean(_)),
    }
}

/// [`criteria_match`] for a column of numbers at once, null where the cell holds none: those are
/// matched one by one. `None` for a criterion that compares with no number.
pub(crate) fn numbers_match(
    pred: &crate::args::CriteriaPredicate,
    numbers: &Float64Array,
) -> Option<BooleanArray> {
    use crate::args::CriteriaPredicate as P;
    let bounds = |n: f64| {
        let (low, high) = crate::coercion::read_alike(n);
        (
            Float64Array::new_scalar(low),
            Float64Array::new_scalar(high),
        )
    };
    let equal = |n: f64| {
        let (low, high) = bounds(n);
        boolean::and(&cmp::gt_eq(numbers, &low)?, &cmp::lt_eq(numbers, &high)?)
    };
    let number = |v: &LiteralValue| match v {
        LiteralValue::Number(n) => Some(*n),
        LiteralValue::Int(i) => Some(*i as f64),
        _ => None,
    };
    match pred {
        P::Gt(n) => cmp::gt(numbers, &bounds(*n).1),
        P::Ge(n) => cmp::gt_eq(numbers, &bounds(*n).0),
        P::Lt(n) => cmp::lt(numbers, &bounds(*n).0),
        P::Le(n) => cmp::lt_eq(numbers, &bounds(*n).1),
        P::Eq(v) => equal(number(v)?),
        P::EqYearless { serial, .. } => equal(*serial),
        P::Ne(v) => equal(number(v)?).and_then(|equal| boolean::not(&equal)),
        _ => return None,
    }
    .ok()
}

/// How the number a cell holds compares with a criterion's.
fn compared_number(cell: &LiteralValue, number: f64) -> Option<Ordering> {
    numeric_cell(cell).and_then(|held| compare_as_shown(held, number))
}

/// Numeric view of a cell for criteria comparisons: numbers and date/time
/// serials only — text, booleans and blanks are never numbers here.
fn numeric_cell(v: &LiteralValue) -> Option<f64> {
    match v {
        LiteralValue::Number(n) => Some(*n),
        LiteralValue::Int(i) => Some(*i as f64),
        LiteralValue::Text(_) | LiteralValue::Boolean(_) | LiteralValue::Empty => None,
        other => other.as_serial_number(),
    }
}

fn text_cell(v: &LiteralValue) -> Option<&str> {
    match v {
        LiteralValue::Text(t) => Some(t.as_str()),
        _ => None,
    }
}

fn text_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// The number a text cell reads as. A date written without its year is one of `today`'s year, and
/// is not read without it.
fn text_number(text: &str, today: Option<chrono::NaiveDate>) -> Option<f64> {
    crate::locale::Locale::invariant()
        .parse_number_invariant(text)
        .or_else(|| {
            text.bytes()
                .any(|b| b.is_ascii_digit())
                .then(|| crate::coercion::parse_date_time_text_on(text, today))
                .flatten()
        })
}

/// Whether `cell` holds `number`, or a text that reads as it: one that reads as a number, a date
/// or a time ("1", "2024-01-05", "12:00") matches a numeric criterion in Excel.
fn equals_number(number: f64, cell: &LiteralValue, today: Option<chrono::NaiveDate>) -> bool {
    let held = match cell {
        LiteralValue::Text(t) => text_number(t, today),
        other => numeric_cell(other),
    };
    held.and_then(|held| compare_as_shown(held, number))
        .is_some_and(Ordering::is_eq)
}

/// `=` semantics of a criterion value against a cell value.
fn criteria_equal(criterion: &LiteralValue, cell: &LiteralValue) -> bool {
    match criterion {
        LiteralValue::Number(n) => equals_number(*n, cell, None),
        LiteralValue::Int(i) => equals_number(*i as f64, cell, None),
        LiteralValue::Boolean(b) => matches!(cell, LiteralValue::Boolean(c) if c == b),
        LiteralValue::Text(s) => match cell {
            LiteralValue::Text(t) => text_cmp(t, s).is_eq(),
            LiteralValue::Empty => s.is_empty(),
            _ => false,
        },
        LiteralValue::Empty => match cell {
            LiteralValue::Empty => true,
            LiteralValue::Text(t) => t.is_empty(),
            _ => false,
        },
        LiteralValue::Error(e) => matches!(cell, LiteralValue::Error(f) if f.kind == e.kind),
        other => match (other.as_serial_number(), numeric_cell(cell)) {
            (Some(a), Some(b)) => compare_as_shown(a, b).is_some_and(Ordering::is_eq),
            _ => other == cell,
        },
    }
}

fn text_like_match(pattern: &str, case_insensitive: bool, v: &LiteralValue) -> bool {
    // Wildcards match text cells only: `"?"` never matches a number or a
    // boolean, `"*"` counts text cells and nothing else.
    let Some(s) = text_cell(v) else {
        return false;
    };
    let (pat, text) = if case_insensitive {
        (pattern.to_lowercase(), s.to_lowercase())
    } else {
        (pattern.to_string(), s.to_string())
    };

    // Fast-path for anchored patterns without '?' or escape sequences
    if !pat.contains('?') && !pat.contains('~') {
        // Pattern like "text*" - starts with
        if pat.ends_with('*') && !pat[..pat.len() - 1].contains('*') {
            return text.starts_with(&pat[..pat.len() - 1]);
        }
        // Pattern like "*text" - ends with
        if pat.starts_with('*') && !pat[1..].contains('*') {
            return text.ends_with(&pat[1..]);
        }
        // Pattern like "*text*" - contains
        if pat.starts_with('*') && pat.ends_with('*') && !pat[1..pat.len() - 1].contains('*') {
            return text.contains(&pat[1..pat.len() - 1]);
        }
        // Pattern with no wildcards - exact match
        if !pat.contains('*') {
            return text == pat;
        }
    }

    // Fall back to general wildcard matching for complex patterns
    wildcard_match(&pat, &text)
}

/// Glob-style matcher for Excel wildcards: `*` any run, `?` one character,
/// `~` escapes the following `*`, `?` or `~`.
fn wildcard_match(pat: &str, text: &str) -> bool {
    fn helper(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        match p[0] {
            '*' => (0..=t.len()).any(|i| helper(&p[1..], &t[i..])),
            '?' => !t.is_empty() && helper(&p[1..], &t[1..]),
            '~' if p.len() > 1 && matches!(p[1], '*' | '?' | '~') => {
                t.first() == Some(&p[1]) && helper(&p[2..], &t[1..])
            }
            ch => t.first() == Some(&ch) && helper(&p[1..], &t[1..]),
        }
    }
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    helper(&p, &t)
}

// ─────────────────────────────── ArgSchema presets ───────────────────────────────

/// Single scalar argument of any type.
/// Used by many unary or variadic-any functions (e.g., `LEN`, `TYPE`, simple wrappers).
pub static ARG_ANY_ONE: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| vec![ArgSchema::any()]);

/// Two scalar arguments of any type.
/// Used by generic binary functions (e.g., comparisons, concatenation variants).
pub static ARG_ANY_TWO: LazyLock<Vec<ArgSchema>> =
    LazyLock::new(|| vec![ArgSchema::any(), ArgSchema::any()]);

/// Single numeric scalar argument, with lenient text-to-number coercion.
/// Ideal for elementwise numeric functions (e.g., `SIN`, `COS`, `ABS`).
pub static ARG_NUM_LENIENT_ONE: LazyLock<Vec<ArgSchema>> =
    LazyLock::new(|| vec![{ ArgSchema::number_lenient_scalar() }]);

/// Two numeric scalar arguments, with lenient text-to-number coercion.
/// Suited for binary numeric operations (e.g., `ATAN2`, `POWER`, `LOG(base)`).
pub static ARG_NUM_LENIENT_TWO: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![{ ArgSchema::number_lenient_scalar() }, {
        ArgSchema::number_lenient_scalar()
    }]
});

/// Three numeric scalar arguments, with lenient text-to-number coercion.
/// Suited for `CEILING.MATH` / `FLOOR.MATH` (`number, [significance], [mode]`).
pub static ARG_NUM_LENIENT_THREE: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![
        { ArgSchema::number_lenient_scalar() },
        { ArgSchema::number_lenient_scalar() },
        { ArgSchema::number_lenient_scalar() },
    ]
});

/// Single range argument, numeric semantics with lenient text-to-number coercion.
/// Best for reductions over ranges (e.g., `SUM`, `AVERAGE`, `COUNT`-like families).
pub static ARG_RANGE_NUM_LENIENT_ONE: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![{
        let mut s = ArgSchema::number_lenient_scalar();
        s.shape = ShapeKind::Range;
        s.coercion = CoercionPolicy::NumberLenientText;
        s
    }]
});

/// Two required numeric range arguments (`PERCENTOF(data_subset, data_all)`).
pub static ARG_RANGE_NUM_LENIENT_TWO: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    let range_num = || {
        let mut s = ArgSchema::number_lenient_scalar();
        s.shape = ShapeKind::Range;
        s.coercion = CoercionPolicy::NumberLenientText;
        s
    };
    vec![range_num(), range_num()]
});
