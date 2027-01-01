//! Database functions (D-functions)
//!
//! Excel D-functions perform aggregate operations on a database (range with header row)
//! filtering rows that match specified criteria.
//!
//! Implementations:
//! - DSUM(database, field, criteria) - Sums values in field column matching criteria
//! - DAVERAGE(database, field, criteria) - Averages values in field column matching criteria
//! - DCOUNT(database, field, criteria) - Counts numeric cells in field column matching criteria
//! - DMAX(database, field, criteria) - Maximum value in field column matching criteria
//! - DMIN(database, field, criteria) - Minimum value in field column matching criteria
//!
//! Database structure:
//! - First row contains column headers (field names)
//! - Subsequent rows contain data records
//!
//! Field argument:
//! - String matching a column header (case-insensitive)
//! - Number representing 1-based column index
//! - Left empty, `DCOUNT` and `DCOUNTA` count the records themselves
//!
//! Criteria structure:
//! - First row contains column headers (subset of database headers)
//! - Subsequent rows contain criteria values (OR relationship between rows)
//! - Multiple columns in same row have AND relationship
//! - Supports comparison operators (>, <, >=, <=, <>), wildcards (*, ?)

use super::math::criteria_aggregates::counted_range;
use super::utils::{ARG_ANY_ONE, criteria_match, given};
use crate::args::{ArgSchema, CriteriaPredicate, parse_criteria};
use crate::engine::range_view::RangeView;
use crate::function::Function;
use crate::traits::{ArgumentHandle, CalcValue, FunctionContext};
use formualizer_common::{ExcelError, LiteralValue};
use formualizer_macros::func_caps;

/// Aggregation operation type for database functions
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DAggregate {
    Sum,
    Average,
    Count,
    Max,
    Min,
    Product,
}

/// Names, of a field or of a header, that are compared without case and by what the cell holds: a
/// column headed 2023 is found as `"2023"`, one headed by a date as the text of its number.
fn name_of(value: &LiteralValue) -> String {
    crate::coercion::to_text_invariant(value).to_lowercase()
}

fn column_named(name: &LiteralValue, headers: &[LiteralValue]) -> Option<usize> {
    let name = name_of(name);
    headers
        .iter()
        .position(|header| !matches!(header, LiteralValue::Empty) && name_of(header) == name)
}

/// The column of the database that `field` names: a text by its header, a number by its place.
fn resolve_field_index(
    field: &LiteralValue,
    headers: &[LiteralValue],
) -> Result<usize, ExcelError> {
    match field {
        LiteralValue::Text(name) => column_named(field, headers).ok_or_else(|| {
            ExcelError::new_value()
                .with_message(format!("Field '{name}' not found in database headers"))
        }),
        LiteralValue::Error(e) => Err(e.clone()),
        other => {
            let place = other.as_serial_number().map_or(0, |n| n as i64);
            if place < 1 || place as usize > headers.len() {
                return Err(ExcelError::new_value().with_message(format!(
                    "Field index {place} out of range (1-{})",
                    headers.len()
                )));
            }
            Ok((place - 1) as usize)
        }
    }
}

/// The criteria of one row, which all have to hold. None of them is a row every record meets.
type Criteria = Vec<(usize, CriteriaPredicate)>;

/// The rows of a criteria range, one of which has to hold.
///
/// A blank cell, or an empty text, is no criterion, so a row of nothing but those is met by every
/// record, and so is the database by a criteria range that reaches one row too far: a whole column
/// does. Under a header that names no field stands not a criterion but what is true of a record or
/// is not, for which Excel takes a formula written of the first one. Here it is read as it stands.
fn parse_criteria_range(
    criteria_view: &RangeView<'_>,
    db_headers: &[LiteralValue],
) -> Result<Vec<Criteria>, ExcelError> {
    let (rows, _) = criteria_view.dims();
    if rows < 2 {
        return Err(ExcelError::new_value()
            .with_message("Criteria must have a header row and a row of criteria"));
    }
    // Rows and columns past the ones the sheet reaches are blank.
    let (stored_rows, stored_cols) = criteria_view.stored_dims();
    let fields: Vec<Option<usize>> = (0..stored_cols)
        .map(|c| match &criteria_view.get_cell(0, c) {
            LiteralValue::Empty => None,
            header => column_named(header, db_headers),
        })
        .collect();

    let mut alternatives = Vec::new();
    'rows: for r in 1..rows.min(stored_rows.max(1) + 1) {
        let mut criteria = Vec::new();
        for (c, field) in fields.iter().enumerate() {
            let criterion = criteria_view.get_cell(r, c);
            match (&criterion, field) {
                (LiteralValue::Empty, _) => {}
                (LiteralValue::Text(text), _) if text.is_empty() => {}
                (_, Some(field)) => criteria.push((*field, parse_criteria(&criterion)?)),
                (said, None) if said.as_serial_number().is_some_and(|n| n != 0.0) => {}
                (_, None) => continue 'rows,
            }
        }
        alternatives.push(criteria);
    }
    Ok(alternatives)
}

