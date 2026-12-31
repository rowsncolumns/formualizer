//! Least squares for `LINEST`, `LOGEST`, `TREND` and `GROWTH`, over one x variable or several.
//!
//! The method is the one Excel's own answers show, because its quirks reach the sheet: which of two
//! columns that say the same is the one left out, what a column of one value adds, when an exact fit
//! has no residual at all. The columns are centred, the intercept is taken out first, and the rest
//! follow by Householder reflections, the column with most left in it next.

use formualizer_common::{ExcelError, LiteralValue};

use crate::builtins::utils::logical_arg;
use crate::filled_cells::FilledCells;
use crate::traits::{ArgumentHandle, CalcValue};

/// A column is left out where what remains of it beside the columns taken before is less than this
/// part of what it was (both as sums of squares). Excel keeps 3.2e-12 and drops 3.6e-13.
const REDUNDANT: f64 = 1e-12;

/// The numbers of an argument in row-major order.
struct Numbers {
    rows: usize,
    cols: usize,
    values: Vec<f64>,
}

impl Numbers {
    /// Every cell has to be a number: one that is text, a logical, blank or an error is `#VALUE!`.
    /// An error that is the whole argument is the answer.
    fn of(argument: CalcValue<'_>) -> Result<Self, ExcelError> {
        let one = |v: LiteralValue| match v {
            LiteralValue::Error(e) => Err(e),
            v => Self::from_cells(1, 1, FilledCells::of_values([v])),
        };
        match argument {
            CalcValue::Range(view) => match view.dims() {
                (1, 1) => one(view.get_cell(0, 0)),
                (rows, cols) => Self::from_cells(rows, cols, FilledCells::of_view(&view)?),
            },
            CalcValue::Scalar(LiteralValue::Array(rows)) => {
                let cols = rows.first().map_or(0, Vec::len);
                let count = rows.len();
                Self::from_cells(
                    count,
                    cols,
                    FilledCells::of_values(rows.into_iter().flatten()),
                )
            }
            CalcValue::Scalar(v) => one(v),
            CalcValue::Callable(_) => Err(ExcelError::new_value()),
        }
    }

    fn from_cells(rows: usize, cols: usize, filled: FilledCells) -> Result<Self, ExcelError> {
        if filled.len == 0 || filled.cells.len() as u64 != filled.len {
            return Err(ExcelError::new_value());
        }
        let number = |(_, v): (u64, LiteralValue)| match v {
            LiteralValue::Number(n) => Ok(n),
            LiteralValue::Int(i) => Ok(i as f64),
            LiteralValue::Text(_) | LiteralValue::Boolean(_) | LiteralValue::Error(_) => {
                Err(ExcelError::new_value())
            }
            other => other.as_serial_number().ok_or_else(ExcelError::new_value),
        };
        Ok(Self {
            rows,
            cols,
            values: filled
                .cells
                .into_iter()
                .map(number)
                .collect::<Result<_, _>>()?,
        })
    }

    fn row(&self, r: usize) -> Vec<f64> {
        self.values[r * self.cols..(r + 1) * self.cols].to_vec()
    }

    fn column(&self, c: usize) -> Vec<f64> {
        (0..self.rows)
            .map(|r| self.values[r * self.cols + c])
            .collect()
    }
}

/// How the x variables lie in `known_x`, which `new_x` has to follow.
#[derive(Clone, Copy, PartialEq)]
enum Variables {
    /// One variable, in an array the shape of `known_y`.
    One,
    /// `known_y` is a column and each column a variable.
    Columns,
    /// `known_y` is a row and each row a variable.
    Rows,
}

/// `known_y` and `known_x` as the four functions read them.
struct Known {
    y: Numbers,
    x: Vec<Vec<f64>>,
    variables: Variables,
}

fn given<'x, 'a, 'b>(
    args: &'x [ArgumentHandle<'a, 'b>],
    index: usize,
) -> Option<&'x ArgumentHandle<'a, 'b>> {
    args.get(index).filter(|arg| !arg.is_skipped())
}

/// A yes/no argument; one left out is `default`.
fn flag(args: &[ArgumentHandle<'_, '_>], index: usize, default: bool) -> Result<bool, ExcelError> {
    match given(args, index) {
        Some(arg) => logical_arg(arg),
        None => Ok(default),
    }
}

