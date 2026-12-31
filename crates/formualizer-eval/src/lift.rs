//! Element-wise lifting of scalar functions over array / range arguments.
//!
//! Excel evaluates a scalar function whose argument is an array once per element and
//! returns an array of the same shape (`LEN(A1:A3)` → `{1;2;3}`, `LEFT("abc",{1,2})` →
//! `{"a","ab"}`), broadcasting 1×1 and vector arguments against each other and padding
//! the cells a shorter vector does not cover with `#N/A`. Functions opt in through
//! [`FnCaps::ELEMENTWISE`]; reductions, lookups and anything that legitimately consumes a
//! whole range keep their range arguments untouched. A function that takes one value in some
//! places and a range in others, or that treats a range otherwise than a list, says so by place
//! ([`places`]).

use crate::args::{ArgSchema, ValidationOptions, validate_and_prepare};
use crate::array_size::check_held;
use crate::traits::{ArgumentHandle, CalcValue};
use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_parse::parser::{ASTNode, ASTNodeType};
use rustc_hash::FxHashMap;
use std::sync::OnceLock;

pub(crate) type Shape = (usize, usize);

/// An evaluated argument, split into "one value" and "a grid of values" for broadcasting.
pub(crate) enum Lifted {
    Scalar(LiteralValue),
    Array(Vec<Vec<LiteralValue>>, Shape),
}

pub(crate) fn materialize(arg: &ArgumentHandle<'_, '_>) -> Result<Lifted, ExcelError> {
    materialize_value(arg.value()?)
}

/// A 1×1 array or range counts as a scalar so single-cell references keep the scalar path.
pub(crate) fn materialize_value(value: CalcValue<'_>) -> Result<Lifted, ExcelError> {
    Ok(match value {
        CalcValue::Scalar(LiteralValue::Array(rows)) => {
            let shape = (rows.len(), rows.first().map(|r| r.len()).unwrap_or(0));
            if shape == (1, 1) {
                Lifted::Scalar(rows[0][0].clone())
            } else {
                Lifted::Array(rows, shape)
            }
        }
        CalcValue::Scalar(v) => Lifted::Scalar(v),
        CalcValue::Range(rv) => {
            let (rows, cols) = rv.dims();
            if rows == 1 && cols == 1 {
                Lifted::Scalar(rv.get_cell(0, 0))
            } else {
                Lifted::Array(rv.owned_rows()?, (rows, cols))
            }
        }
        CalcValue::Callable(_) => Lifted::Scalar(LiteralValue::Error(
            ExcelError::new(ExcelErrorKind::Calc).with_message("LAMBDA value must be invoked"),
        )),
    })
}

/// [`materialize_value`] for one more operand beside those of the shapes `held`, which this one's
/// joins when it is an array. Refused before its cells are copied when they are all too many to
/// hold at once.
fn materialize_beside(value: CalcValue<'_>, held: &mut Vec<Shape>) -> Result<Lifted, ExcelError> {
    let shape = match &value {
        CalcValue::Range(range) => Some(range.dims()).filter(|&shape| shape != (1, 1)),
        CalcValue::Scalar(_) | CalcValue::Callable(_) => None,
    };
    if let Some(shape) = shape {
        held.push(shape);
        check_held(held, target_shape(held))?;
    }
    let lifted = materialize_value(value)?;
    if let (None, Lifted::Array(_, shape)) = (shape, &lifted) {
        held.push(*shape);
    }
    Ok(lifted)
}

/// Excel's operator/function broadcasting: a dimension of 1 stretches; otherwise the
/// result takes the larger extent and cells a shorter operand does not reach become `#N/A`.
pub(crate) fn target_shape(shapes: &[Shape]) -> Shape {
    shapes.iter().fold((1, 1), |(r, c), &(sr, sc)| {
        (
            if r == 1 { sr } else { r.max(sr) },
            if c == 1 { sc } else { c.max(sc) },
        )
    })
}

pub(crate) fn pick(rows: &[Vec<LiteralValue>], shape: Shape, i: usize, j: usize) -> LiteralValue {
    let r = if shape.0 == 1 { 0 } else { i };
    let c = if shape.1 == 1 { 0 } else { j };
    match rows.get(r).and_then(|row| row.get(c)) {
        Some(v) => v.clone(),
        None => LiteralValue::Error(ExcelError::new(ExcelErrorKind::Na)),
    }
}