/// The cells of a range or of an array, `what` in the message where it is neither.
fn cells_of<'b>(
    arg: &ArgumentHandle<'_, 'b>,
    view: Result<RangeView<'b>, ExcelError>,
    what: &str,
) -> Result<RangeView<'b>, ExcelError> {
    view.or_else(|_| match arg.value()?.into_literal() {
        LiteralValue::Array(rows) => Ok(RangeView::from_owned_rows(
            rows,
            crate::engine::DateSystem::Excel1900,
        )),
        LiteralValue::Error(e) => Err(e),
        _ => Err(ExcelError::new_value().with_message(format!("{what} must be a range or array"))),
    })
}

/// The database of a D-function, the field it takes and the criteria its records have to meet.
struct Records<'b> {
    database: RangeView<'b>,
    /// `None` where the place of `field` is left empty.
    field: Option<usize>,
    criteria: Vec<Criteria>,
}

impl<'b> Records<'b> {
    fn of(
        args: &[ArgumentHandle<'_, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<Self, ExcelError> {
        if args.len() != 3 {
            return Err(ExcelError::new_value()
                .with_message(format!("Expected 3 arguments, got {}", args.len())));
        }
        let database = cells_of(&args[0], args[0].range_view_unread(), "Database")?;
        let (rows, cols) = database.dims();
        if rows < 2 || cols < 1 {
            return Err(ExcelError::new_value()
                .with_message("Database must have headers and at least one data row"));
        }
        ctx.record_read(&database.sub_view(0, 0, 1, cols));
        let headers: Vec<LiteralValue> = (0..cols).map(|c| database.get_cell(0, c)).collect();
        let field = match given(args, 1) {
            Some(field) => Some(resolve_field_index(
                &field.value()?.into_literal(),
                &headers,
            )?),
            None => None,
        };
        let criteria = cells_of(&args[2], counted_range(&args[2], ctx), "Criteria")?;
        let records = Self {
            criteria: parse_criteria_range(&criteria, &headers)?,
            database,
            field,
        };
        records.record_reads(ctx);
        Ok(records)
    }

    /// Whether a record meets one of the rows of criteria.
    fn meets(&self, row: usize) -> bool {
        self.criteria.iter().any(|criteria| {
            criteria.iter().all(|(col, criterion)| {
                criteria_match(criterion, &self.database.get_cell(row, *col))
            })
        })
    }

    /// The rows that meet the criteria, each with how many records it stands for: the blank ones
    /// past the last the sheet reaches are all alike, and are one row here.
    fn matching(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let (rows, _) = self.database.dims();
        let stored = self.database.stored_dims().0.clamp(1, rows);
        (1..stored)
            .map(|row| (row, 1))
            .chain((stored < rows).then_some((stored, rows - stored)))
            .filter(|(row, _)| self.meets(*row))
    }

    /// What the field holds in each record that meets the criteria.
    fn values(&self) -> Result<impl Iterator<Item = (LiteralValue, usize)> + '_, ExcelError> {
        let field = self
            .field
            .ok_or_else(|| ExcelError::new_value().with_message("A field is needed"))?;
        Ok(self
            .matching()
            .map(move |(row, times)| (self.database.get_cell(row, field), times)))
    }

    /// The numbers and the errors among them. A text that reads as a number is not one, nor is TRUE.
    fn numbers(&self) -> Result<impl Iterator<Item = Result<f64, ExcelError>> + '_, ExcelError> {
        Ok(self.values()?.filter_map(|(value, _)| match value {
            LiteralValue::Error(e) => Some(Err(e)),
            LiteralValue::Text(_) | LiteralValue::Boolean(_) => None,
            value => value.as_serial_number().map(Ok),
        }))
    }

    /// Records what the function takes from the records of its database: the columns its criteria
    /// test, and the field of each record that matches. A total kept under the field's column does
    /// not read itself.
    fn record_reads(&self, ctx: &dyn FunctionContext<'b>) {
        if !ctx.records_reads() {
            return;
        }
        let (rows, _) = self.database.dims();
        let tested: std::collections::BTreeSet<usize> = self
            .criteria
            .iter()
            .flatten()
            .map(|(col, _)| *col)
            .collect();
        for col in tested {
            ctx.record_read(&self.database.sub_view(0, col, rows, 1));
        }
        let Some(field) = self.field else {
            return;
        };
        // Neighbouring records are recorded together.
        let mut first = None;
        for row in 1..=rows {
            let holds = row < rows && self.meets(row);
            match first {
                None if holds => first = Some(row),
                Some(start) if !holds => {
                    ctx.record_read(&self.database.sub_view(start, field, row - start, 1));
                    first = None;
                }
                _ => {}
            }
        }
    }
}

