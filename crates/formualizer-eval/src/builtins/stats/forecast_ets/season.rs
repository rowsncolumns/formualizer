//! The season of a history nobody named one for.
//!
//! As Microsoft describes its forecasting: the strongest frequencies of the history without its
//! trend, each made exact by how well the history repeats at that distance. How Excel weighs one
//! frequency against another is not published; the bounds here are the ones that agree with most
//! of its answers (about nine in ten over made-up series chosen to be hard, all but every one where
//! one season stands out).

use super::smoothing::slope;

/// The longest season looked for: the hours of a year.
const LONGEST: usize = 8760;
/// How many of the last points are looked at.
const MOST_POINTS: usize = 1 << 17;
/// How many frequencies are looked at.
const STRONGEST: usize = 3;
/// A frequency stands out when it is this much stronger than the next.
const STANDS_OUT: f64 = 1.85;
/// A season shorter than this is taken only from a frequency that stands out.
const SHORT: usize = 6;

struct Candidate {
    period: usize,
    /// How well the history repeats after so many steps, up to 1.
    repeats: f64,
    power: f64,
    strongest: bool,
    /// The period of the frequency itself, to the nearest step.
    nearest: usize,
}

/// The number of steps after which `values` repeat themselves; `None` when they do not.
pub(super) fn season_of(values: &[f64]) -> Option<usize> {
    let values = &values[values.len().saturating_sub(MOST_POINTS)..];
    let points = values.len();
    if points < 4 {
        return None;
    }
    let count = points as f64;
    let trend = slope(values.iter().copied());
    let mean = values.iter().sum::<f64>() / count;
    let middle = (count - 1.0) / 2.0;
    let mut rest: Vec<f64> = values
        .iter()
        .enumerate()
        .map(|(at, value)| value - mean - trend * (at as f64 - middle))
        .collect();
    let deviation = (rest.iter().map(|v| v * v).sum::<f64>() / count).sqrt();
    let size = values.iter().fold(0.0, |size: f64, v| size.max(v.abs()));
    if deviation.is_nan() || deviation <= 1e-9 * size {
        return None;
    }
    rest.iter_mut().for_each(|v| *v /= deviation);

    let power = power_of(&rest);
    let peaks = peaks_of(&power);
    let longest = (2 * points / 5).clamp(2, LONGEST);
    let repeats = Repeats::of(&rest, longest);
    let candidates: Vec<Candidate> = peaks
        .iter()
        .enumerate()
        .filter(|(_, cycles)| **cycles >= 3)
        .filter_map(|(rank, cycles)| {
            let cycles_f = *cycles as f64;
            let nearest = (count / cycles_f - 0.5 - 1e-9).ceil() as usize;
            let from = ((count / (cycles_f + 0.75) - 1e-9).ceil() as usize).max(2);
            let to = ((count / (cycles_f - 0.75) + 1e-9).floor() as usize).min(longest);
            let period = if from <= to {
                (from + 1..=to).fold(from, |best, period| {
                    let better = repeats.after(period) > repeats.after(best) + 1e-9;
                    if better { period } else { best }
                })
            } else if (2..=longest).contains(&nearest) {
                nearest
            } else {
                return None;
            };
            Some(Candidate {
                period,
                repeats: repeats.after(period),
                power: power[*cycles],
                strongest: rank == 0,
                nearest,
            })
        })
        .collect();

    let first = candidates.first()?;
    let best = candidates.iter().fold(first, |best, one| {
        if one.repeats > best.repeats + 1e-9 {
            one
        } else {
            best
        }
    });
    let stands_out = peaks.len() == 1 || power[peaks[0]] > STANDS_OUT * power[peaks[1]];
    if !stands_out {
        return (best.period >= SHORT && best.repeats > 0.4).then_some(best.period);
    }
    if !first.strongest {
        return None;
    }
    let better = best.power > 0.45 * first.power
        && best.repeats > 2.0 * first.repeats.max(1e-9)
        && best.period > first.period
        && best.period >= SHORT;
    Some(if better {
        best.period
    } else if first.period < SHORT {
        first.nearest
    } else {
        first.period
    })
}

/// The numbers of cycles whose power is not below their neighbours', strongest first.
fn peaks_of(power: &[f64]) -> Vec<usize> {
    let last = power.len() - 1;
    let mut peaks: Vec<usize> = (1..=last)
        .filter(|&k| {
            (k == 1 || power[k] >= power[k - 1]) && (k == last || power[k] >= power[k + 1])
        })
        .collect();
    let mut strongest = Vec::with_capacity(STRONGEST);
    while strongest.len() < STRONGEST && !peaks.is_empty() {
        let at = (1..peaks.len()).fold(0, |best, at| {
            // Two that differ by their rounding alone are equal, and the first is taken.
            if power[peaks[at]] > power[peaks[best]] * (1.0 + 1e-9) {
                at
            } else {
                best
            }
        });
        strongest.push(peaks.remove(at));
    }
    strongest
}

/// How well a history repeats: Pearson's correlation of the history with itself, moved.
struct Repeats {
    /// The sum of each value times the one so many steps later.
    products: Vec<f64>,
    /// The sums of the values, and of their squares, before each point.
    sums: Vec<(f64, f64)>,
}

