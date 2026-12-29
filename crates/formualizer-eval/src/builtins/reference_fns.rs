use crate::args::{ArgSchema, CoercionPolicy, ShapeKind};
use crate::function::{FnCaps, Function};
use crate::traits::{ArgumentHandle, FunctionContext};
use formualizer_common::{ArgKind, ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_parse::parser::ReferenceType;

fn number_strict_scalar() -> ArgSchema {
    ArgSchema {
        kinds: smallvec::smallvec![ArgKind::Number],
        required: true,
        by_ref: false,
        shape: ShapeKind::Scalar,
        coercion: CoercionPolicy::NumberStrict,
        max: None,
        repeating: None,
        default: None,
    }
}

fn arg_byref_array() -> Vec<ArgSchema> {
    vec![
        // Accept both references and array literals
        ArgSchema {
            kinds: smallvec::smallvec![ArgKind::Any],
            required: true,
            by_ref: false,
            shape: ShapeKind::Range,
            coercion: CoercionPolicy::None,
            max: None,
            repeating: None,
            default: None,
        },
        number_strict_scalar(),
        // Column is optional for 1D arrays
        ArgSchema {
            kinds: smallvec::smallvec![ArgKind::Number],
            required: false,
            by_ref: false,
            shape: ShapeKind::Scalar,
            coercion: CoercionPolicy::NumberStrict,
            max: None,
            repeating: None,
            default: None,
        },
        // area_num: which area of a union reference `(A1:A5,C1:C5)` to index (default 1)
        ArgSchema {
            kinds: smallvec::smallvec![ArgKind::Number],
            required: false,
            by_ref: false,
            shape: ShapeKind::Scalar,
            coercion: CoercionPolicy::NumberStrict,
            max: None,
            repeating: None,
            default: None,
        },
    ]
}

/// `INDEX`'s optional `area_num` (1-based, default 1) as an index into `areas`: `#REF!` when
/// out of range, `#VALUE!` when not numeric.
fn index_area<'a>(
    areas: &'a [ReferenceType],
    area_arg: Option<&ArgumentHandle<'_, '_>>,
) -> Result<&'a ReferenceType, ExcelError> {
    let area_num = match area_arg {
        None => 1,
        Some(a) if is_skipped_arg(a) => 1,
        Some(a) => match a.value()?.into_literal() {
            LiteralValue::Number(n) => n as i64,
            LiteralValue::Int(i) => i,
            LiteralValue::Error(e) => return Err(e),
            _ => return Err(ExcelError::new(ExcelErrorKind::Value)),
        },
    };
    if area_num < 1 || area_num as usize > areas.len() {
        return Err(ExcelError::new(ExcelErrorKind::Ref));
    }
    Ok(&areas[area_num as usize - 1])
}

fn arg_byref_reference() -> Vec<ArgSchema> {
    vec![
        ArgSchema {
            kinds: smallvec::smallvec![ArgKind::Range],
            required: true,
            by_ref: true,
            shape: ShapeKind::Range,
            coercion: CoercionPolicy::None,
            max: None,
            repeating: None,
            default: None,
        },
        number_strict_scalar(),
        number_strict_scalar(),
        ArgSchema {
            // height optional
            kinds: smallvec::smallvec![ArgKind::Number],
            required: false,
            by_ref: false,
            shape: ShapeKind::Scalar,
            coercion: CoercionPolicy::NumberStrict,
            max: None,
            repeating: None,
            default: None,
        },
        ArgSchema {
            // width optional
            kinds: smallvec::smallvec![ArgKind::Number],
            required: false,
            by_ref: false,
            shape: ShapeKind::Scalar,
            coercion: CoercionPolicy::NumberStrict,
            max: None,
            repeating: None,
            default: None,
        },
    ]
}

/// Resolve a reference's concrete 1-based inclusive bounds as
/// `(sheet, start_row, start_col, end_row, end_col)`.
///
/// Fully bounded ranges use their declared bounds directly. Unbounded
/// whole-column/whole-row (or open-ended) ranges are clamped to the used
/// region via `ctx.resolve_range_view`, mirroring how MATCH/VLOOKUP resolve
/// the same references. An empty resolved view yields `#REF!`.
pub(crate) fn resolve_reference_bounds<'b>(
    ctx: &dyn FunctionContext<'b>,
    base: &ReferenceType,
) -> Result<(Option<String>, u32, u32, u32, u32), ExcelError> {
    match base {
        ReferenceType::Range {
            sheet,
            start_row,
            start_col,
            end_row,
            end_col,
            ..
        } => {
            if let (Some(sr), Some(sc), Some(er), Some(ec)) =
                (start_row, start_col, end_row, end_col)
            {
                return Ok((sheet.clone(), *sr, *sc, *er, *ec));
            }
            // Only how far the range reaches is taken from it here.
            let rv = ctx.resolve_range_view_unread(base, ctx.current_sheet())?;
            if rv.is_empty() {
                return Err(ExcelError::new(ExcelErrorKind::Ref));
            }
            // RangeView exposes absolute 0-based coordinates; ReferenceType is 1-based.
            Ok((
                sheet.clone(),
                rv.start_row() as u32 + 1,
                rv.start_col() as u32 + 1,
                rv.end_row() as u32 + 1,
                rv.end_col() as u32 + 1,
            ))
        }
        ReferenceType::Cell {
            sheet, row, col, ..
        } => Ok((sheet.clone(), *row, *col, *row, *col)),
        // A structured reference (`Sales[Qty]`, `Sales[#Data]`, `Sales[[Qty]:[Price]]`, a bare
        // `Sales`) addresses the grid cells its table covers: the engine's view carries the
        // table's own sheet and absolute bounds. A table the engine materialises (a source
        // table) has no grid address, so it is not a reference here.
        ReferenceType::Table(_) => {
            let rv = ctx.resolve_range_view(base, ctx.current_sheet())?;
            if rv.is_owned() || rv.is_empty() {
                return Err(ExcelError::new(ExcelErrorKind::Ref));
            }
            Ok((
                Some(rv.sheet_name().to_string()),
                rv.start_row() as u32 + 1,
                rv.start_col() as u32 + 1,
                rv.end_row() as u32 + 1,
                rv.end_col() as u32 + 1,
            ))
        }
        _ => Err(ExcelError::new(ExcelErrorKind::Ref)),
    }
}

#[derive(Debug)]
pub struct IndexFn;