/// What a D-function makes of the numbers of its field.
fn eval_d_function<'b>(
    args: &[ArgumentHandle<'_, 'b>],
    ctx: &dyn FunctionContext<'b>,
    aggregate: DAggregate,
) -> Result<CalcValue<'b>, ExcelError> {
    let records = Records::of(args, ctx)?;
    if aggregate == DAggregate::Count {
        return counted(match records.field {
            Some(_) => records.numbers()?.filter(Result::is_ok).count(),
            None => records.matching().map(|(_, times)| times).sum(),
        });
    }
    let numbers = records.numbers()?.collect::<Result<Vec<f64>, _>>()?;
    let result = match aggregate {
        DAggregate::Count => unreachable!("counted above"),
        DAggregate::Average if numbers.is_empty() => return Err(ExcelError::new_div()),
        _ if numbers.is_empty() => 0.0,
        DAggregate::Sum => numbers.iter().sum(),
        DAggregate::Average => numbers.iter().sum::<f64>() / numbers.len() as f64,
        DAggregate::Max => numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        DAggregate::Min => numbers.iter().copied().fold(f64::INFINITY, f64::min),
        DAggregate::Product => numbers.iter().product(),
    };
    Ok(CalcValue::Scalar(LiteralValue::Number(result)))
}

fn counted<'b>(count: usize) -> Result<CalcValue<'b>, ExcelError> {
    Ok(CalcValue::Scalar(LiteralValue::Number(count as f64)))
}

/// Statistical operation type for database variance/stdev functions
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DStatOp {
    VarSample,   // DVAR - sample variance (n-1 denominator)
    VarPop,      // DVARP - population variance (n denominator)
    StdevSample, // DSTDEV - sample standard deviation (n-1 denominator)
    StdevPop,    // DSTDEVP - population standard deviation (n denominator)
}

/// `DVAR`, `DVARP`, `DSTDEV` and `DSTDEVP`.
fn eval_d_stat_function<'b>(
    args: &[ArgumentHandle<'_, 'b>],
    ctx: &dyn FunctionContext<'b>,
    stat_op: DStatOp,
) -> Result<CalcValue<'b>, ExcelError> {
    let records = Records::of(args, ctx)?;
    let numbers = records.numbers()?.collect::<Result<Vec<f64>, _>>()?;
    let of_sample = matches!(stat_op, DStatOp::VarSample | DStatOp::StdevSample);
    if numbers.len() < 1 + usize::from(of_sample) {
        return Err(ExcelError::new_div());
    }
    let count = numbers.len() as f64;
    let mean = numbers.iter().sum::<f64>() / count;
    let squares = numbers.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
    let variance = squares / if of_sample { count - 1.0 } else { count };
    Ok(CalcValue::Scalar(LiteralValue::Number(match stat_op {
        DStatOp::VarSample | DStatOp::VarPop => variance,
        DStatOp::StdevSample | DStatOp::StdevPop => variance.sqrt(),
    })))
}

/// `DGET`: what the field holds in the one record that meets the criteria. `#VALUE!` where none
/// does or it holds nothing, `#NUM!` where several do.
fn eval_dget<'b>(
    args: &[ArgumentHandle<'_, 'b>],
    ctx: &dyn FunctionContext<'b>,
) -> Result<CalcValue<'b>, ExcelError> {
    let records = Records::of(args, ctx)?;
    let mut values = records.values()?;
    match (values.next(), values.next()) {
        (None, _) | (Some((LiteralValue::Empty, 1)), None) => {
            Err(ExcelError::new_value().with_message("No record matches criteria"))
        }
        (Some((value, 1)), None) => Ok(CalcValue::Scalar(value)),
        _ => Err(ExcelError::new_num().with_message("More than one record matches criteria")),
    }
}

/// `DCOUNTA`: how many of the records that meet the criteria hold something in the field, an error
/// and an empty text too, or how many there are where no field is given.
fn eval_dcounta<'b>(
    args: &[ArgumentHandle<'_, 'b>],
    ctx: &dyn FunctionContext<'b>,
) -> Result<CalcValue<'b>, ExcelError> {
    let records = Records::of(args, ctx)?;
    counted(match records.field {
        Some(_) => records
            .values()?
            .filter(|(value, _)| !matches!(value, LiteralValue::Empty))
            .count(),
        None => records.matching().map(|(_, times)| times).sum(),
    })
}

/* ─────────────────────────── DSUM ──────────────────────────── */
#[derive(Debug)]
pub struct DSumFn;

/// Sums values in a database field for records that match criteria.
///
/// `DSUM` filters database rows using a criteria range, then adds the selected field values.
///
/// # Remarks
/// - Criteria rows are evaluated with OR semantics; populated criteria columns within one row are ANDed.
/// - `field` resolves by case-insensitive header text or 1-based column index; unknown headers and out-of-range indexes return `#VALUE!`.
/// - Only numbers in the target field count: text is ignored, `"5"` too, and so are logical values.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Sum revenue for East or West regions"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "West"
///   G3: "East"
/// formula: "=DSUM(A1:E7, \"Revenue\", G1:G3)"
/// expected: 415500
/// ```
///
/// ```yaml,sandbox
/// title: "Sum revenue by field index with numeric criteria"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Units"
///   G2: ">20"
/// formula: "=DSUM(A1:E7, 5, G1:G2)"
/// expected: 488500
/// ```
///
/// ```yaml,docs
/// related:
///   - DAVERAGE
///   - DCOUNT
///   - SUMIFS
/// faq:
///   - q: "How are multiple criteria rows interpreted in DSUM?"
///     a: "Each criteria row is an OR branch, while multiple populated criteria columns in one row are combined with AND."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DSUM
/// Type: DSumFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DSUM(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DSumFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DSUM"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_function(args, ctx, DAggregate::Sum)
    }
}

