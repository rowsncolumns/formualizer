//! Depreciation functions: SLN, SYD, DB, DDB, VDB, AMORLINC, AMORDEGRC

use super::super::utils::{coerce_num_for, logical_arg, toolpak_num_for};
use crate::args::ArgSchema;
use crate::builtins::datetime::serial_to_date_for;
use crate::function::Function;
use crate::traits::{ArgumentHandle, CalcValue, FunctionContext};
use chrono::{Datelike, NaiveDate};
use formualizer_common::{ExcelError, LiteralValue};
use formualizer_macros::func_caps;

use super::bonds::{DayCountBasis, days_between};

fn coerce_num(arg: &ArgumentHandle) -> Result<f64, ExcelError> {
    coerce_num_for(arg, &arg.value()?.into_literal())
}

fn toolpak_num(arg: &ArgumentHandle) -> Result<f64, ExcelError> {
    toolpak_num_for(arg, &arg.value()?.into_literal())
}

/// Returns straight-line depreciation for a single period.
///
/// `SLN` spreads the depreciable amount (`cost - salvage`) evenly across `life` periods.
///
/// # Remarks
/// - Formula: `(cost - salvage) / life`.
/// - `life` must be non-zero; `life = 0` returns `#DIV/0!`.
/// - This function returns the algebraic result: if `salvage > cost`, depreciation is negative.
/// - Inputs are interpreted as scalar numeric values in matching currency/period units.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Straight-line yearly depreciation"
/// formula: "=SLN(10000, 1000, 9)"
/// expected: 1000
/// ```
///
/// ```yaml,sandbox
/// title: "Negative depreciation when salvage exceeds cost"
/// formula: "=SLN(1000, 1200, 2)"
/// expected: -100
/// ```
/// ```yaml,docs
/// related:
///   - SYD
///   - DB
///   - DDB
/// faq:
///   - q: "Can `SLN` return a negative value?"
///     a: "Yes. If `salvage > cost`, `(cost - salvage) / life` is negative."
///   - q: "What happens when `life` is zero?"
///     a: "`SLN` returns `#DIV/0!`."
/// ```
#[derive(Debug)]
pub struct SlnFn;
/// [formualizer-docgen:schema:start]
/// Name: SLN
/// Type: SlnFn
/// Min args: 3
/// Max args: 3
/// Variadic: false
/// Signature: SLN(arg1: number@scalar, arg2: number@scalar, arg3: number@scalar)
/// Arg schema: arg1{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg2{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg3{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for SlnFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "SLN"
    }
    fn min_args(&self) -> usize {
        3
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use std::sync::LazyLock;
        static SCHEMA: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
            vec![
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
            ]
        });
        &SCHEMA[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        let cost = coerce_num(&args[0])?;
        let salvage = coerce_num(&args[1])?;
        let life = coerce_num(&args[2])?;

        if life == 0.0 {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_div()),
            ));
        }

        let depreciation = (cost - salvage) / life;
        Ok(CalcValue::Scalar(LiteralValue::Number(depreciation)))
    }
}

/// Returns sum-of-years'-digits depreciation for a requested period.
///
/// `SYD` applies accelerated depreciation by weighting earlier periods more heavily.
///
/// # Remarks
/// - Formula: `(cost - salvage) * (life - per + 1) / (life * (life + 1) / 2)`.
/// - `life` and `per` must satisfy: `life > 0`, `per > 0`, and `per <= life`; otherwise returns `#NUM!`.
/// - The function uses the provided numeric values directly (no integer-only enforcement).
/// - Result sign follows `(cost - salvage)`: positive for typical depreciation expense, negative if `salvage > cost`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "First SYD period"
/// formula: "=SYD(10000, 1000, 5, 1)"
/// expected: 3000
/// ```
///
/// ```yaml,sandbox
/// title: "Final SYD period"
/// formula: "=SYD(10000, 1000, 5, 5)"
/// expected: 600
/// ```
/// ```yaml,docs
/// related:
///   - SLN
///   - DB
///   - DDB
/// faq:
///   - q: "Does `SYD` require integer `life` and `per`?"
///     a: "No strict integer check is enforced; it uses provided numeric values directly after domain validation."
///   - q: "Which period values are valid?"
///     a: "`per` must satisfy `0 < per <= life`, and `life` must be positive; otherwise `#NUM!` is returned."
/// ```
#[derive(Debug)]
pub struct SydFn;
/// [formualizer-docgen:schema:start]
/// Name: SYD
/// Type: SydFn
/// Min args: 4
/// Max args: 4
/// Variadic: false
/// Signature: SYD(arg1: number@scalar, arg2: number@scalar, arg3: number@scalar, arg4: number@scalar)
/// Arg schema: arg1{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg2{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg3{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg4{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for SydFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "SYD"
    }
    fn min_args(&self) -> usize {
        4
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use std::sync::LazyLock;
        static SCHEMA: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
            vec![
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
            ]
        });
        &SCHEMA[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        let cost = coerce_num(&args[0])?;
        let salvage = coerce_num(&args[1])?;
        let life = coerce_num(&args[2])?;
        let per = coerce_num(&args[3])?;

        if life <= 0.0 || per <= 0.0 || per > life {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_num()),
            ));
        }

        // Sum of years = life * (life + 1) / 2
        let sum_of_years = life * (life + 1.0) / 2.0;

        // SYD = (cost - salvage) * (life - per + 1) / sum_of_years
        let depreciation = (cost - salvage) * (life - per + 1.0) / sum_of_years;

        Ok(CalcValue::Scalar(LiteralValue::Number(depreciation)))
    }
}