/// Returns the value or reference at a 1-based row and column within an array or range.
///
/// `INDEX` can operate on both references and array literals. When the first argument is
/// a reference, this implementation resolves a referenced cell and materializes its value in
/// value context.
///
/// # Remarks
/// - Indexing is 1-based for both `row_num` and `column_num`.
/// - If `column_num` is omitted for a single-row or single-column input, `row_num` selects the
///   position along that 1D vector.
/// - For rectangular 2D inputs, omitted `column_num` defaults to the first column.
/// - A `row_num` or `column_num` of `0` selects the entire column or row respectively
///   (both `0` selects the whole range), matching Excel.
/// - Negative or out-of-bounds indexes return `#REF!`.
/// - Non-numeric index arguments return `#VALUE!`.
///
/// # Examples
/// ```yaml,sandbox
/// title: "Pick a value from a 2D table"
/// grid:
///   A1: "Item"
///   B1: "Price"
///   A2: "Pen"
///   B2: 2.5
///   A3: "Book"
///   B3: 8
/// formula: '=INDEX(A1:B3,3,2)'
/// expected: 8
/// ```
///
/// ```yaml,sandbox
/// title: "Index into a 1D vector"
/// grid:
///   A1: "Q1"
///   A2: "Q2"
///   A3: "Q3"
/// formula: '=INDEX(A1:A3,2)'
/// expected: "Q2"
/// ```
///
/// ```yaml,docs
/// related:
///   - MATCH
///   - XLOOKUP
///   - OFFSET
/// faq:
///   - q: "How does INDEX behave when column_num is omitted?"
///     a: "For single-row or single-column inputs, row_num selects the position along that vector; for 2D inputs, omitted column_num defaults to the first column."
///   - q: "Which errors indicate bad indexes?"
///     a: "Non-numeric index arguments return #VALUE!. A 0 row_num/column_num selects an entire column/row (Excel behavior); negative or out-of-bounds indexes return #REF!."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: INDEX
/// Type: IndexFn
/// Min args: 2
/// Max args: 3
/// Variadic: false
/// Signature: INDEX(arg1: any@range, arg2: number@scalar, arg3?: number@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg2{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberStrict,max=None,repeating=None,default=false}; arg3{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberStrict,max=None,repeating=None,default=false}
/// Caps: PURE, RETURNS_REFERENCE
/// [formualizer-docgen:schema:end]
impl Function for IndexFn {
    fn caps(&self) -> FnCaps {
        FnCaps::PURE | FnCaps::RETURNS_REFERENCE
    }
    fn name(&self) -> &'static str {
        "INDEX"
    }
    fn min_args(&self) -> usize {
        2
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use once_cell::sync::Lazy;
        static SCHEMA: Lazy<Vec<ArgSchema>> = Lazy::new(arg_byref_array);
        &SCHEMA
    }

    fn eval_reference<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Option<Result<ReferenceType, ExcelError>> {
        // args: array(by_ref), row, col (col optional for 1D), area_num (union references)
        if args.len() < 2 {
            return Some(Err(ExcelError::new(ExcelErrorKind::Value)));
        }
        // Return None for array literals so eval() handles them
        let areas = match args[0].as_reference_areas() {
            Ok(areas) => areas,
            Err(_) => return None,
        };
        // A parenthesised union `(A1:A5,C1:C5)` indexes into the area `area_num` selects.
        let base = match index_area(&areas, args.get(3)) {
            Ok(base) => base.clone(),
            Err(e) => return Some(Err(e)),
        };
        // A NAMED base resolves through its definition when it is a plain cell/range name;
        // literal/formula names fall back to eval()'s values path.
        let base = match base {
            ReferenceType::NamedRange(n) => match ctx.named_range_reference_definition(&n) {
                Some(r) => r,
                None => return None,
            },
            other => other,
        };
        // A skipped slot (`INDEX(rng,,2)` / `INDEX(rng,2,)`) is Excel's 0: the whole column / row.
        let position = if is_skipped_arg(&args[1]) {
            0
        } else {
            match args[1].value() {
                Ok(cv) => match cv.into_literal() {
                    LiteralValue::Number(n) => n as i64,
                    LiteralValue::Int(i) => i,
                    _ => return Some(Err(ExcelError::new(ExcelErrorKind::Value))),
                },
                Err(e) => return Some(Err(e)),
            }
        };
        let explicit_col = if args.len() >= 3 {
            Some(if is_skipped_arg(&args[2]) {
                0
            } else {
                match args[2].value() {
                    Ok(cv) => match cv.into_literal() {
                        LiteralValue::Number(n) => n as i64,
                        LiteralValue::Int(i) => i,
                        _ => return Some(Err(ExcelError::new(ExcelErrorKind::Value))),
                    },
                    Err(e) => return Some(Err(e)),
                }
            })
        } else {
            None
        };

        // Range/Cell/structured references. The entire row or column of an unbounded range
        // (`INDEX(A:C,0,2)`) is the used part of it.
        let (sheet, sr, sc, er, ec) = match resolve_reference_bounds(ctx, &base) {
            Ok(bounds) => bounds,
            // A table without a grid address indexes by value in eval(), and so does a range in
            // another workbook: its cells are the host's cached values, not cells of a sheet.
            Err(_) if matches!(base, ReferenceType::Table(_) | ReferenceType::External(_)) => {
                return None;
            }
            Err(e) => return Some(Err(e)),
        };

        // A cell below the data of `B:B` is still one of its cells.
        let (last_row, last_col) = match &base {
            ReferenceType::Range {
                end_row, end_col, ..
            } => (
                end_row.map_or(1_048_576, |_| er),
                end_col.map_or(16_384, |_| ec),
            ),
            _ => (er, ec),
        };

        let (row, col) = match explicit_col {
            Some(col) => (position, col),
            None if sr == last_row => {
                // Excel treats INDEX(single_row_range, n) as horizontal indexing.
                (1, position)
            }
            None => {
                // Excel treats INDEX(single_col_range, n) as vertical indexing and defaults
                // 2-D ranges to the first column when column_num is omitted.
                (position, 1)
            }
        };

        // 1-based indexing per Excel. A 0 means "the entire row" (column_num == 0)
        // or "the entire column" (row_num == 0); 0 for both yields the whole range.
        // Negative indices are #REF!.
        if row < 0 || col < 0 {
            return Some(Err(ExcelError::new(ExcelErrorKind::Ref)));
        }
        let range_ref = |sheet, sr, sc, er, ec| ReferenceType::Range {
            sheet,
            start_row: Some(sr),
            start_col: Some(sc),
            end_row: Some(er),
            end_col: Some(ec),
            start_row_abs: false,
            start_col_abs: false,
            end_row_abs: false,
            end_col_abs: false,
        };
        if col == 0 {
            if row == 0 {
                // INDEX(range, 0, 0) -> the entire range.
                return Some(Ok(range_ref(sheet, sr, sc, er, ec)));
            }
            // INDEX(range, r, 0) -> the entire row r (degenerates to a cell for a
            // single-column range).
            let r = sr + (row as u32) - 1;
            if r > last_row {
                return Some(Err(ExcelError::new(ExcelErrorKind::Ref)));
            }
            return Some(Ok(if sc == ec {
                ReferenceType::cell(sheet, r, sc)
            } else {
                range_ref(sheet, r, sc, r, ec)
            }));
        }
        if row == 0 {
            // INDEX(range, 0, c) -> the entire column c (degenerates to a cell for a
            // single-row range).
            let c = sc + (col as u32) - 1;
            if c > last_col {
                return Some(Err(ExcelError::new(ExcelErrorKind::Ref)));
            }
            return Some(Ok(if sr == er {
                ReferenceType::cell(sheet, sr, c)
            } else {
                range_ref(sheet, sr, c, er, c)
            }));
        }
        let r = sr + (row as u32) - 1;
        let c = sc + (col as u32) - 1;
        if r > last_row || c > last_col {
            return Some(Err(ExcelError::new(ExcelErrorKind::Ref)));
        }

        Some(Ok(ReferenceType::cell(sheet, r, c)))
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        // First try to handle as a reference
        if let Some(result) = self.eval_reference(args, ctx) {
            match result {
                Ok(r) => {
                    // Materialize to value
                    let current_sheet = ctx.current_sheet();
                    match ctx.resolve_range_view(&r, current_sheet) {
                        Ok(rv) => {
                            let (rows, cols) = rv.dims();
                            if rows == 1 && cols == 1 {
                                Ok(crate::traits::CalcValue::Scalar(
                                    rv.as_1x1().unwrap_or(LiteralValue::Empty),
                                ))
                            } else {
                                Ok(crate::traits::CalcValue::Range(rv))
                            }
                        }
                        Err(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
                    }
                }
                Err(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
            }
        } else {
            // Handle array literal
            if args.len() < 2 {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                    ExcelError::new(ExcelErrorKind::Value),
                )));
            }
            // An array constant is a single area: only area_num 1 (or omitted) is valid.
            if let Some(area_arg) = args.get(3)
                && !is_skipped_arg(area_arg)
            {
                let area_num = match area_arg.value()?.into_literal() {
                    LiteralValue::Number(n) => n as i64,
                    LiteralValue::Int(i) => i,
                    LiteralValue::Error(e) => return Err(e),
                    _ => return Err(ExcelError::new(ExcelErrorKind::Value)),
                };
                if area_num != 1 {
                    return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                        ExcelError::new(ExcelErrorKind::Ref),
                    )));
                }
            }
            let v = args[0].value()?.into_literal();
            let table: Vec<Vec<LiteralValue>> = match v {
                LiteralValue::Array(rows) => rows,
                other => vec![vec![other]],
            };
            // A skipped slot is 0, the whole column or row, as on the reference path.
            let index = match args[1].value()?.into_literal() {
                _ if is_skipped_arg(&args[1]) => 0,
                LiteralValue::Number(n) => n as i64,
                LiteralValue::Int(i) => i,
                _ => {
                    return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                        ExcelError::new(ExcelErrorKind::Value),
                    )));
                }
            };

            // Optional explicit column_num (third argument).
            let explicit_col = if args.len() >= 3 {
                Some(match args[2].value()?.into_literal() {
                    _ if is_skipped_arg(&args[2]) => 0,
                    LiteralValue::Number(n) => n as i64,
                    LiteralValue::Int(i) => i,
                    _ => {
                        return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                            ExcelError::new(ExcelErrorKind::Value),
                        )));
                    }
                })
            } else {
                None
            };

            let nrows = table.len();
            let ncols = table.iter().map(|r| r.len()).max().unwrap_or(0);
            let single_row = nrows == 1;

            // Map (index, optional column) to (row, col) exactly like eval_reference:
            // for a single-row input the lone index selects the column, otherwise it
            // selects the row and the column defaults to 1.
            let (row, col) = match explicit_col {
                Some(c) => (index, c),
                None if single_row => (1, index),
                None => (index, 1),
            };

            // Negative indices are #REF!. A 0 selects the entire row (column_num == 0)
            // or entire column (row_num == 0); 0 for both yields the whole array.
            // This mirrors the reference path so the two don't drift apart.
            let ref_err = || {
                crate::traits::CalcValue::Scalar(LiteralValue::Error(ExcelError::new(
                    ExcelErrorKind::Ref,
                )))
            };
            if row < 0 || col < 0 {
                return Ok(ref_err());
            }

            // Wrap a multi-cell array result in a RangeView so aggregations
            // (SUM, etc.) iterate it, matching how the reference path returns
            // CalcValue::Range. A literal LiteralValue::Array would otherwise be
            // strict-coerced as a single scalar by numeric callers.
            let as_range = |rows: Vec<Vec<LiteralValue>>| {
                crate::traits::CalcValue::Range(
                    crate::engine::range_view::RangeView::from_owned_rows(rows, ctx.date_system()),
                )
            };

            if col == 0 {
                if row == 0 {
                    // INDEX(array, 0, 0) -> the whole array.
                    return Ok(as_range(table));
                }
                // INDEX(array, r, 0) -> the entire row r (scalar for a single-column array).
                if row as usize > nrows {
                    return Ok(ref_err());
                }
                let r = &table[row as usize - 1];
                if ncols == 1 {
                    return Ok(crate::traits::CalcValue::Scalar(
                        r.first().cloned().unwrap_or(LiteralValue::Empty),
                    ));
                }
                return Ok(as_range(vec![r.clone()]));
            }
            if row == 0 {
                // INDEX(array, 0, c) -> the entire column c (scalar for a single-row array).
                if col as usize > ncols {
                    return Ok(ref_err());
                }
                let cidx = col as usize - 1;
                if single_row {
                    return Ok(crate::traits::CalcValue::Scalar(
                        table[0].get(cidx).cloned().unwrap_or(LiteralValue::Empty),
                    ));
                }
                let column: Vec<Vec<LiteralValue>> = table
                    .iter()
                    .map(|r| vec![r.get(cidx).cloned().unwrap_or(LiteralValue::Empty)])
                    .collect();
                return Ok(as_range(column));
            }

            // 1-based positive indexing.
            if row as usize > nrows || col as usize > ncols {
                return Ok(ref_err());
            }
            let val = table
                .get(row as usize - 1)
                .and_then(|r| r.get(col as usize - 1))
                .cloned()
                .unwrap_or_else(|| LiteralValue::Error(ExcelError::new(ExcelErrorKind::Ref)));
            Ok(crate::traits::CalcValue::Scalar(val))
        }
    }
}