/* ─────────────────────────── DAVERAGE ──────────────────────────── */
#[derive(Debug)]
pub struct DAverageFn;

/// Returns the arithmetic mean of values in a database field for matching records.
///
/// `DAVERAGE` applies criteria filtering first, then averages the numeric values in `field`.
///
/// # Remarks
/// - Criteria rows are OR conditions, while criteria columns in the same row are AND conditions.
/// - `field` can be a case-insensitive header name or a 1-based column index; invalid field resolution returns `#VALUE!`.
/// - If no numeric values match, the function returns `#DIV/0!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Average units for Gadget sales"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Gadget"
/// formula: "=DAVERAGE(A1:E7, \"Units\", G1:G2)"
/// expected: 29
/// ```
///
/// ```yaml,sandbox
/// title: "Average revenue for West or South regions"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "West"
///   G3: "South"
/// formula: "=DAVERAGE(A1:E7, 5, G1:G3)"
/// expected: 97000
/// ```
///
/// ```yaml,docs
/// related:
///   - DSUM
///   - DCOUNT
///   - AVERAGEIFS
/// faq:
///   - q: "What happens if criteria match rows but field values are non-numeric?"
///     a: "DAVERAGE skips non-numeric values and returns #DIV/0! if no numeric values remain after filtering."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DAVERAGE
/// Type: DAverageFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DAVERAGE(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DAverageFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DAVERAGE"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_function(args, ctx, DAggregate::Average)
    }
}

/* ─────────────────────────── DCOUNT ──────────────────────────── */
#[derive(Debug)]
pub struct DCountFn;

/// Counts numeric cells in a database field for records matching criteria.
///
/// `DCOUNT` ignores non-numeric values in the selected field even when the row itself matches.
///
/// # Remarks
/// - Criteria rows are ORed, and criteria columns inside a single row are ANDed.
/// - `field` header lookup is case-insensitive, and numeric `field` uses 1-based indexing; unresolved headers or invalid indexes return `#VALUE!`.
/// - Only numeric field values contribute to the count.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Count numeric revenue entries in East region"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
/// formula: "=DCOUNT(A1:E7, \"Revenue\", G1:G2)"
/// expected: 2
/// ```
///
/// ```yaml,sandbox
/// title: "Count numeric units for Widget or Service products"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Widget"
///   G3: "Service"
/// formula: "=DCOUNT(A1:E7, 4, G1:G3)"
/// expected: 4
/// ```
///
/// ```yaml,docs
/// related:
///   - DCOUNTA
///   - DSUM
///   - COUNTIFS
/// faq:
///   - q: "Does DCOUNT count text values that look like numbers?"
///     a: "Only values resolved as numeric in the target field are counted; true non-numeric text is ignored."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DCOUNT
/// Type: DCountFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DCOUNT(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DCountFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DCOUNT"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_function(args, ctx, DAggregate::Count)
    }
}

/* ─────────────────────────── DMAX ──────────────────────────── */
#[derive(Debug)]
pub struct DMaxFn;

/// Returns the largest value in a database field for records matching criteria.
///
/// `DMAX` scans the filtered records and returns the maximum numeric value found in `field`.
///
/// # Remarks
/// - Criteria rows are OR conditions; multiple non-empty criteria columns in one row are AND conditions.
/// - `field` can be a case-insensitive header string or a 1-based column index; failed resolution returns `#VALUE!`.
/// - If no numeric values are matched, this implementation returns `0`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Maximum revenue for West or South"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "West"
///   G3: "South"
/// formula: "=DMAX(A1:E7, \"Revenue\", G1:G3)"
/// expected: 126000
/// ```
///
/// ```yaml,sandbox
/// title: "Maximum units for Widget deals"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Widget"
/// formula: "=DMAX(A1:E7, 4, G1:G2)"
/// expected: 24
/// ```
///
/// ```yaml,docs
/// related:
///   - DMIN
///   - DGET
///   - MAXIFS
/// faq:
///   - q: "What does DMAX return when no numeric field values match criteria?"
///     a: "This implementation returns 0 when the filtered set has no numeric values."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DMAX
/// Type: DMaxFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DMAX(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DMaxFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DMAX"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_function(args, ctx, DAggregate::Max)
    }
}

/* ─────────────────────────── DMIN ──────────────────────────── */
#[derive(Debug)]
pub struct DMinFn;