/// Returns fixed-declining-balance depreciation for a specified period.
///
/// `DB` computes per-period depreciation using a declining-balance rate and an optional
/// first-year month proration.
///
/// # Remarks
/// - Parameters: `cost`, `salvage`, `life`, `period`, and optional `month` (default `12`).
/// - `month` must be in `1..=12`; `life` and `period` must be positive; invalid values return `#NUM!`.
/// - `life` and `period` are truncated to integers for period checks and iteration.
/// - The declining rate is rounded to three decimals; if `cost <= 0` or `salvage <= 0`, this implementation uses a rate of `1.0`.
/// - Returned value is the period depreciation amount (generally positive expense, but sign follows provided inputs).
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "First full-year DB period"
/// formula: "=DB(10000, 1000, 5, 1)"
/// expected: 3690
/// ```
///
/// ```yaml,sandbox
/// title: "Fractional period input is truncated"
/// formula: "=DB(10000, 1000, 5, 2.9)"
/// expected: 2328.39
/// ```
/// ```yaml,docs
/// related:
///   - DDB
///   - SYD
///   - SLN
/// faq:
///   - q: "How is `month` used in `DB`?"
///     a: "`month` prorates the first-year depreciation; if omitted it defaults to `12`."
///   - q: "Why can fractional `period` inputs behave like integers?"
///     a: "`DB` truncates `life` and `period` to integers for iteration and period bounds."
/// ```
#[derive(Debug)]
pub struct DbFn;
/// [formualizer-docgen:schema:start]
/// Name: DB
/// Type: DbFn
/// Min args: 4
/// Max args: variadic
/// Variadic: true
/// Signature: DB(arg1: number@scalar, arg2: number@scalar, arg3: number@scalar, arg4: number@scalar, arg5...: number@scalar)
/// Arg schema: arg1{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg2{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg3{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg4{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg5{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for DbFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "DB"
    }
    fn min_args(&self) -> usize {
        4
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use std::sync::LazyLock;
        static SCHEMA: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
            vec![
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
            ]
        });
        &SCHEMA[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        let cost = coerce_num(&args[0])?;
        let salvage = coerce_num(&args[1])?;
        let life = coerce_num(&args[2])?;
        let period = coerce_num(&args[3])?;
        let month = if args.len() > 4 {
            coerce_num(&args[4])?
        } else {
            12.0
        };

        if life <= 0.0 || period <= 0.0 || !(1.0..=12.0).contains(&month) {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_num()),
            ));
        }

        let period_int = period.trunc() as i32;

        if period_int < 1 || period > life + 1.0 {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_num()),
            ));
        }

        Ok(CalcValue::Scalar(LiteralValue::Number(db_depreciation(
            cost, salvage, life, period_int, month,
        ))))
    }
}

