//! The `FORECAST.ETS` family, answered as Excel answers it.
//!
//! Excel does not publish how it fits its model. What is here was worked out from its answers to
//! some fourteen thousand questions (rowsncolumns/spreadsheet, the Excel parity work of
//! Athena-Intel/demo-app-monorepo#76053): how the timeline becomes evenly spaced points
//! (`timeline`), and which of a fixed list of smoothing parameters it takes and what it says of
//! them (`smoothing`). Those agree with Excel to the last digits, on all but a handful of timelines
//! whose dates fit no step. The season of a history nobody named one for (`season`) is close, not
//! exact: where two seasons are about as strong Excel can take the other one, and its forecast is
//! then another.
//!
//! A forecast reads the end of the fit, so it costs the same however far away its target lies.

use super::{coerce_num_for, scalar_like_value, std_norm_inv};
use crate::args::{ArgSchema, ShapeKind};
use crate::filled_cells::FilledCells;
use crate::function::Function;
use crate::traits::{ArgumentHandle, CalcValue, FunctionContext};
use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_macros::func_caps;
use std::sync::LazyLock;

mod season;
mod smoothing;
mod timeline;

use season::season_of;
use smoothing::Smoothed;
use timeline::{Aggregation, Timeline};

fn number_scalar() -> ArgSchema {
    ArgSchema::number_lenient_scalar()
}

fn optional_number_scalar() -> ArgSchema {
    let mut s = ArgSchema::number_lenient_scalar();
    s.required = false;
    s
}

fn series_range() -> ArgSchema {
    let mut s = ArgSchema::any();
    s.shape = ShapeKind::Range;
    s
}

static ARGS_FORECAST_ETS: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![
        number_scalar(),
        series_range(),
        series_range(),
        optional_number_scalar(),
        optional_number_scalar(),
        optional_number_scalar(),
    ]
});

static ARGS_FORECAST_ETS_CONFINT: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![
        number_scalar(),
        series_range(),
        series_range(),
        optional_number_scalar(),
        optional_number_scalar(),
        optional_number_scalar(),
        optional_number_scalar(),
    ]
});

static ARGS_FORECAST_ETS_SEASONALITY: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![
        series_range(),
        series_range(),
        optional_number_scalar(),
        optional_number_scalar(),
    ]
});

static ARGS_FORECAST_ETS_STAT: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| {
    vec![
        series_range(),
        series_range(),
        number_scalar(),
        optional_number_scalar(),
        optional_number_scalar(),
        optional_number_scalar(),
    ]
});

/* ─────────────────────────── argument helpers ─────────────────────────── */

fn num_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Num)
}

fn na_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Na)
}

/// The cells of a range / array argument in row-major order, the blank ones counted, so the two
/// series can be length-checked the way Excel does — or the single value of a scalar argument.
fn collect_cells(arg: &ArgumentHandle<'_, '_>) -> Result<FilledCells, ExcelError> {
    if let Some(rows) = arg.inline_array_literal()? {
        return Ok(FilledCells::of_values(rows.into_iter().flatten()));
    }
    if let Ok(view) = arg.range_view() {
        return FilledCells::of_view(&view);
    }
    Ok(FilledCells::of_values([scalar_like_value(arg)?]))
}

/// A series cell as a number: numbers count, blanks / text / logicals are skipped (with their pair),
/// an error propagates.
fn series_number(v: &LiteralValue) -> Result<Option<f64>, ExcelError> {
    match v {
        LiteralValue::Number(n) => Ok(Some(*n)),
        LiteralValue::Int(i) => Ok(Some(*i as f64)),
        LiteralValue::Error(e) => Err(e.clone()),
        _ => Ok(None),
    }
}

fn required_number(arg: &ArgumentHandle<'_, '_>) -> Result<f64, ExcelError> {
    match scalar_like_value(arg)? {
        LiteralValue::Error(e) => Err(e),
        v => coerce_num_for(arg, &v).map_err(|_| ExcelError::new_value()),
    }
}

/// An optional numeric argument: absent or skipped (`FORECAST.ETS(x,y,t,,1)`) takes the default.
fn optional_number(
    args: &[ArgumentHandle<'_, '_>],
    idx: usize,
    default: f64,
) -> Result<f64, ExcelError> {
    match args.get(idx) {
        None => Ok(default),
        Some(a) if a.is_skipped() => Ok(default),
        Some(a) => match scalar_like_value(a)? {
            LiteralValue::Error(e) => Err(e),
            LiteralValue::Empty => Ok(default),
            v => coerce_num_for(a, &v).map_err(|_| ExcelError::new_value()),
        },
    }
}