/// Evaluate `eval` once per broadcast element when at least one of the arguments at
/// `positions` is a multi-cell array or range, substituting that element as a literal while
/// every other argument keeps its original (lazy, reference-capable) handle. Returns `None`
/// when none of those arguments is array-shaped so the caller takes its normal path.
///
/// This is Excel's array lift for the *criteria* slot of the criteria aggregates:
/// `COUNTIF(A1:A8,{1,2})` is `{2,1}`, `COUNTIF(C1:C5,C1:C5)` counts each element,
/// `SUMIF(rng,{"x","y"},sum)` and `SUMIFS(sum,rng,{"x","y"})` spill one total per criterion,
/// and `SUM(COUNTIF(rng,{…}))` / `SUMPRODUCT(SUMIF(…,{…}))` fold the spill. The range
/// arguments are never materialized — only the criteria are.
pub(crate) fn lift_array_arguments<'a, 'b>(
    args: &[ArgumentHandle<'a, 'b>],
    positions: &[usize],
    eval: &Eval<'_, 'b>,
) -> Result<Option<CalcValue<'b>>, ExcelError> {
    let mut arrays: Vec<(usize, Vec<Vec<LiteralValue>>, Shape)> = Vec::new();
    let mut shapes: Vec<Shape> = Vec::new();
    for &pos in positions {
        let Some(arg) = args.get(pos) else { continue };
        if let Lifted::Array(rows, shape) = materialize_beside(arg.value()?, &mut shapes)? {
            arrays.push((pos, rows, shape));
        }
    }
    if arrays.is_empty() {
        return Ok(None);
    }
    let (rows, cols) = target_shape(&shapes);
    check_held(&shapes, (rows, cols))?;
    let interp = args[0].interp();

    let mut out = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut row = Vec::with_capacity(cols);
        for j in 0..cols {
            let nodes: Vec<ASTNode> = arrays
                .iter()
                .map(|(_, data, shape)| {
                    ASTNode::new(ASTNodeType::Literal(pick(data, *shape, i, j)), None)
                })
                .collect();
            let handles: Vec<ArgumentHandle<'_, 'b>> = args
                .iter()
                .enumerate()
                .map(
                    |(k, h)| match arrays.iter().position(|(pos, _, _)| *pos == k) {
                        Some(idx) => ArgumentHandle::new(&nodes[idx], interp.clone()),
                        None => h.rebound(),
                    },
                )
                .collect();
            let cell = match eval(&handles) {
                Ok(cv) => match cv.into_literal() {
                    LiteralValue::Array(inner) => inner
                        .first()
                        .and_then(|r| r.first())
                        .cloned()
                        .unwrap_or(LiteralValue::Empty),
                    v => v,
                },
                Err(e) => LiteralValue::Error(e),
            };
            row.push(cell);
        }
        out.push(row);
    }
    Ok(Some(CalcValue::Scalar(LiteralValue::Array(out))))
}

/// A function's own `eval`. Handed over as a callback and not as a type, so that what goes through
/// lists is compiled once and not once for each function: a browser downloads and compiles it.
type Eval<'e, 'b> =
    dyn for<'x> Fn(&[ArgumentHandle<'x, 'b>]) -> Result<CalcValue<'b>, ExcelError> + 'e;

/// Call `eval` once per broadcast element when at least one argument is a multi-cell
/// array or range. Returns `None` when every argument is scalar-shaped so the caller can
/// take the normal path.
pub(crate) fn lift_elementwise<'b>(
    args: &[ArgumentHandle<'_, 'b>],
    eval: &Eval<'_, 'b>,
) -> Result<Option<CalcValue<'b>>, ExcelError> {
    if args.is_empty() {
        return Ok(None);
    }
    let mut lifted = Vec::with_capacity(args.len());
    let mut shapes = Vec::new();
    for arg in args {
        lifted.push(materialize_beside(arg.value()?, &mut shapes)?);
    }
    if shapes.is_empty() {
        return Ok(None);
    }
    let (rows, cols) = target_shape(&shapes);
    check_held(&shapes, (rows, cols))?;
    let interp = args[0].interp();

    let mut out = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut row = Vec::with_capacity(cols);
        for j in 0..cols {
            let nodes: Vec<ASTNode> = lifted
                .iter()
                .map(|l| {
                    let v = match l {
                        Lifted::Scalar(v) => v.clone(),
                        Lifted::Array(data, shape) => pick(data, *shape, i, j),
                    };
                    ASTNode::new(ASTNodeType::Literal(v), None)
                })
                .collect();
            let handles: Vec<ArgumentHandle<'_, 'b>> = nodes
                .iter()
                .map(|n| ArgumentHandle::new(n, interp.clone()))
                .collect();
            let cell = match eval(&handles) {
                Ok(cv) => match cv.into_literal() {
                    // A function that itself produced an array for one element keeps
                    // the result shape sane by contributing its top-left value.
                    LiteralValue::Array(inner) => inner
                        .first()
                        .and_then(|r| r.first())
                        .cloned()
                        .unwrap_or(LiteralValue::Empty),
                    v => v,
                },
                Err(e) => LiteralValue::Error(e),
            };
            row.push(cell);
        }
        out.push(row);
    }
    Ok(Some(CalcValue::Scalar(LiteralValue::Array(out))))
}

