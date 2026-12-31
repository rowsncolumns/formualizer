//! The history as evenly spaced points: how Excel reads a `FORECAST.ETS` timeline.
//!
//! Points on the same date are put together by the aggregation, the usual gap is the step (whole
//! calendar months when the dates are), each point goes to the nearest step, and an empty step is
//! filled in. Worked out from Excel's own answers.

use super::num_error;
use formualizer_common::ExcelError;

/// The most of the filled-in history that may have been missing.
const MOST_MISSING: f64 = 0.3;
/// The furthest target, in steps, that is answered.
const FURTHEST: f64 = i32::MAX as f64;
/// A target this close to a step, in steps, is on it.
const ON_A_STEP: f64 = 1e-5;
/// Excel's last date, 31 December 9999.
const LAST_DATE: f64 = 2_958_465.0;

/// How points on the same date become one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Aggregation {
    Average,
    Count,
    Max,
    Median,
    Min,
    Sum,
}

impl Aggregation {
    /// The `aggregation` argument, 1 to 7. COUNT and COUNTA are the same here: only numbers get
    /// this far.
    pub(super) fn of(number: f64) -> Option<Self> {
        Some(match number {
            1.0 => Self::Average,
            2.0 | 3.0 => Self::Count,
            4.0 => Self::Max,
            5.0 => Self::Median,
            6.0 => Self::Min,
            7.0 => Self::Sum,
            _ => return None,
        })
    }

    fn of_values(self, values: &mut [f64]) -> f64 {
        let count = values.len() as f64;
        match self {
            Self::Average => values.iter().sum::<f64>() / count,
            Self::Count => count,
            Self::Max => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            Self::Min => values.iter().copied().fold(f64::INFINITY, f64::min),
            Self::Sum => values.iter().sum(),
            Self::Median => {
                values.sort_by(f64::total_cmp);
                let half = values.len() / 2;
                if values.len() % 2 == 1 {
                    values[half]
                } else {
                    (values[half - 1] + values[half]) / 2.0
                }
            }
        }
    }
}

/// The history, one value a step.
#[derive(Debug)]
pub(super) struct Timeline {
    pub(super) values: Vec<f64>,
    /// The gap between two points that Excel reports, in days.
    pub(super) step: f64,
    /// The step in calendar months, for a history kept by the month, quarter or year.
    months: Option<i64>,
    last: f64,
}

impl Timeline {
    /// The history of `points` (date, value), which may be in any order.
    pub(super) fn of(
        mut points: Vec<(f64, f64)>,
        fill_in: bool,
        aggregation: Aggregation,
    ) -> Result<Self, ExcelError> {
        for point in &mut points {
            point.0 = to_ten_decimals(point.0);
        }
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut dates = Vec::with_capacity(points.len());
        let mut values = Vec::with_capacity(points.len());
        for same in points.chunk_by(|a, b| a.0 == b.0) {
            let mut here: Vec<f64> = same.iter().map(|p| p.1).collect();
            dates.push(same[0].0);
            values.push(aggregation.of_values(&mut here));
        }
        if dates.len() < 2 {
            return Err(num_error());
        }
        let gaps: Vec<f64> = dates.windows(2).map(|w| w[1] - w[0]).collect();
        let rounding = 4.0 * f64::EPSILON * dates[0].abs().max(dates[dates.len() - 1].abs());
        let by_month = calendar_months(&dates, &gaps);
        let step = match &by_month {
            Some(by_month) => by_month.step,
            None => usual_gap(&gaps, rounding, false),
        };
        // Excel steps by the calendar over single months and over whole quarters. Any other number
        // of months it counts in days.
        let months = by_month
            .as_ref()
            .map(|m| m.months)
            .filter(|months| *months == 1 || months % 3 == 0);
        let slots = match (by_month, months) {
            (Some(by_month), Some(_)) => by_month.slots,
            _ => slots_of(&dates, step),
        };
        let last_slot = slots[slots.len() - 1];
        let used = 1 + slots.windows(2).filter(|w| w[0] != w[1]).count();
        let steps = last_slot + 1.0;
        if !steps.is_finite() || steps - used as f64 > MOST_MISSING * steps + 1e-9 {
            return Err(num_error());
        }
        Ok(Self {
            values: filled(&slots, &values, steps as usize, fill_in),
            step,
            months,
            last: dates[dates.len() - 1],
        })
    }