/// The `seasonality` argument: how many steps a season has, 0 for none, and left out or 1 for the
/// one the history shows (`None`).
fn seasonality_arg(
    args: &[ArgumentHandle<'_, '_>],
    idx: usize,
) -> Result<Option<usize>, ExcelError> {
    let seasonality = optional_number(args, idx, 1.0)?;
    if seasonality.fract() != 0.0 || !(0.0..=f64::from(i32::MAX)).contains(&seasonality) {
        return Err(num_error());
    }
    Ok((seasonality != 1.0).then_some(seasonality as usize))
}

/// The history the arguments give: `values` against `timeline`, and from `completion_idx` on
/// whether missing points are filled in and how several on one date become one.
fn history(
    values: &FilledCells,
    timeline: &FilledCells,
    args: &[ArgumentHandle<'_, '_>],
    completion_idx: usize,
) -> Result<Timeline, ExcelError> {
    let completion = optional_number(args, completion_idx, 1.0)?;
    if completion != 0.0 && completion != 1.0 {
        return Err(num_error());
    }
    let aggregation = optional_number(args, completion_idx + 1, 1.0)?;
    let aggregation = Aggregation::of(aggregation).ok_or_else(num_error)?;
    if values.len != timeline.len {
        return Err(na_error());
    }
    let mut points: Vec<(f64, f64)> = Vec::new();
    timeline.for_each_pair(values, |date, value| {
        if let (Some(date), Some(value)) = (series_number(date)?, series_number(value)?) {
            points.push((date, value));
        }
        Ok::<_, ExcelError>(())
    })?;
    if points.len() < 2 {
        return Err(ExcelError::new(ExcelErrorKind::Div));
    }
    Timeline::of(points, completion == 1.0, aggregation)
}

/// The model of a history with the season asked for, or with the one it shows.
fn model(history: &Timeline, seasonality: Option<usize>) -> Smoothed {
    let period = seasonality.unwrap_or_else(|| season_of(&history.values).unwrap_or(0));
    Smoothed::fit(&history.values, period)
}

fn finite(value: f64) -> Result<f64, ExcelError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(num_error())
    }
}

fn number_or_error(value: Result<f64, ExcelError>) -> Result<CalcValue<'static>, ExcelError> {
    scalar(match value {
        Ok(value) => LiteralValue::Number(value),
        Err(error) => LiteralValue::Error(error),
    })
}

fn scalar(v: LiteralValue) -> Result<CalcValue<'static>, ExcelError> {
    Ok(CalcValue::Scalar(v))
}

/* ─────────────────────────── FORECAST.ETS ─────────────────────────── */

/// Forecasts a value at a point of a timeline with exponential smoothing.
///
/// `FORECAST.ETS(target_date, values, timeline, [seasonality], [data_completion], [aggregation])`
/// fits a level, a trend and a season to the history and carries them on to `target_date`.
///
/// # Remarks
/// - `values` and `timeline` must have the same size, else `#N/A`. A pair with a text, a logical or
///   a blank is left out, and fewer than two pairs are `#DIV/0!`. The timeline need not be sorted.
/// - The step is the gap found most often; dates a month, a quarter or a year apart are stepped by
///   the calendar. Points missing between are filled in (`data_completion` 1, the default) or
///   count as 0 (0); more than 30 % missing is `#NUM!`.
/// - `aggregation` says what several values on one date become: 1 AVERAGE (the default), 2 COUNT,
///   3 COUNTA, 4 MAX, 5 MEDIAN, 6 MIN, 7 SUM.
/// - `seasonality`: 1 (the default) finds the season, 0 fits none, a whole number from 2 is its
///   steps. It takes a history of nearly one season and a half; a shorter one is fitted without.
/// - A target inside the history is answered from the end of the fit, counting back; one before
///   its first point is `#NUM!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Next value of a linear trend"
/// formula: "=ROUND(FORECAST.ETS(11,{10;20;30;40;50;60;70;80;90;100},{1;2;3;4;5;6;7;8;9;10}),2)"
/// expected: 110
/// ```
///
/// ```yaml,sandbox
/// title: "Two values on one date, added up"
/// formula: "=ROUND(FORECAST.ETS(5,{10;5;5;10;10},{1;2;2;3;4},0,1,7),2)"
/// expected: 10
/// ```
#[derive(Debug)]
pub struct ForecastEtsFn;