/// What a place of a function's arguments does with a list or with several cells, for the
/// functions that are not [`FnCaps::ELEMENTWISE`](crate::function::FnCaps::ELEMENTWISE).
/// Every entry is Excel's own answer to the function called with `{1,2}`, `{1;2}`,
/// `{1,2;3,1}` and ranges in that place (Excel for Mac 16.118).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// `r`: taken as it is; the function goes through it itself.
    Whole,
    /// `v`: one answer for each item of a list and for each cell of a range.
    Each,
    /// `u`: one answer for each item of a list; a range is `#VALUE!`. The functions of the
    /// former Analysis ToolPak, which were never handed a range's cells.
    EachOfList,
    /// `f`: one answer for each item of a list; a range is its first cell.
    EachOrFirstCell,
    /// `l`: one answer for each item of a list; a range is taken as it is.
    EachOrWholeRange,
    /// `c`: a column (row) number of the table in the argument before it. One answer for each, and
    /// one error for the whole call when one of them is not in the table.
    LineOfTable,
}

/// The functions by the kinds of their places; the last kind stands for every place after it.
const PLACES: &[(&str, &str)] = &[
    (
        "ADDRESS ASC BETA.DIST BETA.INV BINOM.DIST BINOM.DIST.RANGE BINOM.INV BITAND BITOR \
         BITRSHIFT BITXOR CHISQ.DIST CHISQ.DIST.RT CHISQ.INV CHISQ.INV.RT CONCATENATE \
         CONFIDENCE.NORM CONFIDENCE.T DB DBCS DDB EXPON.DIST FISHER FISHERINV GAMMA.DIST GAMMALN \
         GAMMALN.PRECISE GAUSS HYPGEOMDIST ISPMT LOGNORM.DIST LOGNORM.INV LOGNORMDIST \
         NEGBINOM.DIST NEGBINOMDIST NORM.DIST NORM.INV NORM.S.DIST NORM.S.INV NORMSDIST PDURATION \
         PHI RATE RRI SLN STANDARDIZE SYD T.DIST.2T T.DIST.RT TDIST VALUETOTEXT VDB WEIBULL.DIST",
        "v",
    ),
    (
        "ACCRINT ACCRINTM AMORDEGRC AMORLINC BIN2DEC BIN2HEX BIN2OCT CONVERT COUPDAYBS COUPDAYS \
         COUPDAYSNC COUPNCD COUPPCD CUMIPMT CUMPRINC DEC2BIN DEC2HEX DEC2OCT DOLLARDE DOLLARFR \
         DURATION EFFECT ERF.PRECISE ERFC.PRECISE EUROCONVERT HEX2BIN HEX2DEC HEX2OCT IMABS \
         IMAGINARY IMARGUMENT IMCONJUGATE IMCOS IMDIV IMEXP IMLN IMLOG10 IMLOG2 IMSIN IMSQRT \
         IMSUB INTRATE MDURATION NOMINAL OCT2BIN OCT2DEC OCT2HEX ODDFPRICE ODDFYIELD ODDLPRICE \
         ODDLYIELD PRICE PRICEDISC PRICEMAT RANDBETWEEN RECEIVED TBILLEQ TBILLPRICE TBILLYIELD \
         YIELD YIELDDISC YIELDMAT",
        "u",
    ),
    ("FVSCHEDULE XNPV", "ur"),
    ("SERIESSUM", "uuur"),
    ("NETWORKDAYS WORKDAY", "uur"),
    ("NETWORKDAYS.INTL WORKDAY.INTL", "uuvr"),
    ("FORECAST.LINEAR NPV SUBTOTAL", "vr"),
    ("AGGREGATE", "vvrfr"),
    (
        "ARRAYTOTEXT IRR LARGE MIRR PERCENTILE.EXC PERCENTILE.INC PERCENTRANK.EXC \
         PERCENTRANK.INC QUARTILE.EXC QUARTILE.INC SMALL TRIMMEAN Z.TEST",
        "rv",
    ),
    ("RANK.AVG RANK.EQ", "vrv"),
    ("FORECAST.ETS FORECAST.ETS.CONFINT", "vrrv"),
    ("FORECAST.ETS.SEASONALITY FORECAST.ETS.STAT", "rrv"),
    ("HLOOKUP VLOOKUP", "rrcv"),
    ("MATCH", "rrf"),
    ("XMATCH", "rrv"),
    ("XLOOKUP", "rrrrv"),
    ("XIRR", "rru"),
    ("PROB T.TEST", "rrvv"),
    ("LINEST LOGEST", "rrv"),
    ("GROWTH TREND", "rrrv"),
    ("TEXTJOIN", "rvr"),
    ("TEXTSPLIT", "vr"),
    ("N T", "f"),
    ("GETPIVOTDATA", "llv"),
    ("DROP EXPAND TAKE TOCOL TOROW WRAPCOLS WRAPROWS", "rv"),
    (
        "HYPERLINK MUNIT RANDARRAY REGEXEXTRACT REGEXREPLACE REGEXTEST SEQUENCE",
        "v",
    ),
];