    /// Where `target` lies, in steps after the last point: whole steps, and the part of a step
    /// beyond them. Both are negative for a date inside the history; `None` is a date before it, or
    /// too far away.
    pub(super) fn steps_to(&self, target: f64) -> Option<(f64, f64)> {
        let target = to_ten_decimals(target);
        let (whole, rest) = match self.months {
            None => {
                let steps = (target - self.last) / self.step;
                let near = steps.round();
                let steps = if (steps - near).abs() < ON_A_STEP {
                    near
                } else {
                    steps
                };
                (steps.trunc(), steps.fract())
            }
            Some(months) => {
                if !(0.0..=LAST_DATE + 1.0).contains(&target) {
                    return None;
                }
                let at = |h: i64| self.month_after(h * months);
                let (from, to) = (Day::of(self.last), Day::of(target));
                let mut h = (to.month_number() - from.month_number()) / months;
                while at(h + 1) <= target {
                    h += 1;
                }
                while at(h) > target {
                    h -= 1;
                }
                // `h` is the step at or before the target; inside the history the parts of a step
                // are counted back from the step after it.
                let (here, next) = (at(h), at(h + 1));
                if target == here {
                    (h as f64, 0.0)
                } else if h >= 0 {
                    (h as f64, (target - here) / (next - here))
                } else {
                    ((h + 1) as f64, (target - next) / (next - here))
                }
            }
        };
        (whole > -(self.values.len() as f64) && whole <= FURTHEST).then_some((whole, rest))
    }

    /// The last date moved on by so many months. A day the month lacks runs on into the next one, as
    /// 31 January and a month is 3 March.
    fn month_after(&self, months: i64) -> f64 {
        let day = Day::of(self.last);
        let number = day.month_number() + months;
        Day {
            year: number.div_euclid(12),
            month: number.rem_euclid(12) + 1,
            day: 1,
        }
        .serial()
            + (day.day - 1) as f64
    }
}

struct ByMonth {
    months: i64,
    step: f64,
    slots: Vec<f64>,
}

/// The history as calendar months, when its dates are whole months apart.
fn calendar_months(dates: &[f64], gaps: &[f64]) -> Option<ByMonth> {
    let whole = |d: &f64| d.fract() == 0.0 && (1.0..=LAST_DATE).contains(d);
    if !dates.iter().all(whole) || gaps.iter().any(|g| *g < 28.0) {
        return None;
    }
    let days: Vec<Day> = dates.iter().map(|d| Day::of(*d)).collect();
    let numbers: Vec<i64> = days.iter().map(Day::month_number).collect();
    let months = numbers.windows(2).fold(0, |g, w| gcd(g, w[1] - w[0]));
    if months == 0 {
        return None;
    }
    let last = days[days.len() - 1];
    let in_place = dates.iter().zip(&numbers).all(|(date, number)| {
        let mut there = Day {
            year: number.div_euclid(12),
            month: number.rem_euclid(12) + 1,
            day: 1,
        };
        there.day = last.day.min(there.days_in_month());
        (there.serial() - date).abs() <= 3.0
    });
    if !in_place {
        return None;
    }
    let one_step: Vec<f64> = numbers
        .windows(2)
        .zip(gaps)
        .filter(|(w, _)| w[1] - w[0] == months)
        .map(|(_, gap)| *gap)
        .collect();
    let gaps = if one_step.is_empty() { gaps } else { &one_step };
    Some(ByMonth {
        months,
        step: usual_gap(gaps, 0.0, months > 1),
        slots: numbers
            .iter()
            .map(|n| ((n - numbers[0]) / months) as f64)
            .collect(),
    })
}

/// The gap found most often, the smallest of several. Gaps that differ by the `rounding` of the
/// dates are one, the first of them. With `or_smallest`, only a gap found in more than half of the
/// places counts, and otherwise it is the smallest there is.
fn usual_gap(gaps: &[f64], rounding: f64, or_smallest: bool) -> f64 {
    let mut sorted: Vec<(f64, usize)> = gaps.iter().copied().zip(0..).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best = (0, sorted[0].0);
    for same in sorted.chunk_by(|a, b| b.0 - a.0 <= rounding) {
        if same.len() > best.0 {
            let first = same.iter().map(|(_, at)| *at).min().unwrap_or(0);
            best = (same.len(), gaps[first]);
        }
    }
    if or_smallest && best.0 * 2 <= gaps.len() {
        sorted[0].0
    } else {
        best.1
    }
}

/// A date as Excel takes it here, to a hundred-thousandth of a second.
fn to_ten_decimals(date: f64) -> f64 {
    let rounded = (date * 1e10).round() / 1e10;
    if rounded.is_finite() { rounded } else { date }
}