/// [formualizer-docgen:schema:start]
/// Name: FORECAST.ETS
/// Type: ForecastEtsFn
/// Min args: 3
/// Max args: 6
/// Variadic: false
/// Signature: FORECAST.ETS(arg1: number@scalar, arg2: any@range, arg3: any@range, arg4?: number@scalar, arg5?: number@scalar, arg6?: number@scalar)
/// Arg schema: arg1{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg2{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg3{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg4{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg5{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg6{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for ForecastEtsFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "FORECAST.ETS"
    }
    fn min_args(&self) -> usize {
        3
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARGS_FORECAST_ETS[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        number_or_error((|| {
            let target = required_number(&args[0])?;
            let (values, timeline) = (collect_cells(&args[1])?, collect_cells(&args[2])?);
            let seasonality = seasonality_arg(args, 3)?;
            let history = history(&values, &timeline, args, 4)?;
            let (steps, part) = history.steps_to(target).ok_or_else(num_error)?;
            let model = model(&history, seasonality);
            let forecast = model.forecast(steps);
            finite(if part == 0.0 {
                forecast
            } else {
                forecast + (model.forecast(steps + 1.0) - forecast) * part
            })
        })())
    }
}

/* ─────────────────────────── FORECAST.ETS.CONFINT ─────────────────────────── */

/// Half the width of the confidence interval of a `FORECAST.ETS` forecast.
///
/// `FORECAST.ETS.CONFINT(target_date, values, timeline, [confidence_level], [seasonality],
/// [data_completion], [aggregation])`: the value at `target_date` is expected to lie within this of
/// the forecast with the probability `confidence_level` (0.95 when left out).
///
/// # Remarks
/// - `confidence_level` runs from 0 up to, not including, 1; otherwise `#NUM!`.
/// - A target on the last point of the timeline, or a step or more before it, is `#NUM!`.
/// - Everything else is as in `FORECAST.ETS`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "The interval widens with the distance"
/// formula: "=FORECAST.ETS.CONFINT(13,{12;19;33;38;52;59;73;78;92;99},{1;2;3;4;5;6;7;8;9;10})>FORECAST.ETS.CONFINT(11,{12;19;33;38;52;59;73;78;92;99},{1;2;3;4;5;6;7;8;9;10})"
/// expected: true
/// ```
#[derive(Debug)]
pub struct ForecastEtsConfintFn;

/// [formualizer-docgen:schema:start]
/// Name: FORECAST.ETS.CONFINT
/// Type: ForecastEtsConfintFn
/// Min args: 3
/// Max args: 7
/// Variadic: false
/// Signature: FORECAST.ETS.CONFINT(arg1: number@scalar, arg2: any@range, arg3: any@range, arg4?: number@scalar, arg5?: number@scalar, arg6?: number@scalar, arg7?: number@scalar)
/// Arg schema: arg1{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg2{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg3{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg4{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg5{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg6{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg7{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for ForecastEtsConfintFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "FORECAST.ETS.CONFINT"
    }
    fn min_args(&self) -> usize {
        3
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARGS_FORECAST_ETS_CONFINT[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        number_or_error((|| {
            let target = required_number(&args[0])?;
            let (values, timeline) = (collect_cells(&args[1])?, collect_cells(&args[2])?);
            let confidence = optional_number(args, 3, 0.95)?;
            if !(0.0..1.0).contains(&confidence) {
                return Err(num_error());
            }
            let seasonality = seasonality_arg(args, 4)?;
            let history = history(&values, &timeline, args, 5)?;
            let (steps, part) = history.steps_to(target).ok_or_else(num_error)?;
            if steps < 0.0 || (steps == 0.0 && part == 0.0) {
                return Err(num_error());
            }
            if part < 0.0 {
                return Ok(0.0);
            }
            let quantile = std_norm_inv((1.0 + confidence) / 2.0).ok_or_else(num_error)?;
            finite(quantile * model(&history, seasonality).half_width(steps, part))
        })())
    }
}

/* ─────────────────────────── FORECAST.ETS.SEASONALITY ─────────────────────────── */

/// The season `FORECAST.ETS` finds in a history.
///
/// `FORECAST.ETS.SEASONALITY(values, timeline, [data_completion], [aggregation])` returns how many
/// steps of the timeline one season has, or 0 when there is none.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "A repeating pattern of six steps"
/// formula: "=FORECAST.ETS.SEASONALITY({10;14;19;25;17;12;10;14;19;25;17;12;10;14;19;25;17;12},{1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18})"
/// expected: 6
/// ```
///
/// ```yaml,sandbox
/// title: "A trend alone has no season"
/// formula: "=FORECAST.ETS.SEASONALITY({10;20;30;40;50;60;70;80},{1;2;3;4;5;6;7;8})"
/// expected: 0
/// ```
#[derive(Debug)]
pub struct ForecastEtsSeasonalityFn;