#[derive(Debug)]
pub struct OffsetFn;

/// Returns a reference shifted from a starting reference by rows and columns.
///
/// `OFFSET` is volatile and returns a reference that can point to a single cell or a resized
/// range, depending on the optional `height` and `width` arguments.
///
/// # Remarks
/// - `rows` and `cols` shift from the top-left of `reference`.
/// - If omitted, `height` and `width` default to the original reference size.
/// - Non-positive target coordinates or a zero height/width return `#REF!`; a negative height or
///   width extends the result up or left from the shifted cell, as in Excel.
/// - Non-numeric offset/size inputs return `#VALUE!`.
/// - In value context, a 1x1 result returns a scalar; larger results spill as an array.
///
/// # Examples
/// ```yaml,sandbox
/// title: "Move one row down and one column right"
/// grid:
///   A1: 10
///   B2: 42
/// formula: '=OFFSET(A1,1,1)'
/// expected: 42
/// ```
///
/// ```yaml,sandbox
/// title: "Offset and resize a range"
/// grid:
///   A1: 1
///   A2: 2
///   A3: 3
///   B1: 4
///   B2: 5
///   B3: 6
/// formula: '=SUM(OFFSET(A1,1,0,2,2))'
/// expected: 16
/// ```
///
/// ```yaml,docs
/// related:
///   - INDEX
///   - INDIRECT
///   - ADDRESS
/// faq:
///   - q: "What defaults are used when height and width are omitted?"
///     a: "OFFSET keeps the source reference size, then applies the row/column shift to that same-sized block."
///   - q: "When does OFFSET return #REF!?"
///     a: "It returns #REF! if the result reaches row/column <= 0 or if the requested height/width is zero; a negative height/width extends up/left."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: OFFSET
/// Type: OffsetFn
/// Min args: 3
/// Max args: 5
/// Variadic: false
/// Signature: OFFSET(arg1: range@range, arg2: number@scalar, arg3: number@scalar, arg4?: number@scalar, arg5?: number@scalar)
/// Arg schema: arg1{kinds=range,required=true,shape=range,by_ref=true,coercion=None,max=None,repeating=None,default=false}; arg2{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberStrict,max=None,repeating=None,default=false}; arg3{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberStrict,max=None,repeating=None,default=false}; arg4{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberStrict,max=None,repeating=None,default=false}; arg5{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberStrict,max=None,repeating=None,default=false}
/// Caps: PURE, VOLATILE, RETURNS_REFERENCE, DYNAMIC_DEPENDENCY
/// [formualizer-docgen:schema:end]
/// A SKIPPED argument slot (`OFFSET(ref,,,,2)` — Excel keeps the commas): the parser represents
/// it as a bare empty-text literal. Detected at the AST level because the schema's number
/// coercion would otherwise reject it before the function can apply Excel's defaults (rows/cols
/// → 0, height/width → the base reference's dimensions).
fn is_skipped_arg(arg: &ArgumentHandle) -> bool {
    arg.is_skipped()
}