/// Excel's fixed-declining-balance schedule. The rate is rounded to three decimals, the first
/// period is prorated by `month`, and when `month` < 12 the schedule runs one period past `life`
/// for the remaining `12 - month` months: `(cost - accumulated) * rate * (12 - month) / 12`.
fn db_depreciation(cost: f64, salvage: f64, life: f64, period: i32, month: f64) -> f64 {
    let rate = if cost <= 0.0 || salvage <= 0.0 {
        1.0
    } else {
        let r = 1.0 - (salvage / cost).powf(1.0 / life);
        (r * 1000.0).round() / 1000.0
    };

    let first = cost * rate * month / 12.0;
    if period == 1 {
        return first;
    }

    let mut accumulated = first;
    let mut depreciation = 0.0;
    let last_full = life.min(period as f64).floor() as i32;
    for _ in 2..=last_full {
        depreciation = (cost - accumulated) * rate;
        accumulated += depreciation;
    }
    if period as f64 > life {
        depreciation = (cost - accumulated) * rate * (12.0 - month) / 12.0;
    }
    depreciation
}

/// Returns declining-balance depreciation for a period using a configurable acceleration factor.
///
/// `DDB` defaults to the double-declining method (`factor = 2`) and applies a salvage floor so
/// book value does not fall below `salvage`.
///
/// # Remarks
/// - Parameters: `cost`, `salvage`, `life`, `period`, and optional `factor` (default `2`).
/// - Input constraints: `cost >= 0`, `salvage >= 0`, `life > 0`, `factor > 0`, and `1 <= trunc(period) <= life`; violations return `#NUM!`.
/// - Per-period rate is `factor / life`.
/// - `period` is truncated to an integer before calculation, matching Excel behavior.
/// - Result is the period depreciation amount; with valid inputs above it is non-negative.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Default double-declining first period"
/// formula: "=DDB(10000, 1000, 5, 1)"
/// expected: 4000
/// ```
///
/// ```yaml,sandbox
/// title: "Using a custom factor"
/// formula: "=DDB(10000, 1000, 5, 1, 1.5)"
/// expected: 3000
/// ```
///
/// ```yaml,sandbox
/// title: "Fractional period is truncated to integer"
/// formula: "=DDB(10000, 1000, 5, 1.9)"
/// expected: 4000
/// ```
/// ```yaml,docs
/// related:
///   - DB
///   - SYD
///   - SLN
/// faq:
///   - q: "What does the optional `factor` control?"
///     a: "It sets the per-period declining rate as `factor / life`; `2` gives double-declining balance."
///   - q: "When does `DDB` return `#NUM!`?"
///     a: "Invalid non-positive inputs (`life`, `period`, `factor`), negative `cost`/`salvage`, or `period > life`."
///   - q: "What happens with a fractional `period`?"
///     a: "`period` is truncated to an integer before calculation (e.g. `1.9` is treated as `1`), matching Excel and DB behavior."
/// ```
#[derive(Debug)]
pub struct DdbFn;
/// [formualizer-docgen:schema:start]
/// Name: DDB
/// Type: DdbFn
/// Min args: 4
/// Max args: variadic
/// Variadic: true
/// Signature: DDB(arg1: number@scalar, arg2: number@scalar, arg3: number@scalar, arg4: number@scalar, arg5...: number@scalar)
/// Arg schema: arg1{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg2{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg3{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg4{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg5{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for DdbFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "DDB"
    }
    fn min_args(&self) -> usize {
        4
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use std::sync::LazyLock;
        static SCHEMA: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
            vec![
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
            ]
        });
        &SCHEMA[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        let cost = coerce_num(&args[0])?;
        let salvage = coerce_num(&args[1])?;
        let life = coerce_num(&args[2])?;
        let period = coerce_num(&args[3])?;
        let factor = if args.len() > 4 {
            coerce_num(&args[4])?
        } else {
            2.0
        };

        if cost < 0.0 || salvage < 0.0 || life <= 0.0 || period <= 0.0 || factor <= 0.0 {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_num()),
            ));
        }

        // Truncate period to integer, matching Excel and the sibling DB function.
        let period_int = period.trunc() as i32;

        if period_int < 1 || period_int as f64 > life {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_num()),
            ));
        }

        let rate = factor / life;
        let mut value = cost;
        let mut depreciation = 0.0;

        for _p in 1..=period_int {
            depreciation = value * rate;
            // Don't depreciate below salvage value
            if value - depreciation < salvage {
                depreciation = (value - salvage).max(0.0);
            }
            value -= depreciation;
        }

        Ok(CalcValue::Scalar(LiteralValue::Number(depreciation)))
    }
}