/// Returns the smallest value in a database field for records matching criteria.
///
/// `DMIN` applies criteria filtering and then evaluates the minimum numeric value from `field`.
///
/// # Remarks
/// - Criteria rows are ORed together; criteria columns on the same row are ANDed.
/// - `field` resolves from a case-insensitive header label or 1-based index, and invalid resolution yields `#VALUE!`.
/// - If no numeric values are matched, this implementation returns `0`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Minimum revenue for East or West"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
///   G3: "West"
/// formula: "=DMIN(A1:E7, \"Revenue\", G1:G3)"
/// expected: 46000
/// ```
///
/// ```yaml,sandbox
/// title: "Minimum units where revenue exceeds 100000"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Revenue"
///   G2: ">100000"
/// formula: "=DMIN(A1:E7, 4, G1:G2)"
/// expected: 22
/// ```
///
/// ```yaml,docs
/// related:
///   - DMAX
///   - DGET
///   - MINIFS
/// faq:
///   - q: "How are mixed criteria (text plus numeric operators) handled in DMIN?"
///     a: "Criteria are parsed per criteria cell, then applied as AND within row and OR across rows before the minimum is chosen."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DMIN
/// Type: DMinFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DMIN(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DMinFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DMIN"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_function(args, ctx, DAggregate::Min)
    }
}

/* ─────────────────────────── DPRODUCT ──────────────────────────── */
#[derive(Debug)]
pub struct DProductFn;

/// Multiplies values in a database field for records that satisfy criteria.
///
/// `DPRODUCT` filters the database first, then returns the product of numeric values in `field`.
///
/// # Remarks
/// - Criteria rows are evaluated as OR alternatives; criteria columns in one row are AND constraints.
/// - `field` resolves via case-insensitive header text or 1-based column index; unresolved field references return `#VALUE!`.
/// - If no numeric values match, this implementation returns `0`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Product of units in North or South"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "North"
///   G3: "South"
/// formula: "=DPRODUCT(A1:E7, \"Units\", G1:G3)"
/// expected: 486
/// ```
///
/// ```yaml,sandbox
/// title: "Product of units for East or West by index field"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
///   G3: "West"
/// formula: "=DPRODUCT(A1:E7, 4, G1:G3)"
/// expected: 196416
/// ```
///
/// ```yaml,docs
/// related:
///   - DSUM
///   - DCOUNT
///   - PRODUCT
/// faq:
///   - q: "What result does DPRODUCT return if no numeric records match?"
///     a: "This implementation returns 0 when no numeric field values remain after criteria filtering."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DPRODUCT
/// Type: DProductFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DPRODUCT(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DProductFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DPRODUCT"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_function(args, ctx, DAggregate::Product)
    }
}

/* ─────────────────────────── DSTDEV ──────────────────────────── */
#[derive(Debug)]
pub struct DStdevFn;

/// Returns the sample standard deviation of a database field for matching records.
///
/// `DSTDEV` computes standard deviation with the sample denominator (`n - 1`) after criteria filtering.
///
/// # Remarks
/// - Criteria rows represent OR branches; criteria columns in each row are combined with AND.
/// - `field` is resolved by case-insensitive header text or 1-based column index; invalid field resolution returns `#VALUE!`.
/// - At least two numeric values must match criteria, otherwise the result is `#DIV/0!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Sample stdev of units for East or West"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
///   G3: "West"
/// formula: "=DSTDEV(A1:E7, \"Units\", G1:G3)"
/// expected: 7.847504911329036
/// ```
///
/// ```yaml,sandbox
/// title: "Sample stdev of widget revenue"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Widget"
/// formula: "=DSTDEV(A1:E7, 5, G1:G2)"
/// expected: 19756.85535031659
/// ```
///
/// ```yaml,docs
/// related:
///   - DSTDEVP
///   - DVAR
///   - STDEV.S
/// faq:
///   - q: "Why does DSTDEV return #DIV/0! with one matching row?"
///     a: "DSTDEV uses sample statistics and needs at least two numeric matches for an n-1 denominator."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DSTDEV
/// Type: DStdevFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DSTDEV(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DStdevFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DSTDEV"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_stat_function(args, ctx, DStatOp::StdevSample)
    }
}

/* ─────────────────────────── DSTDEVP ──────────────────────────── */
#[derive(Debug)]
pub struct DStdevPFn;

/// Returns the population standard deviation of a database field for matching records.
///
/// `DSTDEVP` computes standard deviation with the population denominator (`n`) after criteria filtering.
///
/// # Remarks
/// - Criteria rows are OR branches, and each row's populated criteria columns are ANDed.
/// - `field` can be a case-insensitive header label or 1-based index; invalid lookup returns `#VALUE!`.
/// - At least one numeric value must match criteria, otherwise the result is `#DIV/0!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Population stdev of units for East or West"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
///   G3: "West"
/// formula: "=DSTDEVP(A1:E7, \"Units\", G1:G3)"
/// expected: 6.796138609534093
/// ```
///
/// ```yaml,sandbox
/// title: "Population stdev of widget revenue"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Widget"
/// formula: "=DSTDEVP(A1:E7, 5, G1:G2)"
/// expected: 16131.404843417147
/// ```
///
/// ```yaml,docs
/// related:
///   - DSTDEV
///   - DVARP
///   - STDEV.P
/// faq:
///   - q: "When should I prefer DSTDEVP over DSTDEV?"
///     a: "Use DSTDEVP when matching rows represent the full population; DSTDEV is for samples."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DSTDEVP
/// Type: DStdevPFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DSTDEVP(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DStdevPFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DSTDEVP"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_stat_function(args, ctx, DStatOp::StdevPop)
    }
}