impl Function for OffsetFn {
    fn caps(&self) -> FnCaps {
        // OFFSET is volatile in Excel semantics and has runtime-dynamic dependencies.
        FnCaps::PURE | FnCaps::RETURNS_REFERENCE | FnCaps::VOLATILE | FnCaps::DYNAMIC_DEPENDENCY
    }
    fn name(&self) -> &'static str {
        "OFFSET"
    }
    fn min_args(&self) -> usize {
        3
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use once_cell::sync::Lazy;
        static SCHEMA: Lazy<Vec<ArgSchema>> = Lazy::new(arg_byref_reference);
        &SCHEMA
    }

    fn eval_reference<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Option<Result<ReferenceType, ExcelError>> {
        if args.len() < 3 {
            return Some(Err(ExcelError::new(ExcelErrorKind::Value)));
        }
        let base = match args[0].as_reference_or_eval() {
            Ok(r) => r,
            Err(e) => return Some(Err(e)),
        };
        // A NAMED base resolves through its definition (plain cell/range names only).
        let base = match base {
            ReferenceType::NamedRange(n) => match ctx.named_range_reference_definition(&n) {
                Some(r) => r,
                None => return Some(Err(ExcelError::new(ExcelErrorKind::Ref))),
            },
            other => other,
        };
        // A SKIPPED argument (`OFFSET(ref,,,,2)` — Excel keeps the commas) evaluates to Empty:
        // rows/cols default to 0, height/width fall through to the base reference's dimensions.
        let scalar_or = |arg: &ArgumentHandle, default: i64| -> Result<i64, ExcelError> {
            if is_skipped_arg(arg) {
                return Ok(default);
            }
            match arg.value() {
                Ok(cv) => match cv.into_literal() {
                    LiteralValue::Number(n) => Ok(n as i64),
                    LiteralValue::Int(i) => Ok(i),
                    _ => Err(ExcelError::new(ExcelErrorKind::Value)),
                },
                Err(e) => Err(e),
            }
        };
        let dr = match scalar_or(&args[1], 0) {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        let dc = match scalar_or(&args[2], 0) {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };

        // Unbounded ranges (e.g. B:B, 2:2) are clamped to the used region
        // instead of erroring.
        let (sheet, sr, sc, er, ec) = match resolve_reference_bounds(ctx, &base) {
            Ok(bounds) => bounds,
            Err(e) => return Some(Err(e)),
        };

        let nsr = (sr as i64) + dr;
        let nsc = (sc as i64) + dc;
        let height = if args.len() >= 4 {
            match scalar_or(&args[3], (er as i64) - (sr as i64) + 1) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            }
        } else {
            (er as i64) - (sr as i64) + 1
        };
        let width = if args.len() >= 5 {
            match scalar_or(&args[4], (ec as i64) - (sc as i64) + 1) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            }
        } else {
            (ec as i64) - (sc as i64) + 1
        };

        // Excel: a zero height / width is #REF!; a negative one extends the range up / left
        // from the shifted cell (`OFFSET(B1,0,0,1,-2)` is A1:B1).
        if height == 0 || width == 0 {
            return Some(Err(ExcelError::new(ExcelErrorKind::Ref)));
        }
        let other_r = nsr + if height > 0 { height - 1 } else { height + 1 };
        let other_c = nsc + if width > 0 { width - 1 } else { width + 1 };
        let (top, bottom) = (nsr.min(other_r), nsr.max(other_r));
        let (left, right) = (nsc.min(other_c), nsc.max(other_c));
        if top <= 0 || left <= 0 {
            return Some(Err(ExcelError::new(ExcelErrorKind::Ref)));
        }

        if top == bottom && left == right {
            Some(Ok(ReferenceType::cell(sheet, top as u32, left as u32)))
        } else {
            Some(Ok(ReferenceType::range(
                sheet,
                Some(top as u32),
                Some(left as u32),
                Some(bottom as u32),
                Some(right as u32),
            )))
        }
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if let Some(Ok(r)) = self.eval_reference(args, ctx) {
            let current_sheet = ctx.current_sheet();
            match ctx.resolve_range_view(&r, current_sheet) {
                Ok(rv) => {
                    let (rows, cols) = rv.dims();
                    if rows == 1 && cols == 1 {
                        Ok(crate::traits::CalcValue::Scalar(
                            rv.as_1x1().unwrap_or(LiteralValue::Empty),
                        ))
                    } else {
                        Ok(crate::traits::CalcValue::Range(rv))
                    }
                }
                Err(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
            }
        } else {
            Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new(ExcelErrorKind::Ref),
            )))
        }
    }
}

fn arg_indirect() -> Vec<ArgSchema> {
    vec![
        ArgSchema {
            kinds: smallvec::smallvec![ArgKind::Text],
            required: true,
            by_ref: false,
            shape: ShapeKind::Scalar,
            coercion: CoercionPolicy::None,
            max: None,
            repeating: None,
            default: None,
        },
        ArgSchema {
            kinds: smallvec::smallvec![ArgKind::Logical, ArgKind::Number],
            required: false,
            by_ref: false,
            shape: ShapeKind::Scalar,
            coercion: CoercionPolicy::Logical,
            max: None,
            repeating: None,
            default: Some(LiteralValue::Boolean(true)),
        },
    ]
}

/// One `R…C…` operand of an R1C1 reference: `R2C1`, `R[1]C[-1]`, `RC`, `R2` (whole row),
/// `C3` (whole column). Relative offsets need the evaluating cell (1-based `current`).
fn parse_r1c1_part(
    part: &str,
    current: Option<(u32, u32)>,
) -> Result<(Option<u32>, Option<u32>), ExcelError> {
    // Reads `<n>` or `[<n>]` after an axis letter; `None` with nothing consumed is the bare
    // axis letter (= the current row/column).
    fn axis(rest: &str, current: Option<u32>) -> Result<(Option<u32>, &str), ExcelError> {
        let bad = || ExcelError::new(ExcelErrorKind::Ref);
        if let Some(inner) = rest.strip_prefix('[') {
            let close = inner.find(']').ok_or_else(bad)?;
            let offset: i64 = inner[..close].trim().parse().map_err(|_| bad())?;
            let base = current.ok_or_else(bad)? as i64;
            let index = base + offset;
            if index < 1 {
                return Err(bad());
            }
            return Ok((Some(index as u32), &inner[close + 1..]));
        }
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 {
            return Ok((Some(current.ok_or_else(bad)?), rest));
        }
        let index: u32 = rest[..digits].parse().map_err(|_| bad())?;
        if index < 1 {
            return Err(bad());
        }
        Ok((Some(index), &rest[digits..]))
    }

    let bad = || ExcelError::new(ExcelErrorKind::Ref);
    let part = part.trim();
    let mut rest = part;
    let mut row = None;
    let mut col = None;
    if let Some(after) = rest.strip_prefix(['R', 'r']) {
        let (r, tail) = axis(after, current.map(|c| c.0))?;
        row = r;
        rest = tail;
    }
    if let Some(after) = rest.strip_prefix(['C', 'c']) {
        let (c, tail) = axis(after, current.map(|c| c.1))?;
        col = c;
        rest = tail;
    }
    if !rest.is_empty() || (row.is_none() && col.is_none()) {
        return Err(bad());
    }
    Ok((row, col))
}