/// The declining-balance charge for a single whole `period` (1-based) at `factor / life`,
/// clamped so the book value never drops below `salvage`. Shared by `VDB`.
fn ddb_period(cost: f64, salvage: f64, life: f64, period: f64, factor: f64) -> f64 {
    let mut rate = factor / life;
    let old_value;
    if rate >= 1.0 {
        rate = 1.0;
        old_value = if period == 1.0 { cost } else { 0.0 };
    } else {
        old_value = cost * (1.0 - rate).powf(period - 1.0);
    }
    let new_value = cost * (1.0 - rate).powf(period);
    let ddb = if new_value < salvage {
        old_value - salvage
    } else {
        old_value - new_value
    };
    ddb.max(0.0)
}

/// Declining-balance depreciation over the first `period` periods (fractional end allowed) of an
/// asset whose remaining life is `life1`, switching to straight-line for the rest of the life once
/// the straight-line charge on the remaining depreciable value exceeds the declining-balance one.
fn vdb_switching(cost: f64, salvage: f64, life: f64, life1: f64, period: f64, factor: f64) -> f64 {
    let int_end = period.ceil();
    let loop_end = int_end as i64;
    let mut remaining = cost - salvage;
    let mut sln = 0.0;
    let mut now_sln = false;
    let mut total = 0.0;
    for i in 1..=loop_end {
        let mut term;
        if !now_sln {
            let ddb = ddb_period(cost, salvage, life, i as f64, factor);
            sln = remaining / (life1 - (i - 1) as f64);
            if sln > ddb {
                term = sln;
                now_sln = true;
            } else {
                term = ddb;
                remaining -= ddb;
            }
        } else {
            term = sln;
        }
        if i == loop_end {
            term *= period + 1.0 - int_end;
        }
        total += term;
    }
    total
}

/// `VDB(cost, salvage, life, start_period, end_period, [factor], [no_switch])` — depreciation
/// between two (possibly fractional) periods using the variable declining-balance method: the
/// declining-balance charge at `factor / life`, switching to straight-line when that yields more
/// unless `no_switch` is TRUE. Excel: `VDB(2400,300,10,0,1)` = 480, `VDB(2400,300,10,0,0.875,1.5)` = 315.
#[derive(Debug)]
pub struct VdbFn;
impl Function for VdbFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "VDB"
    }
    fn min_args(&self) -> usize {
        5
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        use std::sync::LazyLock;
        static SCHEMA: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
            vec![
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::number_lenient_scalar(),
                ArgSchema::any(),
            ]
        });
        &SCHEMA[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        let cost = coerce_num(&args[0])?;
        let salvage = coerce_num(&args[1])?;
        let life = coerce_num(&args[2])?;
        let start = coerce_num(&args[3])?;
        let end = coerce_num(&args[4])?;
        let factor = if args.len() > 5 {
            coerce_num(&args[5])?
        } else {
            2.0
        };
        let no_switch = if args.len() > 6 {
            logical_arg(&args[6])?
        } else {
            false
        };

        if cost < 0.0
            || salvage < 0.0
            || life <= 0.0
            || start < 0.0
            || end < start
            || end > life
            || factor <= 0.0
        {
            return Ok(CalcValue::Scalar(
                LiteralValue::Error(ExcelError::new_num()),
            ));
        }
        if salvage > cost {
            // Nothing to write off: the switch to a straight line puts the whole of the difference
            // in the first period, as a gain.
            let first_period = (end.min(1.0) - start).max(0.0);
            let gain = if no_switch {
                0.0
            } else {
                (cost - salvage) * first_period
            };
            return Ok(CalcValue::Scalar(LiteralValue::Number(gain)));
        }

        let int_start = start.floor();
        let int_end = end.ceil();

        let vdb = if no_switch {
            let mut total = 0.0;
            let loop_start = int_start as i64;
            let loop_end = int_end as i64;
            for i in (loop_start + 1)..=loop_end {
                let mut term = ddb_period(cost, salvage, life, i as f64, factor);
                if i == loop_start + 1 {
                    term *= end.min(int_start + 1.0) - start;
                } else if i == loop_end {
                    term *= end + 1.0 - int_end;
                }
                total += term;
            }
            total
        } else {
            // Fractional start / end: depreciate the whole periods that bracket the window and
            // subtract the slices outside it, each slice priced off the book value at its period.
            let mut part = 0.0;
            if start != int_start {
                let temp_int_end = int_start + 1.0;
                let temp_cost = cost - vdb_switching(cost, salvage, life, life, int_start, factor);
                part += (start - int_start)
                    * vdb_switching(
                        temp_cost,
                        salvage,
                        life,
                        life - int_start,
                        temp_int_end - int_start,
                        factor,
                    );
            }
            if end != int_end {
                let temp_int_start = int_end - 1.0;
                let temp_cost =
                    cost - vdb_switching(cost, salvage, life, life, temp_int_start, factor);
                part += (int_end - end)
                    * vdb_switching(
                        temp_cost,
                        salvage,
                        life,
                        life - temp_int_start,
                        int_end - temp_int_start,
                        factor,
                    );
            }
            let cost_at_start = cost - vdb_switching(cost, salvage, life, life, int_start, factor);
            vdb_switching(
                cost_at_start,
                salvage,
                life,
                life - int_start,
                int_end - int_start,
                factor,
            ) - part
        };

        Ok(CalcValue::Scalar(LiteralValue::Number(vdb)))
    }
}