impl Known {
    fn of(args: &[ArgumentHandle<'_, '_>]) -> Result<Self, ExcelError> {
        let y = args[0].value()?;
        let Some(x) = given(args, 1) else {
            let y = Numbers::of(y)?;
            let count = y.values.len();
            return Ok(Self {
                y,
                x: vec![(1..=count).map(|i| i as f64).collect()],
                variables: Variables::One,
            });
        };
        let x = x.value()?;
        let variables = match (shape(&y), shape(&x)) {
            (y, x) if y == x => Variables::One,
            ((rows, 1), (x_rows, _)) if rows == x_rows => Variables::Columns,
            ((1, cols), (_, x_cols)) if cols == x_cols => Variables::Rows,
            _ => return Err(ExcelError::new_ref()),
        };
        let (y, x) = (Numbers::of(y)?, Numbers::of(x)?);
        let x = match variables {
            Variables::One => vec![x.values],
            Variables::Columns => (0..x.cols).map(|c| x.column(c)).collect(),
            Variables::Rows => (0..x.rows).map(|r| x.row(r)).collect(),
        };
        Ok(Self { y, x, variables })
    }

    /// The logarithms of y, for the exponential fits. A y that has none is `#NUM!`.
    fn ln_y(&self) -> Result<Vec<f64>, ExcelError> {
        if self.y.values.iter().any(|y| *y <= 0.0) {
            return Err(ExcelError::new_num());
        }
        Ok(self.y.values.iter().map(|y| y.ln()).collect())
    }
}

/// The rows and columns of an argument, before its cells are read: arrays that do not fit each other
/// are `#REF!` whatever is in them.
fn shape(argument: &CalcValue<'_>) -> (usize, usize) {
    match argument {
        CalcValue::Range(view) => view.dims(),
        CalcValue::Scalar(LiteralValue::Array(rows)) => {
            (rows.len(), rows.first().map_or(0, Vec::len))
        }
        _ => (1, 1),
    }
}

/// A Householder reflection of a column from `row` down: what it leaves in that row, and the vector
/// (its first item 1) and factor that carry it out on another column.
struct Reflection {
    row: usize,
    left: f64,
    factor: f64,
    vector: Vec<f64>,
}

impl Reflection {
    /// `None` for a column with nothing in it from `row` down.
    fn of(column: &[f64], row: usize) -> Option<Self> {
        let (head, rest) = (column[row], &column[row + 1..]);
        let norm = head.hypot(sum_of_squares(rest).sqrt());
        if norm == 0.0 {
            return None;
        }
        let left = -norm.copysign(head);
        let mut vector = Vec::with_capacity(rest.len() + 1);
        vector.push(1.0);
        vector.extend(rest.iter().map(|v| v / (head - left)));
        Some(Self {
            row,
            left,
            factor: (left - head) / left,
            vector,
        })
    }

    fn apply(&self, column: &mut [f64]) {
        let column = &mut column[self.row..];
        let along: f64 = self.vector.iter().zip(&*column).map(|(v, c)| v * c).sum();
        let along = along * self.factor;
        for (c, v) in column.iter_mut().zip(&self.vector) {
            *c -= along * v;
        }
    }
}