/// The step each date goes to, the first at 0. The steps lie where most dates do (where the last
/// one does, of several such places), and a date half-way goes to the later step.
fn slots_of(dates: &[f64], step: f64) -> Vec<f64> {
    let places: Vec<f64> = dates.iter().map(|d| (d - dates[0]) / step).collect();
    let phase = |place: f64| {
        let part = (place.fract() * 1e6).round();
        if part == 1e6 { 0.0 } else { part }
    };
    let mut phases: Vec<f64> = places.iter().map(|p| phase(*p)).collect();
    let of_last = phases[phases.len() - 1];
    phases.sort_by(f64::total_cmp);
    let mut best = (0, of_last);
    for same in phases.chunk_by(|a, b| a == b) {
        if same.len() > best.0 || (same.len() == best.0 && same[0] == of_last) {
            best = (same.len(), same[0]);
        }
    }
    let start = best.1 / 1e6;
    let slots: Vec<f64> = places
        .iter()
        .map(|p| (p - start + 0.5 + 1e-9).floor())
        .collect();
    let first = slots[0];
    slots.into_iter().map(|s| s - first).collect()
}

/// One value a step: the average of those that went to one step, and for a step without any the
/// straight line between its neighbours, or 0.
fn filled(slots: &[f64], values: &[f64], steps: usize, fill_in: bool) -> Vec<f64> {
    let mut out = vec![0.0; steps];
    let mut before: Option<(usize, f64)> = None;
    let mut from = 0;
    for same in slots.chunk_by(|a, b| a == b) {
        let slot = same[0] as usize;
        let here = values[from..from + same.len()].iter().sum::<f64>() / same.len() as f64;
        from += same.len();
        if let Some((prior, value)) = before.filter(|_| fill_in) {
            for (missing, out) in out.iter_mut().enumerate().take(slot).skip(prior + 1) {
                *out = value + (here - value) * (missing - prior) as f64 / (slot - prior) as f64;
            }
        }
        out[slot] = here;
        before = Some((slot, here));
    }
    out
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// A date of the 1900 date system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Day {
    year: i64,
    /// 1 to 12.
    month: i64,
    day: i64,
}

/// 30 December 1899, in days from 1 March of the year 0.
const SERIAL_ZERO: i64 = 693_899;

impl Day {
    fn of(serial: f64) -> Self {
        let serial = serial.floor() as i64;
        // Excel's calendar has a 29 February 1900, so the dates before it are a day further on.
        let days = serial + i64::from(serial < 60) + SERIAL_ZERO;
        let era = days.div_euclid(146_097);
        let of_era = days.rem_euclid(146_097);
        let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let from_march = (5 * of_year + 2) / 153;
        let month = if from_march < 10 {
            from_march + 3
        } else {
            from_march - 9
        };
        Self {
            year: year_of_era + era * 400 + i64::from(month <= 2),
            month,
            day: of_year - (153 * from_march + 2) / 5 + 1,
        }
    }

    fn serial(&self) -> f64 {
        let year = self.year - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let from_march = (self.month + 9) % 12;
        let of_year = (153 * from_march + 2) / 5 + self.day - 1;
        let of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + of_year;
        let serial = era * 146_097 + of_era - SERIAL_ZERO;
        (serial - i64::from(serial <= 60)) as f64
    }

    /// Months from the year 0.
    fn month_number(&self) -> i64 {
        self.year * 12 + self.month - 1
    }

    fn days_in_month(&self) -> i64 {
        match self.month {
            4 | 6 | 9 | 11 => 30,
            2 if self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0) => 29,
            2 => 28,
            _ => 31,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_excels() {
        for (serial, year, month, day) in [
            (1.0, 1900, 1, 1),
            (59.0, 1900, 2, 28),
            (61.0, 1900, 3, 1),
            (44_197.0, 2021, 1, 1),
            (45_351.0, 2024, 2, 29),
            (LAST_DATE, 9999, 12, 31),
        ] {
            let date = Day { year, month, day };
            assert_eq!(Day::of(serial), date);
            assert_eq!(date.serial(), serial);
        }
    }

    #[test]
    fn a_date_before_the_history_or_too_far_ahead_has_no_place() {
        let points = (1..=6).map(|i| (i as f64, 1.0)).collect();
        let timeline = Timeline::of(points, true, Aggregation::Average).unwrap();
        assert_eq!(timeline.steps_to(6.5), Some((0.0, 0.5)));
        assert_eq!(timeline.steps_to(5.5), Some((0.0, -0.5)));
        assert_eq!(timeline.steps_to(0.5), Some((-5.0, -0.5)));
        assert_eq!(timeline.steps_to(0.0), None);
        assert_eq!(timeline.steps_to(1e15), None);
    }
}
