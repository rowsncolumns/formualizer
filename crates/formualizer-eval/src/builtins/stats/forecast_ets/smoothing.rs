//! Additive exponential smoothing ("AAA") as Excel fits it.
//!
//! Excel tries a fixed list of smoothing parameters, not an optimizer: each is run over the history,
//! the last part of which it has to forecast from what came before, and the one with the smallest
//! squared error is the model. The list, the starting state, the part held out and what happens to
//! a trend that turned at the end were worked out from about eight thousand of Excel's answers,
//! which they give to the last digits.

/// A history this short is judged on its one-step forecasts alone.
const SHORT: usize = 10;
/// The parameter that stands for "hardly moves".
const LEAST: f64 = 0.001;
/// What Excel reports for the seasonal parameter of a model without a season.
const NO_SEASON: f64 = f64::EPSILON;

/// A trend whose standard deviation is a larger part of its mean than this is no trend. Of the 196
/// asked about, the highest carried on is at 0.887 and the lowest dropped at 0.908.
const STEADY: f64 = 0.9;

/// The smoothing parameters of the level, the trend and the season, in the order Excel tries them:
/// the first of several equally good ones is taken.
#[rustfmt::skip]
const PARAMETERS: [[f64; 3]; 39] = [
    // What a season that repeats exactly is said to have: every set fits it, and this is the first.
    [0.751, LEAST, LEAST],
    // The trend at rest, the other two sharing one.
    [0.9, LEAST, 0.099], [0.75, LEAST, 0.249], [0.5, LEAST, 0.499], [0.25, LEAST, 0.749], [0.1, LEAST, 0.899],
    // The level alone, as in the first.
    [0.126, LEAST, LEAST], [0.251, LEAST, LEAST], [0.501, LEAST, LEAST],
    // The trend following as fast as it may.
    [0.126, 0.125, LEAST], [0.251, 0.25, LEAST], [0.501, 0.5, LEAST], [0.751, 0.75, LEAST],
    // The season alone.
    [0.002, LEAST, 0.125], [0.002, LEAST, 0.25], [0.002, LEAST, 0.5], [0.002, LEAST, 0.75],
    // The level following at once.
    [0.998, 0.099, LEAST], [0.998, 0.249, LEAST], [0.998, 0.499, LEAST], [0.998, 0.749, LEAST], [0.998, 0.899, LEAST],
    // As the first five, the trend following.
    [0.9, 0.899, 0.099], [0.75, 0.749, 0.249], [0.5, 0.499, 0.499], [0.25, 0.249, 0.749], [0.1, 0.099, 0.899],
    // Inside.
    [0.5, 0.25, 0.25],
    [0.666667, 0.166667, 0.166667], [0.666667, 0.5, 0.166667], [0.333333, 0.166667, 0.5], [0.333333, 0.166667, 0.166667],
    [0.833333, 0.0833333, 0.0833333], [0.833333, 0.75, 0.0833333], [0.166667, 0.0833333, 0.75], [0.166667, 0.0833333, 0.0833333],
    [0.251, LEAST, 0.25], [0.5, 0.25, LEAST], [0.251, 0.25, 0.25],
];

/// The levels Excel tries only for a history with a season.
const WITH_SEASON_ONLY: [f64; 3] = [0.251, 0.501, 0.751];

/// Where a run stands: before the first point, or after the last one it was given.
#[derive(Clone, Debug)]
struct State {
    level: f64,
    trend: f64,
    /// One value a step of the season; a single 0 without one.
    season: Vec<f64>,
}

impl State {
    /// Takes in the point `at` and answers how far its forecast was off.
    fn take(&mut self, at: usize, value: f64, [alpha, beta, gamma]: [f64; 3]) -> f64 {
        let slot = at % self.season.len();
        let error = value - (self.level + self.trend + self.season[slot]);
        self.level += self.trend + alpha * error;
        self.trend += beta * error;
        self.season[slot] += gamma * error;
        error
    }
}

/// The model of a history.
#[derive(Debug)]
pub(super) struct Smoothed {
    points: usize,
    end: State,
    /// The parameters as Excel reports them, and as they spread the confidence interval.
    pub(super) parameters: [f64; 3],
    /// The root mean square of every one-step error.
    spread: f64,
    pub(super) accuracy: Accuracy,
}