/// Parse R1C1 reference text for `INDIRECT(text, FALSE)`. `None` when the text is not R1C1 at
/// all (a defined name or table), `Some(Err(#REF!))` for malformed R1C1 or a relative part
/// without an evaluating cell.
fn parse_r1c1_reference(
    text: &str,
    current_cell: Option<crate::reference::CellRef>,
) -> Option<Result<ReferenceType, ExcelError>> {
    let text = text.trim();
    // Sheet qualifier: `Sheet2!…` or `'My Sheet'!…` (a quoted title may itself contain `!`).
    let (sheet, body) = if let Some(quoted) = text.strip_prefix('\'') {
        let mut close = None;
        let bytes = quoted.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                close = Some(i);
                break;
            }
            i += 1;
        }
        let close = close?;
        let body = quoted[close + 1..].strip_prefix('!')?;
        (Some(quoted[..close].replace("''", "'")), body)
    } else if let Some((sheet, body)) = text.rsplit_once('!') {
        (Some(sheet.to_string()), body)
    } else {
        (None, text)
    };
    // R1C1 operands start with an axis letter followed by a digit, `[` , `C`/`c`, `:` or the
    // end; anything else (`Data`, `Rate`, `Table1[Col]`) is a name, not R1C1.
    let looks_r1c1 = |part: &str| {
        let mut chars = part.chars();
        matches!(chars.next(), Some('R' | 'r' | 'C' | 'c'))
            && chars
                .next()
                .is_none_or(|c| c.is_ascii_digit() || matches!(c, '[' | 'C' | 'c'))
    };
    let (first, second) = match body.split_once(':') {
        Some((a, b)) => (a.trim(), Some(b.trim())),
        None => (body.trim(), None),
    };
    if !looks_r1c1(first) || second.is_some_and(|s| !looks_r1c1(s)) {
        return None;
    }
    let current = current_cell.map(|c| (c.coord.row() + 1, c.coord.col() + 1));
    let build = || -> Result<ReferenceType, ExcelError> {
        let (r1, c1) = parse_r1c1_part(first, current)?;
        let (r2, c2) = match second {
            Some(part) => parse_r1c1_part(part, current)?,
            None => (r1, c1),
        };
        if let (Some(r1), Some(c1), Some(r2), Some(c2)) = (r1, c1, r2, c2)
            && r1 == r2
            && c1 == c2
        {
            return Ok(ReferenceType::Cell {
                sheet: sheet.clone(),
                row: r1,
                col: c1,
                row_abs: true,
                col_abs: true,
            });
        }
        // A whole-row/column operand (`R2`, `C3`) leaves the other axis open on BOTH ends;
        // mixing an open and a bounded operand (`R2:R3C1`) is not a rectangle.
        if r1.is_some() != r2.is_some() || c1.is_some() != c2.is_some() {
            return Err(ExcelError::new(ExcelErrorKind::Ref));
        }
        let order = |a: Option<u32>, b: Option<u32>| match (a, b) {
            (Some(a), Some(b)) => (Some(a.min(b)), Some(a.max(b))),
            _ => (None, None),
        };
        let (start_row, end_row) = order(r1, r2);
        let (start_col, end_col) = order(c1, c2);
        Ok(ReferenceType::Range {
            sheet: sheet.clone(),
            start_row,
            start_col,
            end_row,
            end_col,
            start_row_abs: true,
            start_col_abs: true,
            end_row_abs: true,
            end_col_abs: true,
        })
    };
    Some(build())
}

#[derive(Debug)]
pub struct IndirectFn;

/// Converts text into a reference and returns the referenced value or range.
///
/// `INDIRECT` lets formulas build references dynamically from strings such as `"A1"` or
/// `"Sheet2!B3:C5"`.
///
/// # Remarks
/// - `a1_style` defaults to `TRUE` (A1 style parsing).
/// - `a1_style=FALSE` parses R1C1 text: `R2C1` is absolute, `R[1]C[-1]` is relative to the
///   evaluating cell, `R2` / `C3` are a whole row / column, and `Sheet2!R1C1:R3C2` is a range.
/// - Invalid or unresolved references return `#REF!`.
/// - The function is volatile because target references can change without direct dependency links.
///
/// # Examples
/// ```yaml,sandbox
/// title: "Resolve a direct cell reference"
/// grid:
///   A1: 99
/// formula: '=INDIRECT("A1")'
/// expected: 99
/// ```
///
/// ```yaml,sandbox
/// title: "Resolve a range and aggregate it"
/// grid:
///   A1: 5
///   A2: 7
///   A3: 9
/// formula: '=SUM(INDIRECT("A1:A3"))'
/// expected: 21
/// ```
///
/// ```yaml,docs
/// related:
///   - ADDRESS
///   - INDEX
///   - OFFSET
/// faq:
///   - q: "What happens if a1_style is FALSE?"
///     a: "R1C1 parsing is not implemented here yet, so INDIRECT(...,FALSE) returns #N/IMPL!."
///   - q: "How are bad reference strings reported?"
///     a: "If the text cannot be parsed or resolved to a valid reference, INDIRECT returns #REF!."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: INDIRECT
/// Type: IndirectFn
/// Min args: 1
/// Max args: 2
/// Variadic: false
/// Signature: INDIRECT(arg1: text@scalar, arg2?: logical|number@scalar)
/// Arg schema: arg1{kinds=text,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg2{kinds=logical|number,required=false,shape=scalar,by_ref=false,coercion=Logical,max=None,repeating=None,default=true}
/// Caps: PURE, VOLATILE, RETURNS_REFERENCE, DYNAMIC_DEPENDENCY
/// [formualizer-docgen:schema:end]
impl Function for IndirectFn {
    fn caps(&self) -> FnCaps {
        FnCaps::PURE | FnCaps::RETURNS_REFERENCE | FnCaps::VOLATILE | FnCaps::DYNAMIC_DEPENDENCY
    }
    fn name(&self) -> &'static str {
        "INDIRECT"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use once_cell::sync::Lazy;
        static SCHEMA: Lazy<Vec<ArgSchema>> = Lazy::new(arg_indirect);
        &SCHEMA
    }

    fn eval_reference<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Option<Result<ReferenceType, ExcelError>> {
        if args.is_empty() {
            return Some(Err(ExcelError::new(ExcelErrorKind::Value)));
        }

        let ref_text = match args[0].value() {
            Ok(cv) => match cv.into_literal() {
                LiteralValue::Text(s) => s.to_string(),
                _ => return Some(Err(ExcelError::new(ExcelErrorKind::Value))),
            },
            Err(e) => return Some(Err(e)),
        };

        let a1_style = if args.len() >= 2 {
            match args[1].value() {
                Ok(cv) => match cv.into_literal() {
                    LiteralValue::Boolean(b) => b,
                    LiteralValue::Int(i) => i != 0,
                    LiteralValue::Number(n) => n != 0.0,
                    _ => return Some(Err(ExcelError::new(ExcelErrorKind::Value))),
                },
                Err(e) => return Some(Err(e)),
            }
        } else {
            true
        };

        if !a1_style {
            // R1C1 text (`R2C1`, `R[1]C[-1]`, `Sheet2!R1C1:R3C2`, `R2`, `C3`) — relative parts
            // are offsets from the evaluating cell. The flag does not apply to defined names or
            // tables (they are neither A1 nor R1C1 syntax): Excel resolves
            // `INDIRECT(name, FALSE)` exactly like `INDIRECT(name)`.
            if let Some(reference) = parse_r1c1_reference(&ref_text, ctx.current_cell()) {
                return Some(reference);
            }
            return match formualizer_parse::parser::ReferenceType::from_string(&ref_text) {
                Ok(ReferenceType::NamedRange(name)) => Some(Ok(ReferenceType::NamedRange(name))),
                Ok(ReferenceType::Table(tref)) => Some(Ok(ReferenceType::Table(tref))),
                _ => Some(Err(ExcelError::new(ExcelErrorKind::Ref))),
            };
        }

        let parsed = formualizer_parse::parser::ReferenceType::parse_sheet_ref(&ref_text);

        match parsed {
            Ok(formualizer_common::SheetRef::Cell(cell)) => {
                let sheet = match cell.sheet {
                    formualizer_common::SheetLocator::Current => None,
                    formualizer_common::SheetLocator::Name(name) => Some(name.to_string()),
                    formualizer_common::SheetLocator::Id(_) => None,
                };
                Some(Ok(ReferenceType::Cell {
                    sheet,
                    row: cell.coord.row() + 1,
                    col: cell.coord.col() + 1,
                    row_abs: cell.coord.row_abs(),
                    col_abs: cell.coord.col_abs(),
                }))
            }
            Ok(formualizer_common::SheetRef::Range(range)) => {
                let sheet = match range.sheet {
                    formualizer_common::SheetLocator::Current => None,
                    formualizer_common::SheetLocator::Name(name) => Some(name.to_string()),
                    formualizer_common::SheetLocator::Id(_) => None,
                };
                Some(Ok(ReferenceType::Range {
                    sheet,
                    start_row: range.start_row.map(|b| b.index + 1),
                    start_col: range.start_col.map(|b| b.index + 1),
                    end_row: range.end_row.map(|b| b.index + 1),
                    end_col: range.end_col.map(|b| b.index + 1),
                    start_row_abs: range.start_row.map(|b| b.abs).unwrap_or(false),
                    start_col_abs: range.start_col.map(|b| b.abs).unwrap_or(false),
                    end_row_abs: range.end_row.map(|b| b.abs).unwrap_or(false),
                    end_col_abs: range.end_col.map(|b| b.abs).unwrap_or(false),
                }))
            }
            Err(_) => match formualizer_parse::parser::ReferenceType::from_string(&ref_text) {
                Ok(ReferenceType::NamedRange(name)) => Some(Ok(ReferenceType::NamedRange(name))),
                Ok(ReferenceType::Table(tref)) => Some(Ok(ReferenceType::Table(tref))),
                _ => Some(Err(ExcelError::new(ExcelErrorKind::Ref))),
            },
        }
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        match self.eval_reference(args, ctx) {
            // A named CONSTANT is not a reference: `INDIRECT("MyRate")` is `#REF!` in Excel even
            // though `=MyRate` evaluates.
            Some(Ok(ReferenceType::NamedRange(name))) if ctx.named_range_is_constant(&name) => {
                Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                    ExcelError::new(ExcelErrorKind::Ref)
                        .with_message(format!("{name} is a named constant, not a reference")),
                )))
            }
            Some(Ok(r)) => {
                let current_sheet = ctx.current_sheet();
                match ctx.resolve_range_view(&r, current_sheet) {
                    Ok(rv) => {
                        let (rows, cols) = rv.dims();
                        if rows == 1 && cols == 1 {
                            Ok(crate::traits::CalcValue::Scalar(
                                rv.as_1x1().unwrap_or(LiteralValue::Empty),
                            ))
                        } else {
                            Ok(crate::traits::CalcValue::Range(rv))
                        }
                    }
                    Err(e) => {
                        let mapped = if e.kind == ExcelErrorKind::Name {
                            ExcelError::new(ExcelErrorKind::Ref)
                        } else {
                            e
                        };
                        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                            mapped,
                        )))
                    }
                }
            }
            Some(Err(e)) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
            None => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new(ExcelErrorKind::Ref),
            ))),
        }
    }
}