/// The places of the function `name`, for one that has places of its own.
pub(crate) fn places(name: &str) -> Option<&'static str> {
    static KINDS: OnceLock<FxHashMap<&'static str, &'static str>> = OnceLock::new();
    KINDS
        .get_or_init(|| {
            PLACES
                .iter()
                .flat_map(|(names, kinds)| names.split_whitespace().map(|name| (name, *kinds)))
                .collect()
        })
        .get(name)
        .copied()
}

fn place(kinds: &str, index: usize) -> Place {
    let kinds = kinds.as_bytes();
    match kinds.get(index).or(kinds.last()) {
        Some(b'v') => Place::Each,
        Some(b'u') => Place::EachOfList,
        Some(b'f') => Place::EachOrFirstCell,
        Some(b'l') => Place::EachOrWholeRange,
        Some(b'c') => Place::LineOfTable,
        _ => Place::Whole,
    }
}

/// Whether the function `name` answers once for each cell of what stands at its place `index`.
pub(crate) fn goes_through(name: &str, index: usize) -> bool {
    places(&name.to_ascii_uppercase()).is_some_and(|kinds| place(kinds, index) != Place::Whole)
}

/// What [`lift_places`] asks of the function it calls.
pub(crate) struct Lifting {
    pub name: &'static str,
    pub kinds: &'static str,
    pub schema: &'static [ArgSchema],
    pub min_args: usize,
}