// ── French depreciation (AMORLINC / AMORDEGRC) ───────────────────────────────────────────────────

struct AmortizationArgs {
    cost: f64,
    date_purchased: NaiveDate,
    first_period: NaiveDate,
    salvage: f64,
    period: i32,
    rate: f64,
    basis: DayCountBasis,
}

/// `AMOR*(cost, date_purchased, first_period, salvage, period, rate, [basis])` with Excel's guards:
/// non-negative cost / salvage / period, positive rate, `salvage <= cost`, `date_purchased <=
/// first_period`, and a basis of 0, 1, 3 or 4 (Excel rejects basis 2 for these two functions).
fn amortization_args(args: &[ArgumentHandle<'_, '_>]) -> Result<AmortizationArgs, ExcelError> {
    let cost = toolpak_num(&args[0])?;
    let date_purchased = serial_to_date_for(args[1].date_system(), toolpak_num(&args[1])?.trunc())?;
    let first_period = serial_to_date_for(args[2].date_system(), toolpak_num(&args[2])?.trunc())?;
    let salvage = toolpak_num(&args[3])?;
    let period = toolpak_num(&args[4])?.trunc() as i32;
    let rate = toolpak_num(&args[5])?;
    let basis_int = match args.get(6) {
        Some(arg) if !arg.is_skipped() => toolpak_num(arg)?.trunc() as i32,
        _ => 0,
    };
    let basis = DayCountBasis::from_int(basis_int)?;
    if cost < 0.0
        || salvage < 0.0
        || rate <= 0.0
        || period < 0
        || salvage > cost
        || date_purchased > first_period
        || basis == DayCountBasis::Actual360
    {
        return Err(ExcelError::new_num());
    }
    Ok(AmortizationArgs {
        cost,
        date_purchased,
        first_period,
        salvage,
        period,
        rate,
        basis,
    })
}

/// What period 0 takes at `rate` a year: the days from purchase to the end of the first period, over
/// the days of the year of purchase. Nothing between the two is a whole year. On the actual bases a
/// purchase or an end on February 29 is counted from the 28th. The second value says that period 0
/// is a whole year.
fn first_amortization(a: &AmortizationArgs, rate: f64) -> (f64, bool) {
    let actual = matches!(
        a.basis,
        DayCountBasis::ActualActual | DayCountBasis::Actual365
    );
    let counted = |date: NaiveDate| match date.with_day(28) {
        Some(twenty_eighth) if actual && (date.month(), date.day()) == (2, 29) => twenty_eighth,
        _ => date,
    };
    let days = days_between(
        &counted(a.date_purchased),
        &counted(a.first_period),
        a.basis,
    );
    let year = match a.basis {
        DayCountBasis::ActualActual if a.date_purchased.leap_year() => 366.0,
        DayCountBasis::ActualActual | DayCountBasis::Actual365 => 365.0,
        _ => 360.0,
    };
    let share = if days == 0 { 1.0 } else { days as f64 / year };
    let taken = (share * rate * a.cost).min(a.cost - a.salvage);
    (taken, days == 0)
}

/// AMORLINC: a share of a year for period 0, then `cost × rate` a period until the salvage value is
/// reached, the last period taking what is left and every one after it 0.
fn amorlinc(a: &AmortizationArgs) -> f64 {
    let (first, _) = first_amortization(a, a.rate);
    if a.period == 0 {
        return first;
    }
    let whole = a.cost * a.rate;
    let left = a.cost - a.salvage - first - (a.period - 1) as f64 * whole;
    left.min(whole).max(0.0)
}

/// `amount` to the whole currency unit, a half read as Excel's `ROUND` reads it: in 15 digits.
fn whole_units(amount: f64) -> f64 {
    crate::coercion::to_excel_precision(amount).round()
}