/* ─────────────────────────── DVAR ──────────────────────────── */
#[derive(Debug)]
pub struct DVarFn;

/// Returns the sample variance of a database field for records matching criteria.
///
/// `DVAR` filters records first, then computes variance using the sample denominator (`n - 1`).
///
/// # Remarks
/// - Criteria rows are OR alternatives; criteria columns within each row are AND constraints.
/// - `field` can be resolved by case-insensitive header text or 1-based index; unresolved fields return `#VALUE!`.
/// - At least two numeric values must match criteria, otherwise the function returns `#DIV/0!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Sample variance of units for East or West"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
///   G3: "West"
/// formula: "=DVAR(A1:E7, \"Units\", G1:G3)"
/// expected: 61.583333333333336
/// ```
///
/// ```yaml,sandbox
/// title: "Sample variance of widget revenue"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Widget"
/// formula: "=DVAR(A1:E7, 5, G1:G2)"
/// expected: 390333333.3333333
/// ```
///
/// ```yaml,docs
/// related:
///   - DVARP
///   - DSTDEV
///   - VAR.S
/// faq:
///   - q: "Does DVAR use sample or population variance math?"
///     a: "DVAR uses sample variance with an n-1 denominator and returns #DIV/0! when fewer than two numeric rows match."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DVAR
/// Type: DVarFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DVAR(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DVarFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DVAR"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_stat_function(args, ctx, DStatOp::VarSample)
    }
}

/* ─────────────────────────── DVARP ──────────────────────────── */
#[derive(Debug)]
pub struct DVarPFn;

/// Returns the population variance of a database field for records matching criteria.
///
/// `DVARP` computes variance with the population denominator (`n`) over filtered records.
///
/// # Remarks
/// - Criteria rows are OR branches; populated criteria cells in the same row are combined with AND.
/// - `field` accepts case-insensitive header text or 1-based index; bad field/header resolution returns `#VALUE!`.
/// - At least one numeric value must match criteria, otherwise the function returns `#DIV/0!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Population variance of units for East or West"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
///   G3: "West"
/// formula: "=DVARP(A1:E7, \"Units\", G1:G3)"
/// expected: 46.1875
/// ```
///
/// ```yaml,sandbox
/// title: "Population variance of widget revenue"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Product"
///   G2: "Widget"
/// formula: "=DVARP(A1:E7, 5, G1:G2)"
/// expected: 260222222.2222222
/// ```
///
/// ```yaml,docs
/// related:
///   - DVAR
///   - DSTDEVP
///   - VAR.P
/// faq:
///   - q: "Why can DVARP return a value with only one matched row?"
///     a: "Population variance divides by n, so one numeric match yields a defined result instead of #DIV/0!."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DVARP
/// Type: DVarPFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DVARP(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DVarPFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DVARP"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_d_stat_function(args, ctx, DStatOp::VarPop)
    }
}

/* ─────────────────────────── DGET ──────────────────────────── */
#[derive(Debug)]
pub struct DGetFn;

/// Returns a single field value from the only record that matches criteria.
///
/// `DGET` is useful for keyed lookups where criteria are expected to identify exactly one record.
///
/// # Remarks
/// - Criteria rows are OR alternatives; criteria columns inside one row are AND predicates.
/// - `field` resolves from a case-insensitive header name or 1-based index; unresolved field/header references return `#VALUE!`.
/// - Returns `#VALUE!` when no records match and `#NUM!` when multiple records match.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Get salesperson for a unique North Widget record"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   H1: "Product"
///   G2: "North"
///   H2: "Widget"
/// formula: "=DGET(A1:E7, \"Salesperson\", G1:H2)"
/// expected: "Kim"
/// ```
///
/// ```yaml,sandbox
/// title: "Multiple matches return NUM error"
/// grid:
///   A1: "Region"
///   B1: "Salesperson"
///   C1: "Product"
///   D1: "Units"
///   E1: "Revenue"
///   A2: "West"
///   B2: "Diaz"
///   C2: "Widget"
///   D2: 24
///   E2: 126000
///   A3: "East"
///   B3: "Patel"
///   C3: "Gadget"
///   D3: 31
///   E3: 142500
///   A4: "North"
///   B4: "Kim"
///   C4: "Widget"
///   D4: 18
///   E4: 87000
///   A5: "West"
///   B5: "Ramos"
///   C5: "Service"
///   D5: 12
///   E5: 46000
///   A6: "South"
///   B6: "Lee"
///   C6: "Gadget"
///   D6: 27
///   E6: 119000
///   A7: "East"
///   B7: "Noor"
///   C7: "Widget"
///   D7: 22
///   E7: 101000
///   G1: "Region"
///   G2: "East"
/// formula: "=DGET(A1:E7, 5, G1:G2)"
/// expected: "#NUM!"
/// ```
///
/// ```yaml,docs
/// related:
///   - DSUM
///   - DCOUNT
///   - XLOOKUP
/// faq:
///   - q: "Why does DGET fail when criteria match two rows?"
///     a: "DGET requires exactly one matching record; multiple matches produce #NUM! and zero matches produce #VALUE!."
/// ```
///
/// [formualizer-docgen:schema:start]
/// Name: DGET
/// Type: DGetFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DGET(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DGetFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DGET"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_dget(args, ctx)
    }
}