/// How far the one-step forecasts of the last part of the history were off.
#[derive(Debug)]
pub(super) struct Accuracy {
    pub(super) mase: f64,
    pub(super) smape: f64,
    pub(super) mae: f64,
    pub(super) rmse: f64,
}

/// How many of the last points are held out: two seasons or a fifth of them, at least ten, but
/// never more than two fifths.
fn held_out(points: usize, period: usize) -> usize {
    (2 * points / 5).min(10.max(2 * period).max(points / 5))
}

/// The slope of the line through evenly spaced values.
pub(super) fn slope(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len() as f64;
    if count < 2.0 {
        return 0.0;
    }
    let middle = (count - 1.0) / 2.0;
    let across: f64 = values
        .enumerate()
        .map(|(at, value)| (at as f64 - middle) * value)
        .sum();
    across / (count * (count * count - 1.0) / 12.0)
}

/// A history shorter than three and a half seasons, carried on by repeating its first season along
/// its trend. Excel fits a short history on this, and nothing else sees the points put in.
fn carried_on(values: &[f64], period: usize) -> Vec<f64> {
    let cycle = period.max(2);
    let wanted = (7 * cycle).div_ceil(2);
    let mut out = values.to_vec();
    if values.len() < wanted {
        let a_cycle = if period < 2 {
            2.0 * slope(values.iter().copied())
        } else {
            let slopes = (0..period).map(|at| slope(values[at..].iter().copied().step_by(period)));
            slopes.sum::<f64>() / period as f64
        };
        out.extend(
            (values.len()..wanted).map(|at| values[at % cycle] + (at / cycle) as f64 * a_cycle),
        );
    }
    out
}

/// The state before the first point: the season from how the first five seasons lie against their
/// moving average, the trend from the line through what is left of the history without it.
fn start(values: &[f64], period: usize) -> State {
    let mut season = vec![0.0; period];
    if period > 1 {
        let window = 2 * period;
        let ahead = period / 2 - 1;
        let mut times = vec![0u32; period];
        let mut sum: f64 = values[..window].iter().sum();
        for from in 0..values.len().min(5 * period) - window {
            let at = from + ahead;
            season[at % period] += values[at] - sum / window as f64;
            times[at % period] += 1;
            sum += values[from + window] - values[from];
        }
        for (value, times) in season.iter_mut().zip(times) {
            *value /= f64::from(times);
        }
        let mean = season.iter().sum::<f64>() / period as f64;
        season.iter_mut().for_each(|value| *value -= mean);
    }
    let trend = slope(
        values
            .iter()
            .enumerate()
            .map(|(at, value)| value - season[at % period]),
    );
    State {
        level: values[0] - trend - season[0],
        trend,
        season,
    }
}

/// The squared error of one set of parameters: of the one-step forecasts up to the part held out,
/// and of the forecasts of that part from there.
fn squared_error(values: &[f64], mut state: State, parameters: [f64; 3], held_out: usize) -> f64 {
    let (seen, ahead) = values.split_at(values.len() - held_out);
    let mut sum = 0.0;
    for (at, value) in seen.iter().enumerate() {
        sum += state.take(at, *value, parameters).powi(2);
    }
    for (step, value) in ahead.iter().enumerate() {
        let slot = (seen.len() + step) % state.season.len();
        let forecast = state.level + (step + 1) as f64 * state.trend + state.season[slot];
        sum += (value - forecast).powi(2);
    }
    sum
}