/// AMORDEGRC: declining balance at `rate × coefficient` (1.5 for a life of 3 or 4 years, 2 for 5 or
/// 6, 2.5 beyond, `#NUM!` for less than 3), each period's charge rounded to whole currency units.
/// The last period but one takes half of what is left and the last one the rest, down to salvage.
/// As in Excel 16.118 for Mac, on 670 answers.
fn amordegrc(a: &AmortizationArgs) -> f64 {
    let life = (1.0 / a.rate).ceil();
    let coefficient = if life < 3.0 {
        return f64::NAN;
    } else if life <= 4.0 {
        1.5
    } else if life <= 6.0 {
        2.0
    } else {
        2.5
    };
    if a.cost == a.salvage || a.period as f64 > life {
        return 0.0;
    }
    let mut rate = a.rate * coefficient;
    let (first, whole_year) = first_amortization(a, rate);
    let mut taken = whole_units(first);
    let mut book_value = a.cost - taken;
    // A whole first year leaves no part of one for the end.
    let periods = if whole_year { life } else { life + 1.0 };
    for period in 1..=a.period {
        let last_but_one = periods - (f64::from(period) + 1.0) == 2.0;
        taken = if book_value < a.salvage {
            0.0
        } else if last_but_one {
            book_value * 0.5
        } else {
            book_value * rate
        };
        if last_but_one {
            rate = 1.0;
        }
        book_value -= taken;
    }
    whole_units(taken)
}

static AMOR_SCHEMA: std::sync::LazyLock<Vec<ArgSchema>> =
    std::sync::LazyLock::new(|| (0..7).map(|_| ArgSchema::number_lenient_scalar()).collect());

macro_rules! amortization_fn {
    ($ty:ident, $name:literal, $compute:path, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug)]
        pub struct $ty;
        impl Function for $ty {
            func_caps!(PURE);
            fn name(&self) -> &'static str {
                $name
            }
            fn min_args(&self) -> usize {
                6
            }
            fn variadic(&self) -> bool {
                true
            }
            fn arg_schema(&self) -> &'static [ArgSchema] {
                &AMOR_SCHEMA[..]
            }
            fn eval<'a, 'b, 'c>(
                &self,
                args: &'c [ArgumentHandle<'a, 'b>],
                _ctx: &dyn FunctionContext<'b>,
            ) -> Result<CalcValue<'b>, ExcelError> {
                if args.len() < 6 {
                    return Ok(CalcValue::Scalar(LiteralValue::Error(
                        ExcelError::new_value(),
                    )));
                }
                Ok(CalcValue::Scalar(match amortization_args(args) {
                    Ok(a) => match $compute(&a) {
                        amount if amount.is_nan() => LiteralValue::Error(ExcelError::new_num()),
                        amount => LiteralValue::Number(amount),
                    },
                    Err(e) => LiteralValue::Error(e),
                }))
            }
        }
    };
}

amortization_fn!(
    AmorlincFn,
    "AMORLINC",
    amorlinc,
    "`AMORLINC(cost, date_purchased, first_period, salvage, period, rate, [basis])` — French linear depreciation for an accounting period: period 0 is prorated over the purchase → first-period span, later periods take `cost × rate` until the salvage value is reached. Excel: `AMORLINC(2400,DATE(2008,8,19),DATE(2008,12,31),300,1,0.15,1)` = 360."
);
amortization_fn!(
    AmordegrcFn,
    "AMORDEGRC",
    amordegrc,
    "`AMORDEGRC(cost, date_purchased, first_period, salvage, period, rate, [basis])` — French declining-balance depreciation with a life-dependent coefficient, rounded to whole currency units each period. Excel: `AMORDEGRC(2400,DATE(2008,8,19),DATE(2008,12,31),300,1,0.15,1)` = 776."
);

pub fn register_builtins() {
    use std::sync::Arc;
    crate::function_registry::register_builtin(Arc::new(SlnFn));
    crate::function_registry::register_builtin(Arc::new(SydFn));
    crate::function_registry::register_builtin(Arc::new(DbFn));
    crate::function_registry::register_builtin(Arc::new(DdbFn));
    crate::function_registry::register_builtin(Arc::new(VdbFn));
    crate::function_registry::register_builtin(Arc::new(AmorlincFn));
    crate::function_registry::register_builtin(Arc::new(AmordegrcFn));
}