/* ─────────────────────────── DCOUNTA ──────────────────────────── */
#[derive(Debug)]
pub struct DCountAFn;
/// Counts non-blank values in a database field for records matching criteria.
///
/// # Remarks
/// - `DCOUNTA` counts both text and numeric non-empty values.
/// - Criteria rows are OR-ed; criteria columns in the same row are AND-ed.
/// - Blank cells are excluded from the count.
///
/// # Examples
/// ```yaml,sandbox
/// title: "Count non-blank names where score > 80"
/// grid:
///   A1: "Name"
///   B1: "Score"
///   A2: "Ana"
///   B2: 92
///   A3: "Bo"
///   B3: 75
///   A4: "Cy"
///   B4: 88
///   D1: "Score"
///   D2: ">80"
/// formula: "=DCOUNTA(A1:B4,\"Name\",D1:D2)"
/// expected: 2
/// ```
///
/// ```yaml,sandbox
/// title: "Count all non-blank values in a field"
/// grid:
///   A1: "Item"
///   A2: "X"
///   A3: "Y"
///   A4: ""
///   C1: "Item"
/// formula: "=DCOUNTA(A1:A4,\"Item\",C1:C1)"
/// expected: 2
/// ```
///
/// ```yaml,docs
/// related:
///   - DCOUNT
///   - DGET
///   - COUNTA
/// faq:
///   - q: "What is treated as blank in DCOUNTA?"
///     a: "Empty cells and empty strings are treated as blank; other value types are counted when their row matches criteria."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: DCOUNTA
/// Type: DCountAFn
/// Min args: 3
/// Max args: 1
/// Variadic: false
/// Signature: DCOUNTA(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION
/// [formualizer-docgen:schema:end]
impl Function for DCountAFn {
    func_caps!(PURE, REDUCTION);

    fn name(&self) -> &'static str {
        "DCOUNTA"
    }

    fn min_args(&self) -> usize {
        3
    }

    fn variadic(&self) -> bool {
        false
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        eval_dcounta(args, ctx)
    }
}