/// The cell Excel's implicit intersection of a bounded range with the formula cell selects
/// (all coordinates 1-based). A column vector — a 1×1 range included — picks the formula's row, a
/// row vector the formula's column, a block needs the formula cell inside it; no intersection is
/// `#VALUE!`. `A10:A1` is legal syntax and reads as `A1:A10`. Shared by the `@` operator and its
/// persisted function form `SINGLE` so the two spellings cannot drift.
pub(crate) fn implicit_intersection_cell(
    cur_row: u32,
    cur_col: u32,
    start_row: u32,
    start_col: u32,
    end_row: u32,
    end_col: u32,
) -> Result<(u32, u32), ExcelError> {
    let (sr, er) = (start_row.min(end_row), start_row.max(end_row));
    let (sc, ec) = (start_col.min(end_col), start_col.max(end_col));
    let in_rows = (sr..=er).contains(&cur_row);
    let in_cols = (sc..=ec).contains(&cur_col);
    if sc == ec {
        if in_rows {
            Ok((cur_row, sc))
        } else {
            Err(ExcelError::new(ExcelErrorKind::Value))
        }
    } else if sr == er {
        if in_cols {
            Ok((sr, cur_col))
        } else {
            Err(ExcelError::new(ExcelErrorKind::Value))
        }
    } else if in_rows && in_cols {
        Ok((cur_row, cur_col))
    } else {
        Err(ExcelError::new(ExcelErrorKind::Value))
    }
}

/// A cell's `(sheet, row, column)`, 1-based; no sheet is the formula's own.
type CellOnSheet<'r> = (Option<&'r str>, u32, u32);

/// [`implicit_intersection_cell`] of a reference, an open side (`A:A`, `A2:A`, `1:1`) running to
/// the edge of the grid. `None` for a reference that is not one rectangle of cells.
pub(crate) fn implicit_intersection_pick(
    reference: &ReferenceType,
    (cur_row, cur_col): (u32, u32),
) -> Option<Result<CellOnSheet<'_>, ExcelError>> {
    const LAST_ROW: u32 = 1_048_576;
    const LAST_COL: u32 = 16_384;
    match reference {
        ReferenceType::Cell {
            sheet, row, col, ..
        } => Some(Ok((sheet.as_deref(), *row, *col))),
        ReferenceType::Range {
            sheet,
            start_row,
            start_col,
            end_row,
            end_col,
            ..
        } => Some(
            implicit_intersection_cell(
                cur_row,
                cur_col,
                start_row.unwrap_or(1),
                start_col.unwrap_or(1),
                end_row.unwrap_or(LAST_ROW),
                end_col.unwrap_or(LAST_COL),
            )
            .map(|(row, col)| (sheet.as_deref(), row, col)),
        ),
        _ => None,
    }
}

#[derive(Debug)]
pub struct SingleFn;

/// The function form of the implicit-intersection operator `@`: reduces a reference or array to
/// the one cell the formula cell "sees".
///
/// Excel 365 persists `=@A1:A10` as `_xlfn.SINGLE(A1:A10)` in the sheet XML and reads it back as
/// `@`, so a workbook can carry either spelling and both must evaluate identically. A cell
/// reference is returned as is, a column vector picks the formula's row, a row vector the
/// formula's column, a 2-D range needs the formula cell inside it, and anything the formula cell
/// does not intersect is `#VALUE!`. An array — a literal or a spilling function's result — yields
/// its top-left element; a scalar passes through unchanged.
///
/// # Remarks
/// - A reference stays a reference: `ROW(SINGLE(A1:A10))` is the intersected row, like
///   `ROW(@A1:A10)`.
/// - A multi-area union `(A1:A5,C1:C5)` has no single cell to intersect with → `#VALUE!`.
/// - Whole-column / whole-row references (`A:A`, `1:1`) intersect through the materialised
///   range view, the same path the `@` operator takes for them.
///
/// # Examples
/// ```yaml,sandbox
/// title: "Top-left of an array constant"
/// formula: '=SINGLE({1,2;3,4})'
/// expected: 1
/// ```
///
/// ```yaml,sandbox
/// title: "A scalar passes through"
/// formula: '=SINGLE(7)*2'
/// expected: 14
/// ```
///
/// ```yaml,docs
/// related:
///   - INDEX
///   - OFFSET
/// faq:
///   - q: "Why does a saved workbook contain SINGLE when I typed @?"
///     a: "SINGLE is the file spelling of the @ operator; Excel writes _xlfn.SINGLE(range) for =@range and shows it as @ again on load."
///   - q: "When does SINGLE return #VALUE!?"
///     a: "When the formula cell's row (for a column vector), column (for a row vector) or both (for a block) fall outside the range, or when the argument is a multi-area union."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: SINGLE
/// Type: SingleFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: SINGLE(arg1: any@range)
/// Arg schema: arg1{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, RETURNS_REFERENCE
/// [formualizer-docgen:schema:end]
impl Function for SingleFn {
    fn caps(&self) -> FnCaps {
        FnCaps::PURE | FnCaps::RETURNS_REFERENCE
    }
    fn name(&self) -> &'static str {
        "SINGLE"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use once_cell::sync::Lazy;
        // References and arrays alike; the value path handles scalars too.
        static SCHEMA: Lazy<Vec<ArgSchema>> = Lazy::new(|| {
            vec![ArgSchema {
                kinds: smallvec::smallvec![ArgKind::Any],
                required: true,
                by_ref: false,
                shape: ShapeKind::Range,
                coercion: CoercionPolicy::None,
                max: None,
                repeating: None,
                default: None,
            }]
        });
        &SCHEMA
    }

    fn eval_reference<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Option<Result<ReferenceType, ExcelError>> {
        if args.len() != 1 {
            return Some(Err(ExcelError::new(ExcelErrorKind::Value)));
        }
        // Not a reference (array literal, scalar, value-returning function): `eval` handles it.
        let areas = match args[0].as_reference_areas() {
            Ok(areas) => areas,
            Err(_) => return None,
        };
        let [base] = areas.as_slice() else {
            return Some(Err(ExcelError::new(ExcelErrorKind::Value)));
        };
        // A NAMED base resolves through its definition when it is a plain cell/range name;
        // literal/formula names fall back to eval()'s values path.
        let base = match base {
            ReferenceType::NamedRange(n) => ctx.named_range_reference_definition(n)?,
            other => other.clone(),
        };
        // Outside any cell (a name evaluated on its own) the `@` operator intersects with A1.
        let current = ctx.current_cell().map_or((1, 1), |cell| {
            (
                cell.coord.row().saturating_add(1),
                cell.coord.col().saturating_add(1),
            )
        });
        // A cell keeps its spelling; tables and 3-D spans intersect the materialised range view.
        if matches!(base, ReferenceType::Cell { .. }) {
            return Some(Ok(base));
        }
        implicit_intersection_pick(&base, current).map(|pick| {
            pick.map(|(sheet, row, col)| ReferenceType::cell(sheet.map(str::to_string), row, col))
        })
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if let Some(result) = self.eval_reference(args, ctx) {
            // Materialise the intersected cell.
            let value = match result {
                Ok(reference) => match ctx.resolve_range_view(&reference, ctx.current_sheet()) {
                    Ok(rv) => rv.as_1x1().unwrap_or(LiteralValue::Empty),
                    Err(e) => LiteralValue::Error(e),
                },
                Err(e) => LiteralValue::Error(e),
            };
            return Ok(crate::traits::CalcValue::Scalar(value));
        }
        let value = match args[0].value()? {
            crate::traits::CalcValue::Scalar(LiteralValue::Array(rows)) => rows
                .into_iter()
                .next()
                .and_then(|row| row.into_iter().next())
                .unwrap_or_else(|| LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value))),
            crate::traits::CalcValue::Scalar(v) => v,
            crate::traits::CalcValue::Range(rv) => {
                crate::builtins::info::implicit_intersect(&rv, ctx.current_cell())
            }
            crate::traits::CalcValue::Callable(_) => LiteralValue::Error(
                ExcelError::new(ExcelErrorKind::Calc).with_message("LAMBDA value must be invoked"),
            ),
        };
        Ok(crate::traits::CalcValue::Scalar(value))
    }
}