/// The call of a function with every list and range where its `kinds` say one value is taken gone
/// through as Excel does. `None` when there is none: the caller takes its normal path.
///
/// A whole column or row written in such a place (`SLN(A:A,…)`) is left to the function: in a
/// file from before dynamic arrays it is the one cell on the formula's own row.
pub(crate) fn lift_places<'b>(
    fun: &Lifting,
    args: &[ArgumentHandle<'_, 'b>],
    eval: &Eval<'_, 'b>,
) -> Result<Option<CalcValue<'b>>, ExcelError> {
    // `AGGREGATE` takes a k with the functions that have one, 14 to 19; with any other, what stands
    // there is a further range.
    let kinds = if fun.name == "AGGREGATE" && !aggregates_by_rank(args) {
        "vvr"
    } else {
        fun.kinds
    };
    let refused = |kind| {
        Ok(Some(CalcValue::Scalar(LiteralValue::Error(
            ExcelError::new(kind),
        ))))
    };
    let mut each: Vec<(usize, Vec<Vec<LiteralValue>>, Shape)> = Vec::new();
    let mut first: Vec<(usize, LiteralValue)> = Vec::new();
    let mut shapes: Vec<Shape> = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        let place = place(kinds, index);
        if place == Place::Whole || arg.is_skipped() || arg.is_open_ended() {
            continue;
        }
        let value = match arg.value() {
            Ok(value) => value,
            // The function's to answer, in its own order.
            Err(_) => return Ok(None),
        };
        if let CalcValue::Range(range) = &value
            && range.dims() != (1, 1)
            && arg.holds_cells()
        {
            match place {
                Place::EachOrFirstCell => {
                    first.push((index, range.get_cell(0, 0)));
                    continue;
                }
                Place::EachOrWholeRange => continue,
                Place::EachOfList => return refused(ExcelErrorKind::Value),
                _ => {}
            }
        }
        let Lifted::Array(rows, shape) = materialize_beside(value, &mut shapes)? else {
            continue;
        };
        if place == Place::LineOfTable
            && let Some(kind) = line_not_in_the_table(fun.name, args, &rows)
        {
            return refused(kind);
        }
        each.push((index, rows, shape));
    }
    if each.is_empty() && first.is_empty() {
        return Ok(None);
    }
    let (rows, cols) = target_shape(&shapes);
    check_held(&shapes, (rows, cols))?;
    let interp = args[0].interp();
    // An argument worked out here is worked out once, not once for each item.
    for (index, arg) in args.iter().enumerate() {
        if place(kinds, index) == Place::Whole && !arg.is_skipped() && !arg.is_plain_reference() {
            let _ = arg.value();
        }
    }
    let answer = |i: usize, j: usize| -> Result<CalcValue<'b>, ExcelError> {
        let nodes: Vec<(usize, ASTNode)> = each
            .iter()
            .map(|(index, data, shape)| (*index, pick(data, *shape, i, j)))
            .chain(first.iter().cloned())
            .map(|(index, value)| (index, ASTNode::new(ASTNodeType::Literal(value), None)))
            .collect();
        let handles: Vec<ArgumentHandle<'_, 'b>> = args
            .iter()
            .enumerate()
            .map(
                |(index, arg)| match nodes.iter().find(|(at, _)| *at == index) {
                    Some((_, node)) => ArgumentHandle::new(node, interp.clone()),
                    None => arg.rebound_with_its_value(),
                },
            )
            .collect();
        validate_and_prepare(
            &handles,
            fun.schema,
            ValidationOptions {
                warn_only: false,
                min_args: fun.min_args,
            },
        )?;
        eval(&handles)
    };
    if each.is_empty() {
        return Ok(Some(match answer(0, 0) {
            Ok(value) => value,
            Err(e) => CalcValue::Scalar(LiteralValue::Error(e)),
        }));
    }
    let mut out = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut row = Vec::with_capacity(cols);
        for j in 0..cols {
            row.push(match answer(i, j) {
                Ok(value) => match value.into_literal() {
                    LiteralValue::Array(inner) => inner
                        .first()
                        .and_then(|r| r.first())
                        .cloned()
                        .unwrap_or(LiteralValue::Empty),
                    value => value,
                },
                Err(e) => LiteralValue::Error(e),
            });
        }
        out.push(row);
    }
    Ok(Some(CalcValue::Scalar(LiteralValue::Array(out))))
}

fn aggregates_by_rank(args: &[ArgumentHandle<'_, '_>]) -> bool {
    let number = args[0].value().and_then(materialize_value);
    let number = match number {
        Ok(Lifted::Scalar(number)) => number,
        Ok(Lifted::Array(rows, shape)) => pick(&rows, shape, 0, 0),
        Err(_) => return false,
    };
    args[0]
        .lenient_number(&number)
        .is_ok_and(|number| (14.0..20.0).contains(&number))
}

/// The error of the first item that is no column of the table of `VLOOKUP` (row, of `HLOOKUP`):
/// `#VALUE!` below 1, `#REF!` past the table's last. One such item answers for the whole call.
fn line_not_in_the_table(
    name: &str,
    args: &[ArgumentHandle<'_, '_>],
    items: &[Vec<LiteralValue>],
) -> Option<ExcelErrorKind> {
    let table = args.get(1)?.range_view_unread().ok()?;
    let (rows, columns) = table.dims();
    let lines = if name == "HLOOKUP" { rows } else { columns };
    items.iter().flatten().find_map(|item| match item {
        LiteralValue::Error(_) => None,
        item => match args[0].lenient_number(item) {
            Ok(line) if line.trunc() > lines as f64 => Some(ExcelErrorKind::Ref),
            Ok(line) if line >= 1.0 => None,
            _ => Some(ExcelErrorKind::Value),
        },
    })
}