impl Smoothed {
    /// The model of `values`, at least two, with a season of `period` steps (0 or 1 is none). A
    /// history of which seven tenths do not outlast the season is fitted without it.
    pub(super) fn fit(values: &[f64], period: usize) -> Self {
        let points = values.len();
        let too_few = 7 * points / 10 <= period;
        let period = if too_few { 1 } else { period.max(1) };

        let fitted_on = carried_on(values, period);
        let start = start(&fitted_on, period);
        let held = if fitted_on.len() <= SHORT {
            0
        } else {
            held_out(fitted_on.len(), period)
        };
        // An exact history leaves nothing but the rounding of its own size.
        let nothing = fitted_on.iter().map(|v| v * v).sum::<f64>() * 1e-24;
        let mut best = (f64::INFINITY, PARAMETERS[0]);
        for [alpha, beta, gamma] in PARAMETERS {
            if period == 1 && WITH_SEASON_ONLY.contains(&alpha) {
                continue;
            }
            let parameters = [alpha, beta, if period > 1 { gamma } else { 0.0 }];
            let error = squared_error(&fitted_on, start.clone(), parameters, held);
            if error < best.0 * (1.0 - 1e-9) - nothing {
                best = (error, parameters);
            }
        }
        let parameters = best.1;

        let mut state = start.clone();
        let mut errors = Vec::with_capacity(points);
        let mut trends = Vec::with_capacity(points);
        for (at, value) in values.iter().enumerate() {
            errors.push(state.take(at, *value, parameters));
            trends.push(state.trend);
        }

        let judged = if points <= SHORT {
            points
        } else {
            held_out(points, period)
        };
        let accuracy = Accuracy::of(values, &errors, judged);
        let spread = (errors.iter().map(|e| e * e).sum::<f64>() / points as f64).sqrt();

        let mut reported = parameters;
        if period == 1 {
            reported[2] = NO_SEASON;
        }
        // A trend that did not hold over the last half is not carried on: the forecast starts from
        // the last point with the trend of the whole history.
        let size = values.iter().fold(0.0, |size: f64, v| size.max(v.abs()));
        let lately = &trends[points - judged.max(points.div_ceil(2))..];
        let mean = lately.iter().sum::<f64>() / lately.len() as f64;
        let squares: f64 = lately.iter().map(|trend| (trend - mean).powi(2)).sum();
        let deviation = (squares / lately.len() as f64).sqrt();
        if deviation > STEADY * mean.abs() + 1e-9 * size {
            state.level = values[points - 1] - state.season[(points - 1) % period];
            state.trend = start.trend;
            reported[1] = LEAST;
        }
        Self {
            points,
            end: state,
            parameters: reported,
            spread,
            accuracy,
        }
    }

    /// The forecast so many whole steps after the last point. Steps back are counted the same way,
    /// not further than the first point.
    pub(super) fn forecast(&self, steps: f64) -> f64 {
        let slot = (self.points as f64 + steps - 1.0) % self.end.season.len() as f64;
        self.end.level + steps * self.end.trend + self.end.season[slot as usize]
    }

    /// Half the width of the interval that holds the value so many whole steps ahead, for a normal
    /// quantile of 1. Of a part of a step the square lies on the line between its two ends.
    pub(super) fn half_width(&self, steps: f64, part: f64) -> f64 {
        let here = self.variance(steps);
        let variance = if part == 0.0 {
            here
        } else {
            here + (self.variance(steps + 1.0) - here) * part
        };
        self.spread * variance.sqrt()
    }

    /// What one step's variance has grown to: 1 + the sum over the steps j before it of
    /// (alpha + beta·j, and gamma where a season ends)².
    fn variance(&self, steps: f64) -> f64 {
        if steps < 1.0 {
            return 0.0;
        }
        let period = self.end.season.len();
        let [alpha, beta, _] = self.parameters;
        let before = steps - 1.0;
        let sum = before * (before + 1.0) / 2.0;
        let squares = sum * (2.0 * before + 1.0) / 3.0;
        let mut variance =
            1.0 + alpha * alpha * before + 2.0 * alpha * beta * sum + beta * beta * squares;
        if period > 1 {
            let gamma = self.parameters[2];
            let period = period as f64;
            let seasons = (before / period).floor();
            variance += seasons * gamma * (2.0 * alpha + gamma)
                + gamma * beta * period * seasons * (seasons + 1.0);
        }
        variance
    }
}

impl Accuracy {
    fn of(values: &[f64], errors: &[f64], judged: usize) -> Self {
        let first = values.len() - judged;
        // The errors are measured against those of "the same as the last one", over the points
        // before the part judged (over all of them in a short history).
        let compared = if first == 0 { values } else { &values[..first] };
        let changes = compared
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .sum::<f64>();
        let change = changes / (compared.len().max(2) - 1) as f64;
        let count = judged as f64;
        let mut absolute = 0.0;
        let mut squared = 0.0;
        let mut relative = 0.0;
        for (value, error) in values[first..].iter().zip(&errors[first..]) {
            absolute += error.abs();
            squared += error * error;
            let size = value.abs() + (value - error).abs();
            if size > 0.0 {
                relative += 2.0 * error.abs() / size;
            }
        }
        let mae = absolute / count;
        Self {
            mase: if change > 0.0 { mae / change } else { 0.0 },
            smape: relative / count,
            mae,
            rmse: (squared / count).sqrt(),
        }
    }
}