impl Repeats {
    fn of(values: &[f64], longest: usize) -> Self {
        let mut wave = Wave::zero((values.len() + longest + 1).next_power_of_two());
        wave.re[..values.len()].copy_from_slice(values);
        wave.transform();
        for (re, im) in wave.re.iter_mut().zip(&mut wave.im) {
            (*re, *im) = (*re * *re + *im * *im, 0.0);
        }
        // The power is even, so its transform is its inverse but for the size.
        wave.transform();
        let size = wave.re.len() as f64;
        let mut sums = Vec::with_capacity(values.len() + 1);
        let mut so_far = (0.0, 0.0);
        sums.push(so_far);
        for value in values {
            so_far = (so_far.0 + value, so_far.1 + value * value);
            sums.push(so_far);
        }
        Self {
            products: wave.re[..=longest].iter().map(|v| v / size).collect(),
            sums,
        }
    }

    fn after(&self, steps: usize) -> f64 {
        let points = self.sums.len() - 1;
        let count = (points - steps) as f64;
        let of = |from: usize, to: usize| {
            let (sum, squares) = (
                self.sums[to].0 - self.sums[from].0,
                self.sums[to].1 - self.sums[from].1,
            );
            (sum, squares - sum * sum / count)
        };
        let (early, early_spread) = of(0, points - steps);
        let (late, late_spread) = of(steps, points);
        let spread = early_spread * late_spread;
        if early_spread <= 1e-12 || late_spread <= 1e-12 {
            0.0
        } else {
            (self.products[steps] - early * late / count) / spread.sqrt()
        }
    }
}

/// The power of 0, 1, 2 … cycles over the whole of `values`, whatever their number (Bluestein's way
/// of a Fourier transform of any length).
fn power_of(values: &[f64]) -> Vec<f64> {
    let points = values.len();
    let size = (2 * points).next_power_of_two();
    // e^(iπj²/n), the square taken modulo 2n to keep the angle small.
    let turn = |at: usize| {
        let square = (at as u64 * at as u64) % (2 * points as u64);
        (std::f64::consts::PI * square as f64 / points as f64).sin_cos()
    };
    let mut wave = Wave::zero(size);
    let mut turns = Wave::zero(size);
    for (at, value) in values.iter().enumerate() {
        let (sin, cos) = turn(at);
        (wave.re[at], wave.im[at]) = (value * cos, -value * sin);
        (turns.re[at], turns.im[at]) = (cos, sin);
        if at > 0 {
            (turns.re[size - at], turns.im[size - at]) = (cos, sin);
        }
    }
    wave.transform();
    turns.transform();
    for at in 0..size {
        let (re, im) = (wave.re[at], wave.im[at]);
        let (by_re, by_im) = (turns.re[at], turns.im[at]);
        // The conjugate of the product: transformed once more it is the inverse, conjugated.
        (wave.re[at], wave.im[at]) = (re * by_re - im * by_im, -(re * by_im + im * by_re));
    }
    wave.transform();
    let scale = 1.0 / (size as f64 * size as f64);
    (0..=points / 2)
        .map(|k| (wave.re[k] * wave.re[k] + wave.im[k] * wave.im[k]) * scale)
        .collect()
}

/// Complex numbers, a power of two of them.
struct Wave {
    re: Vec<f64>,
    im: Vec<f64>,
}

impl Wave {
    fn zero(size: usize) -> Self {
        Self {
            re: vec![0.0; size],
            im: vec![0.0; size],
        }
    }

    /// The Fourier transform, in place.
    fn transform(&mut self) {
        let size = self.re.len();
        let shift = usize::BITS - size.trailing_zeros();
        for at in 1..size {
            let to = at.reverse_bits() >> shift;
            if at < to {
                self.re.swap(at, to);
                self.im.swap(at, to);
            }
        }
        let turns: Vec<(f64, f64)> = (0..size / 2)
            .map(|at| (-2.0 * std::f64::consts::PI * at as f64 / size as f64).sin_cos())
            .collect();
        let mut half = 1;
        while half < size {
            let every = size / (2 * half);
            for from in (0..size).step_by(2 * half) {
                for at in 0..half {
                    let (sin, cos) = turns[at * every];
                    let (one, other) = (from + at, from + at + half);
                    let re = self.re[other] * cos - self.im[other] * sin;
                    let im = self.re[other] * sin + self.im[other] * cos;
                    self.re[other] = self.re[one] - re;
                    self.im[other] = self.im[one] - im;
                    self.re[one] += re;
                    self.im[one] += im;
                }
            }
            half *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_power_is_that_of_a_plain_transform() {
        for points in [4usize, 7, 12, 45] {
            let values: Vec<f64> = (0..points).map(|i| ((i * i * 7 + 3) % 11) as f64).collect();
            for (k, power) in power_of(&values).into_iter().enumerate() {
                let (mut re, mut im) = (0.0, 0.0);
                for (at, value) in values.iter().enumerate() {
                    let angle = 2.0 * std::f64::consts::PI * (k * at) as f64 / points as f64;
                    re += value * angle.cos();
                    im += value * angle.sin();
                }
                let plain = re * re + im * im;
                assert!((power - plain).abs() < 1e-9 * (1.0 + plain), "{points} {k}");
            }
        }
    }

    #[test]
    fn a_history_repeats_exactly_after_its_season() {
        let values: Vec<f64> = (0..40).map(|i| [3.0, 9.0, 4.0, 1.0, 7.0][i % 5]).collect();
        let repeats = Repeats::of(&values, 16);
        assert!((repeats.after(5) - 1.0).abs() < 1e-12);
        assert!((repeats.after(10) - 1.0).abs() < 1e-12);
        assert!(repeats.after(3) < 0.9);
    }
}