fn sum_of_squares(values: &[f64]) -> f64 {
    values.iter().map(|v| v * v).sum()
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Takes the mean out of `values` and returns it.
fn centre(values: &mut [f64]) -> f64 {
    let mean = mean(values);
    values.iter_mut().for_each(|v| *v -= mean);
    mean
}

struct Fit {
    /// One for each x variable, 0 for one that was left out.
    slopes: Vec<f64>,
    intercept: f64,
    with_intercept: bool,
    /// The standard errors for a residual of 1: they are these times [`Fit::residual_error`].
    slope_errors: Vec<f64>,
    intercept_error: f64,
    /// The x variables taken, and what is left of the rows after them and the intercept.
    taken: usize,
    freedom: usize,
    explained: f64,
    residual: f64,
}

impl Fit {
    fn new(mut x: Vec<Vec<f64>>, mut y: Vec<f64>, with_intercept: bool) -> Self {
        let rows = y.len();
        let mut x_means = vec![0.0; x.len()];
        let mut y_mean = 0.0;
        if with_intercept {
            for (column, mean) in x.iter_mut().zip(&mut x_means) {
                *mean = centre(column);
            }
            y_mean = centre(&mut y);
        }
        let whole: Vec<f64> = x.iter().map(|column| sum_of_squares(column)).collect();

        // The columns still to take. Two that are equal are told apart by their place in this list,
        // where each one taken changes places with the first; the intercept, taken first of all,
        // stands behind the last variable.
        let mut waiting: Vec<usize> = (0..x.len()).collect();
        let mut row = 0;
        if with_intercept {
            if let Some(ones) = Reflection::of(&vec![1.0; rows], 0) {
                x.iter_mut().for_each(|column| ones.apply(column));
                ones.apply(&mut y);
            }
            row = 1;
            waiting.rotate_left(1);
        }
        let intercepts = row;

        // The variables taken, each with the row its reflection starts from.
        let mut taken: Vec<(usize, usize)> = Vec::new();
        while !waiting.is_empty() && row < rows {
            let (mut place, mut most) = (0, f64::NEG_INFINITY);
            for (i, &variable) in waiting.iter().enumerate() {
                let left = sum_of_squares(&x[variable][row..]);
                if left > most {
                    (place, most) = (i, left);
                }
            }
            let variable = waiting[place];
            waiting[place] = waiting[0];
            waiting.remove(0);
            if most < REDUNDANT * whole[variable] {
                continue;
            }
            // A column with nothing in it has no slope, and still uses up a row, as in Excel.
            if let Some(reflection) = Reflection::of(&x[variable], row) {
                for &other in &waiting {
                    reflection.apply(&mut x[other]);
                }
                reflection.apply(&mut y);
                x[variable][row] = reflection.left;
                taken.push((variable, row));
            }
            row += 1;
        }

        let mut slopes = vec![0.0; x.len()];
        for (i, &(variable, at)) in taken.iter().enumerate().rev() {
            let known: f64 = taken[i + 1..]
                .iter()
                .map(|&(later, _)| x[later][at] * slopes[later])
                .sum();
            slopes[variable] = (y[at] - known) / x[variable][at];
        }

        // The inverse of the triangle the reflections left; a variable's error is its row's length.
        let mut inverse = vec![vec![0.0; taken.len()]; taken.len()];
        for c in 0..taken.len() {
            for i in (0..=c).rev() {
                let (variable, at) = taken[i];
                let known: f64 = (i + 1..=c).map(|q| x[taken[q].0][at] * inverse[q][c]).sum();
                let unit = if i == c { 1.0 } else { 0.0 };
                inverse[i][c] = (unit - known) / x[variable][at];
            }
        }
        let mut slope_errors = vec![0.0; x.len()];
        for (row, &(variable, _)) in inverse.iter().zip(&taken) {
            slope_errors[variable] = sum_of_squares(row).sqrt();
        }
        let at_means: Vec<f64> = (0..taken.len())
            .map(|c| {
                taken
                    .iter()
                    .zip(&inverse)
                    .map(|(&(variable, _), row)| x_means[variable] * row[c])
                    .sum()
            })
            .collect();

        Self {
            intercept: y_mean
                - slopes
                    .iter()
                    .zip(&x_means)
                    .map(|(slope, mean)| slope * mean)
                    .sum::<f64>(),
            slopes,
            with_intercept,
            slope_errors,
            intercept_error: (1.0 / rows as f64 + sum_of_squares(&at_means)).sqrt(),
            taken: row - intercepts,
            freedom: rows - row,
            explained: sum_of_squares(&y[intercepts..row]),
            residual: sum_of_squares(&y[row..]),
        }
    }

    fn at(&self, x: impl Iterator<Item = f64>) -> f64 {
        self.intercept + self.slopes.iter().zip(x).map(|(m, x)| m * x).sum::<f64>()
    }

    /// The standard error of y.
    fn residual_error(&self) -> f64 {
        if self.freedom == 0 {
            0.0
        } else {
            (self.residual / self.freedom as f64).sqrt()
        }
    }

    /// The array `LINEST` answers, and with `coefficient` `exp` `LOGEST`: the last variable's
    /// coefficient first, the intercept last, and with `stats` four rows more, `#N/A` where they
    /// have nothing to say.
    fn answer(&self, stats: bool, coefficient: impl Fn(f64) -> f64) -> LiteralValue {
        let mut rows = vec![
            self.slopes
                .iter()
                .rev()
                .chain([&self.intercept])
                .map(|v| number(coefficient(*v)))
                .collect::<Vec<_>>(),
        ];
        if stats {
            let error = self.residual_error();
            rows.push(
                self.slope_errors
                    .iter()
                    .rev()
                    .map(|e| number(e * error))
                    .chain([if self.with_intercept {
                        number(self.intercept_error * error)
                    } else {
                        not_available()
                    }])
                    .collect(),
            );
            let total = self.explained + self.residual;
            let r_squared = if total == 0.0 {
                1.0
            } else {
                self.explained / total
            };
            // 0 divided by the residual where no variable was taken; no residual is `#NUM!`.
            let f = self.explained
                / self.taken.max(1) as f64
                / (self.residual / self.freedom.max(1) as f64);
            for pair in [
                [number(r_squared), number(error)],
                [number(f), number(self.freedom as f64)],
                [number(self.explained), number(self.residual)],
            ] {
                let mut row = Vec::from(pair);
                row.resize(self.slopes.len() + 1, not_available());
                rows.push(row);
            }
        }
        LiteralValue::Array(rows)
    }
}

fn number(n: f64) -> LiteralValue {
    if n.is_finite() {
        // A slope of nothing comes out as -0, which would show its sign.
        LiteralValue::Number(n + 0.0)
    } else {
        LiteralValue::Error(ExcelError::new_num())
    }
}

fn not_available() -> LiteralValue {
    LiteralValue::Error(ExcelError::new_na())
}

/// `LINEST(known_y, [known_x], [const], [stats])`.
pub(super) fn linest<'b>(args: &[ArgumentHandle<'_, 'b>]) -> Result<CalcValue<'b>, ExcelError> {
    let known = Known::of(args)?;
    let (with_intercept, stats) = (flag(args, 2, true)?, flag(args, 3, false)?);
    let fit = Fit::new(known.x, known.y.values, with_intercept);
    Ok(CalcValue::Scalar(fit.answer(stats, |v| v)))
}

/// `LOGEST(known_y, [known_x], [const], [stats])`. Its errors and sums are those of the logarithms.
pub(super) fn logest<'b>(args: &[ArgumentHandle<'_, 'b>]) -> Result<CalcValue<'b>, ExcelError> {
    let known = Known::of(args)?;
    let (with_intercept, stats) = (flag(args, 2, true)?, flag(args, 3, false)?);
    let ln_y = known.ln_y()?;
    let fit = Fit::new(known.x, ln_y, with_intercept);
    Ok(CalcValue::Scalar(fit.answer(stats, f64::exp)))
}

/// `TREND(known_y, [known_x], [new_x], [const])`.
pub(super) fn trend<'b>(args: &[ArgumentHandle<'_, 'b>]) -> Result<CalcValue<'b>, ExcelError> {
    predict(args, |known| Ok(known.y.values.clone()), |v| v)
}

/// `GROWTH(known_y, [known_x], [new_x], [const])`.
pub(super) fn growth<'b>(args: &[ArgumentHandle<'_, 'b>]) -> Result<CalcValue<'b>, ExcelError> {
    predict(args, Known::ln_y, f64::exp)
}

/// The fit's y for each new x, in the shape of `new_x` for one variable and a line along `known_y`
/// for several; `known_y`'s own shape where `new_x` is left out.
fn predict<'b>(
    args: &[ArgumentHandle<'_, 'b>],
    y: impl Fn(&Known) -> Result<Vec<f64>, ExcelError>,
    answer: impl Fn(f64) -> f64,
) -> Result<CalcValue<'b>, ExcelError> {
    let known = Known::of(args)?;
    let new_x = match given(args, 2) {
        Some(arg) => Some(Numbers::of(arg.value()?)?),
        None => None,
    };
    let with_intercept = flag(args, 3, true)?;
    let count = known.x.len();
    let (rows, cols) = match (&new_x, known.variables) {
        (None, _) => (known.y.rows, known.y.cols),
        (Some(new_x), Variables::One) => (new_x.rows, new_x.cols),
        (Some(new_x), Variables::Columns) if new_x.cols == count => (new_x.rows, 1),
        (Some(new_x), Variables::Rows) if new_x.rows == count => (1, new_x.cols),
        _ => return Err(ExcelError::new_ref()),
    };
    let fit = Fit::new(known.x.clone(), y(&known)?, with_intercept);
    let at = |i: usize| match (&new_x, known.variables) {
        (None, _) => fit.at(known.x.iter().map(|x| x[i])),
        (Some(new_x), Variables::One) => fit.at([new_x.values[i]].into_iter()),
        (Some(new_x), Variables::Columns) => {
            fit.at(new_x.values[i * count..(i + 1) * count].iter().copied())
        }
        (Some(new_x), Variables::Rows) => {
            fit.at((0..count).map(|r| new_x.values[r * new_x.cols + i]))
        }
    };
    Ok(CalcValue::Scalar(LiteralValue::Array(
        (0..rows)
            .map(|r| {
                (0..cols)
                    .map(|c| number(answer(at(r * cols + c))))
                    .collect()
            })
            .collect(),
    )))
}