/// Register all database functions.
pub fn register_builtins() {
    use std::sync::Arc;
    crate::function_registry::register_builtin(Arc::new(DSumFn));
    crate::function_registry::register_builtin(Arc::new(DAverageFn));
    crate::function_registry::register_builtin(Arc::new(DCountFn));
    crate::function_registry::register_builtin(Arc::new(DMaxFn));
    crate::function_registry::register_builtin(Arc::new(DMinFn));
    crate::function_registry::register_builtin(Arc::new(DProductFn));
    crate::function_registry::register_builtin(Arc::new(DStdevFn));
    crate::function_registry::register_builtin(Arc::new(DStdevPFn));
    crate::function_registry::register_builtin(Arc::new(DVarFn));
    crate::function_registry::register_builtin(Arc::new(DVarPFn));
    crate::function_registry::register_builtin(Arc::new(DGetFn));
    crate::function_registry::register_builtin(Arc::new(DCountAFn));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_workbook::TestWorkbook;
    use formualizer_parse::parser::{ASTNode, ASTNodeType};
    use std::sync::Arc;

    fn interp(wb: &TestWorkbook) -> crate::interpreter::Interpreter<'_> {
        wb.interpreter()
    }

    fn lit(v: LiteralValue) -> ASTNode {
        ASTNode::new(ASTNodeType::Literal(v), None)
    }

    fn make_database() -> LiteralValue {
        // Simple database with headers: Name, Age, Salary
        LiteralValue::Array(vec![
            vec![
                LiteralValue::Text("Name".into()),
                LiteralValue::Text("Age".into()),
                LiteralValue::Text("Salary".into()),
            ],
            vec![
                LiteralValue::Text("Alice".into()),
                LiteralValue::Int(30),
                LiteralValue::Int(50000),
            ],
            vec![
                LiteralValue::Text("Bob".into()),
                LiteralValue::Int(25),
                LiteralValue::Int(45000),
            ],
            vec![
                LiteralValue::Text("Carol".into()),
                LiteralValue::Int(35),
                LiteralValue::Int(60000),
            ],
            vec![
                LiteralValue::Text("Dave".into()),
                LiteralValue::Int(30),
                LiteralValue::Int(55000),
            ],
        ])
    }

    fn make_criteria_all() -> LiteralValue {
        // A blank row under the header is met by every record.
        LiteralValue::Array(vec![
            vec![LiteralValue::Text("Name".into())],
            vec![LiteralValue::Empty],
        ])
    }

    fn make_criteria_age_30() -> LiteralValue {
        // Criteria: Age = 30
        LiteralValue::Array(vec![
            vec![LiteralValue::Text("Age".into())],
            vec![LiteralValue::Int(30)],
        ])
    }

    fn make_criteria_age_gt_25() -> LiteralValue {
        // Criteria: Age > 25
        LiteralValue::Array(vec![
            vec![LiteralValue::Text("Age".into())],
            vec![LiteralValue::Text(">25".into())],
        ])
    }

    fn make_unicode_database() -> LiteralValue {
        LiteralValue::Array(vec![
            vec![
                LiteralValue::Text("Имя".into()),
                LiteralValue::Text("Статус".into()),
                LiteralValue::Text("Акт".into()),
            ],
            vec![
                LiteralValue::Text("Анна".into()),
                LiteralValue::Text("ГОТОВО".into()),
                LiteralValue::Int(10),
            ],
            vec![
                LiteralValue::Text("Борис".into()),
                LiteralValue::Text("готово".into()),
                LiteralValue::Int(20),
            ],
            vec![
                LiteralValue::Text("Вера".into()),
                LiteralValue::Text("Черновик".into()),
                LiteralValue::Int(30),
            ],
        ])
    }

    fn make_unicode_criteria_ready() -> LiteralValue {
        LiteralValue::Array(vec![
            vec![LiteralValue::Text("статус".into())],
            vec![LiteralValue::Text("готово".into())],
        ])
    }

    #[test]
    fn dsum_all_salaries() {
        let wb = TestWorkbook::new().with_function(Arc::new(DSumFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Text("Salary".into()));
        let criteria = lit(make_criteria_all());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DSUM").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Sum of all salaries: 50000 + 45000 + 60000 + 55000 = 210000
        assert_eq!(result.into_literal(), LiteralValue::Number(210000.0));
    }

    #[test]
    fn dsum_age_30() {
        let wb = TestWorkbook::new().with_function(Arc::new(DSumFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Text("Salary".into()));
        let criteria = lit(make_criteria_age_30());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DSUM").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Sum of salaries where Age = 30: 50000 + 55000 = 105000
        assert_eq!(result.into_literal(), LiteralValue::Number(105000.0));
    }

    #[test]
    fn daverage_age_gt_25() {
        let wb = TestWorkbook::new().with_function(Arc::new(DAverageFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Text("Salary".into()));
        let criteria = lit(make_criteria_age_gt_25());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DAVERAGE").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Average of salaries where Age > 25: (50000 + 60000 + 55000) / 3 = 55000
        assert_eq!(result.into_literal(), LiteralValue::Number(55000.0));
    }

    #[test]
    fn dcount_age_30() {
        let wb = TestWorkbook::new().with_function(Arc::new(DCountFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Text("Salary".into()));
        let criteria = lit(make_criteria_age_30());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DCOUNT").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Count of numeric cells in Salary where Age = 30: 2
        assert_eq!(result.into_literal(), LiteralValue::Number(2.0));
    }

    #[test]
    fn dmax_all() {
        let wb = TestWorkbook::new().with_function(Arc::new(DMaxFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Text("Salary".into()));
        let criteria = lit(make_criteria_all());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DMAX").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Max salary: 60000
        assert_eq!(result.into_literal(), LiteralValue::Number(60000.0));
    }

    #[test]
    fn dmin_all() {
        let wb = TestWorkbook::new().with_function(Arc::new(DMinFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Text("Salary".into()));
        let criteria = lit(make_criteria_all());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DMIN").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Min salary: 45000
        assert_eq!(result.into_literal(), LiteralValue::Number(45000.0));
    }

    #[test]
    fn dsum_field_by_index() {
        let wb = TestWorkbook::new().with_function(Arc::new(DSumFn));
        let ctx = interp(&wb);

        let db = lit(make_database());
        let field = lit(LiteralValue::Int(3)); // Column 3 = Salary
        let criteria = lit(make_criteria_all());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DSUM").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        // Sum of all salaries: 210000
        assert_eq!(result.into_literal(), LiteralValue::Number(210000.0));
    }

    #[test]
    fn dsum_unicode_headers_are_case_insensitive() {
        let wb = TestWorkbook::new().with_function(Arc::new(DSumFn));
        let ctx = interp(&wb);

        let db = lit(make_unicode_database());
        let field = lit(LiteralValue::Text("акт".into()));
        let criteria = lit(make_unicode_criteria_ready());

        let args = vec![
            crate::traits::ArgumentHandle::new(&db, &ctx),
            crate::traits::ArgumentHandle::new(&field, &ctx),
            crate::traits::ArgumentHandle::new(&criteria, &ctx),
        ];

        let f = ctx.context.get_function("", "DSUM").unwrap();
        let result = f.dispatch(&args, &ctx.function_context(None)).unwrap();

        assert_eq!(result.into_literal(), LiteralValue::Number(30.0));
    }
}