pub fn register_builtins() {
    crate::function_registry::register_builtin(std::sync::Arc::new(IndexFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(OffsetFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(IndirectFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(SingleFn));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::lookup::MatchFn;
    use crate::test_workbook::TestWorkbook;
    use crate::traits::ArgumentHandle;
    use formualizer_common::error::{ExcelError, ExcelErrorKind};
    use formualizer_parse::parser::{ASTNode, ASTNodeType, Parser};

    fn interp(wb: &TestWorkbook) -> crate::interpreter::Interpreter<'_> {
        wb.interpreter()
    }

    fn evaluate_formula(formula: &str, wb: &TestWorkbook) -> Result<LiteralValue, ExcelError> {
        let mut parser = Parser::new(formula).unwrap();
        let ast = parser
            .parse()
            .map_err(|e| ExcelError::new(ExcelErrorKind::Error).with_message(e.message.clone()))?;
        Ok(interp(wb).evaluate_ast(&ast)?.into_literal())
    }

    #[test]
    fn index_returns_reference_and_materializes_in_value_context() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "B2", LiteralValue::Int(42))
            .with_function(std::sync::Arc::new(IndexFn));
        let ctx = interp(&wb);

        // Build INDEX(A1:C3,2,2) expecting B2
        let array_ref = ASTNode::new(
            ASTNodeType::Reference {
                original: "A1:C3".into(),
                reference: ReferenceType::Range {
                    sheet: None,
                    start_row: Some(1),
                    start_col: Some(1),
                    end_row: Some(3),
                    end_col: Some(3),
                    start_row_abs: false,
                    start_col_abs: false,
                    end_row_abs: false,
                    end_col_abs: false,
                },
            },
            None,
        );
        let row = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(2)), None);
        let col = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(2)), None);
        let call = ASTNode::new(
            ASTNodeType::Function {
                name: "INDEX".into(),
                args: vec![array_ref.clone(), row.clone(), col.clone()],
            },
            None,
        );

        // Reference context
        let r = ctx.evaluate_ast_as_reference(&call).expect("ref ok");
        match r {
            ReferenceType::Cell { row, col, .. } => {
                assert_eq!((row, col), (2, 2));
            }
            _ => panic!(),
        }

        // Value context (scalar materialization)
        let args = vec![
            ArgumentHandle::new(&array_ref, &ctx),
            ArgumentHandle::new(&row, &ctx),
            ArgumentHandle::new(&col, &ctx),
        ];
        let f = ctx.context.get_function("", "INDEX").unwrap();
        let v = f
            .dispatch(&args, &ctx.function_context(None))
            .unwrap()
            .into_literal();
        assert_eq!(v, LiteralValue::Number(42.0));
    }

    #[test]
    fn index_single_row_reference_uses_omitted_col_as_horizontal_position() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "B1", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "C1", LiteralValue::Int(30))
            .with_function(std::sync::Arc::new(IndexFn));
        let ctx = interp(&wb);

        let array_ref = ASTNode::new(
            ASTNodeType::Reference {
                original: "A1:C1".into(),
                reference: ReferenceType::Range {
                    sheet: None,
                    start_row: Some(1),
                    start_col: Some(1),
                    end_row: Some(1),
                    end_col: Some(3),
                    start_row_abs: false,
                    start_col_abs: false,
                    end_row_abs: false,
                    end_col_abs: false,
                },
            },
            None,
        );
        let index = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(2)), None);
        let call = ASTNode::new(
            ASTNodeType::Function {
                name: "INDEX".into(),
                args: vec![array_ref.clone(), index.clone()],
            },
            None,
        );

        let r = ctx.evaluate_ast_as_reference(&call).expect("ref ok");
        match r {
            ReferenceType::Cell { row, col, .. } => assert_eq!((row, col), (1, 2)),
            _ => panic!(),
        }

        let args = vec![
            ArgumentHandle::new(&array_ref, &ctx),
            ArgumentHandle::new(&index, &ctx),
        ];
        let f = ctx.context.get_function("", "INDEX").unwrap();
        let v = f
            .dispatch(&args, &ctx.function_context(None))
            .unwrap()
            .into_literal();
        assert_eq!(v, LiteralValue::Number(20.0));
    }

    #[test]
    fn index_single_column_reference_keeps_omitted_col_as_vertical_position() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "A2", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "A3", LiteralValue::Int(30))
            .with_function(std::sync::Arc::new(IndexFn));
        let ctx = interp(&wb);

        let array_ref = ASTNode::new(
            ASTNodeType::Reference {
                original: "A1:A3".into(),
                reference: ReferenceType::Range {
                    sheet: None,
                    start_row: Some(1),
                    start_col: Some(1),
                    end_row: Some(3),
                    end_col: Some(1),
                    start_row_abs: false,
                    start_col_abs: false,
                    end_row_abs: false,
                    end_col_abs: false,
                },
            },
            None,
        );
        let index = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(2)), None);
        let args = vec![
            ArgumentHandle::new(&array_ref, &ctx),
            ArgumentHandle::new(&index, &ctx),
        ];
        let f = ctx.context.get_function("", "INDEX").unwrap();
        let v = f
            .dispatch(&args, &ctx.function_context(None))
            .unwrap()
            .into_literal();
        assert_eq!(v, LiteralValue::Number(20.0));
    }

    #[test]
    fn index_rectangular_reference_defaults_omitted_col_to_first_column() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "A2", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "B2", LiteralValue::Int(200))
            .with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX(A1:B2,2)", &wb).unwrap();
        assert_eq!(value, LiteralValue::Number(20.0));
    }

    #[test]
    fn index_single_row_reference_match_position_materializes_value() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "B1", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "C1", LiteralValue::Int(30))
            .with_function(std::sync::Arc::new(IndexFn))
            .with_function(std::sync::Arc::new(MatchFn));

        let value = evaluate_formula("=INDEX(A1:C1,MATCH(20,A1:C1,0))", &wb).unwrap();
        assert_eq!(value, LiteralValue::Number(20.0));
    }

    #[test]
    fn index_single_row_reference_out_of_bounds_is_ref() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "B1", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "C1", LiteralValue::Int(30))
            .with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX(A1:C1,4)", &wb).unwrap();
        match value {
            LiteralValue::Error(err) => assert_eq!(err.kind, ExcelErrorKind::Ref),
            other => panic!("expected #REF!, got {other:?}"),
        }
    }

    #[test]
    fn index_zero_column_degenerates_to_cell_in_single_column_range() {
        // INDEX(B1:B5, 2, 0) -> entire row 2 of a single-column range = B2.
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "B1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "B2", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "B3", LiteralValue::Int(30))
            .with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX(B1:B5,2,0)", &wb).unwrap();
        assert_eq!(value, LiteralValue::Number(20.0));
    }

    #[test]
    fn index_zero_row_degenerates_to_cell_in_single_row_range() {
        // INDEX(A1:C1, 0, 2) -> entire column 2 of a single-row range = B1.
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_cell_a1("Sheet1", "B1", LiteralValue::Int(20))
            .with_cell_a1("Sheet1", "C1", LiteralValue::Int(30))
            .with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX(A1:C1,0,2)", &wb).unwrap();
        assert_eq!(value, LiteralValue::Number(20.0));
    }

    #[test]
    fn index_zero_column_returns_entire_row_range() {
        // INDEX(A1:C3, 2, 0) -> entire row 2 (A2:C2); SUM materializes it.
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A2", LiteralValue::Int(1))
            .with_cell_a1("Sheet1", "B2", LiteralValue::Int(2))
            .with_cell_a1("Sheet1", "C2", LiteralValue::Int(3))
            .with_function(std::sync::Arc::new(IndexFn))
            .with_function(std::sync::Arc::new(crate::builtins::math::aggregate::SumFn));

        let value = evaluate_formula("=SUM(INDEX(A1:C3,2,0))", &wb).unwrap();
        assert_eq!(value, LiteralValue::Number(6.0));
    }

    #[test]
    fn index_zero_row_returns_entire_column_range() {
        // INDEX(A1:C3, 0, 2) -> entire column 2 (B1:B3); SUM materializes it.
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "B1", LiteralValue::Int(4))
            .with_cell_a1("Sheet1", "B2", LiteralValue::Int(5))
            .with_cell_a1("Sheet1", "B3", LiteralValue::Int(6))
            .with_function(std::sync::Arc::new(IndexFn))
            .with_function(std::sync::Arc::new(crate::builtins::math::aggregate::SumFn));

        let value = evaluate_formula("=SUM(INDEX(A1:C3,0,2))", &wb).unwrap();
        assert_eq!(value, LiteralValue::Number(15.0));
    }

    #[test]
    fn index_negative_index_is_ref() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(10))
            .with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX(A1:C3,-1,2)", &wb).unwrap();
        match value {
            LiteralValue::Error(err) => assert_eq!(err.kind, ExcelErrorKind::Ref),
            other => panic!("expected #REF!, got {other:?}"),
        }
    }

    fn as_number(v: &LiteralValue) -> f64 {
        match v {
            LiteralValue::Number(n) => *n,
            LiteralValue::Int(i) => *i as f64,
            other => panic!("expected number, got {other:?}"),
        }
    }

    #[test]
    fn index_array_constant_zero_column_returns_entire_row() {
        // INDEX({1,2,3},0) over an array constant -> the whole row {1,2,3}.
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IndexFn));

        let raw = evaluate_formula("=INDEX({1,2,3},0)", &wb).unwrap();
        let LiteralValue::Array(rows) = raw else {
            panic!("expected a 1x3 array, got {raw:?}");
        };
        assert_eq!(rows.len(), 1);
        let flat: Vec<f64> = rows[0].iter().map(as_number).collect();
        assert_eq!(flat, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn index_array_constant_zero_row_returns_entire_column() {
        // INDEX({1,2;3,4},0,2) over an array constant -> the whole column {2;4}.
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IndexFn));

        let raw = evaluate_formula("=INDEX({1,2;3,4},0,2)", &wb).unwrap();
        let LiteralValue::Array(rows) = raw else {
            panic!("expected a 2x1 array, got {raw:?}");
        };
        let flat: Vec<f64> = rows.iter().map(|r| as_number(&r[0])).collect();
        assert_eq!(flat, vec![2.0, 4.0]);
    }

    #[test]
    fn index_array_constant_zero_zero_returns_whole_array() {
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IndexFn));

        let raw = evaluate_formula("=INDEX({1,2;3,4},0,0)", &wb).unwrap();
        let LiteralValue::Array(rows) = raw else {
            panic!("expected the whole 2x2 array, got {raw:?}");
        };
        let flat: Vec<f64> = rows.iter().flatten().map(as_number).collect();
        assert_eq!(flat, vec![1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn index_array_constant_row_zero_for_single_row_degenerates_to_scalar() {
        // INDEX({1,2,3},0,2): single-row array, entire column 2 -> scalar 2.
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX({1,2,3},0,2)", &wb).unwrap();
        assert_eq!(as_number(&value), 2.0);
    }

    #[test]
    fn index_array_constant_negative_is_ref() {
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IndexFn));

        let value = evaluate_formula("=INDEX({1,2,3},-1)", &wb).unwrap();
        match value {
            LiteralValue::Error(err) => assert_eq!(err.kind, ExcelErrorKind::Ref),
            other => panic!("expected #REF!, got {other:?}"),
        }
    }

    #[test]
    fn offset_returns_reference_and_materializes() {
        let wb = TestWorkbook::new()
            .with_cell_a1("Sheet1", "A1", LiteralValue::Int(1))
            .with_cell_a1("Sheet1", "B2", LiteralValue::Int(5))
            .with_function(std::sync::Arc::new(OffsetFn));
        let ctx = interp(&wb);

        let base = ASTNode::new(
            ASTNodeType::Reference {
                original: "A1".into(),
                reference: ReferenceType::Cell {
                    sheet: None,
                    row: 1,
                    col: 1,
                    row_abs: false,
                    col_abs: false,
                },
            },
            None,
        );
        let dr = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(1)), None);
        let dc = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(1)), None);
        let call = ASTNode::new(
            ASTNodeType::Function {
                name: "OFFSET".into(),
                args: vec![base.clone(), dr.clone(), dc.clone()],
            },
            None,
        );

        let r = ctx.evaluate_ast_as_reference(&call).expect("ref ok");
        match r {
            ReferenceType::Cell { row, col, .. } => assert_eq!((row, col), (2, 2)),
            _ => panic!(),
        }

        let args = vec![
            ArgumentHandle::new(&base, &ctx),
            ArgumentHandle::new(&dr, &ctx),
            ArgumentHandle::new(&dc, &ctx),
        ];
        let f = ctx.context.get_function("", "OFFSET").unwrap();
        let v = f
            .dispatch(&args, &ctx.function_context(None))
            .unwrap()
            .into_literal();
        assert_eq!(v, LiteralValue::Number(5.0));
    }
}