/// [formualizer-docgen:schema:start]
/// Name: FORECAST.ETS.SEASONALITY
/// Type: ForecastEtsSeasonalityFn
/// Min args: 2
/// Max args: 4
/// Variadic: false
/// Signature: FORECAST.ETS.SEASONALITY(arg1: any@range, arg2: any@range, arg3?: number@scalar, arg4?: number@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg2{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg3{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg4{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for ForecastEtsSeasonalityFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "FORECAST.ETS.SEASONALITY"
    }
    fn min_args(&self) -> usize {
        2
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARGS_FORECAST_ETS_SEASONALITY[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        number_or_error((|| {
            let (values, timeline) = (collect_cells(&args[0])?, collect_cells(&args[1])?);
            let history = history(&values, &timeline, args, 2)?;
            Ok(season_of(&history.values).unwrap_or(0) as f64)
        })())
    }
}

/* ─────────────────────────── FORECAST.ETS.STAT ─────────────────────────── */

/// A statistic of the model `FORECAST.ETS` fits to a history.
///
/// `FORECAST.ETS.STAT(values, timeline, statistic_type, [seasonality], [data_completion],
/// [aggregation])`, where `statistic_type` is 1 alpha, 2 beta, 3 gamma (how fast the level, the
/// trend and the season follow), 4 MASE, 5 SMAPE, 6 MAE, 7 RMSE (how far the forecasts of the last
/// part of the history were off) or 8 the step of the timeline.
///
/// # Remarks
/// - `statistic_type` is a whole number from 1 to 8; otherwise `#NUM!`.
/// - Everything else is as in `FORECAST.ETS`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "The step of a timeline"
/// formula: "=FORECAST.ETS.STAT({10;20;30;40;50;60;70;80},{1;3;5;7;9;11;13;15},8)"
/// expected: 2
/// ```
///
/// ```yaml,sandbox
/// title: "A linear history leaves no error"
/// formula: "=ROUND(FORECAST.ETS.STAT({10;20;30;40;50;60;70;80},{1;2;3;4;5;6;7;8},6,0),6)"
/// expected: 0
/// ```
#[derive(Debug)]
pub struct ForecastEtsStatFn;

/// [formualizer-docgen:schema:start]
/// Name: FORECAST.ETS.STAT
/// Type: ForecastEtsStatFn
/// Min args: 3
/// Max args: 6
/// Variadic: false
/// Signature: FORECAST.ETS.STAT(arg1: any@range, arg2: any@range, arg3: number@scalar, arg4?: number@scalar, arg5?: number@scalar, arg6?: number@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg2{kinds=any,required=true,shape=range,by_ref=false,coercion=None,max=None,repeating=None,default=false}; arg3{kinds=number,required=true,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg4{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg5{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}; arg6{kinds=number,required=false,shape=scalar,by_ref=false,coercion=NumberLenientText,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for ForecastEtsStatFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "FORECAST.ETS.STAT"
    }
    fn min_args(&self) -> usize {
        3
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARGS_FORECAST_ETS_STAT[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        number_or_error((|| {
            let (values, timeline) = (collect_cells(&args[0])?, collect_cells(&args[1])?);
            let statistic = required_number(&args[2])?;
            if statistic.fract() != 0.0 || !(1.0..=8.0).contains(&statistic) {
                return Err(num_error());
            }
            let seasonality = seasonality_arg(args, 3)?;
            let history = history(&values, &timeline, args, 4)?;
            if statistic == 8.0 {
                return Ok(history.step);
            }
            let model = model(&history, seasonality);
            finite(match statistic as u8 {
                1 => model.parameters[0],
                2 => model.parameters[1],
                3 => model.parameters[2],
                4 => model.accuracy.mase,
                5 => model.accuracy.smape,
                6 => model.accuracy.mae,
                _ => model.accuracy.rmse,
            })
        })())
    }
}

pub fn register_builtins() {
    use std::sync::Arc;
    crate::function_registry::register_builtin(Arc::new(ForecastEtsFn));
    crate::function_registry::register_builtin(Arc::new(ForecastEtsConfintFn));
    crate::function_registry::register_builtin(Arc::new(ForecastEtsSeasonalityFn));
    crate::function_registry::register_builtin(Arc::new(ForecastEtsStatFn));
}
