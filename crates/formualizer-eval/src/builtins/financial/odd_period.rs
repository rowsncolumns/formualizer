//! Bonds whose first or last coupon period is not of the usual length: the arithmetic of
//! `ODDFPRICE`, `ODDFYIELD`, `ODDLPRICE` and `ODDLYIELD`.
//!
//! The formulas are the documented ones. What the documentation leaves open is which dates cut an
//! odd period into periods of the usual length, and there Excel uses two calendars at once:
//!
//! - It **counts** the periods on the coupon calendar, on which a coupon paid on a month's last
//!   day is always paid on a month's last day.
//! - It **measures** them between dates stepped one from the other, which lose a month's end the
//!   first time they pass a shorter month: 31 August, 28 February, 28 August.
//!
//! Every choice below is Excel's own (16.118 for Mac), read from its answers to 2,504 bonds.

use super::bonds::{
    DayCountBasis, coupon_date_back, coupon_days, coupon_days_left, coupon_days_nc, coupon_period,
    days_between, is_last_day_of_month,
};
use chrono::{Datelike, NaiveDate};

/// What every odd-period function is told of the bond beside its dates.
#[derive(Clone, Copy)]
pub(super) struct Terms {
    pub rate: f64,
    pub redemption: f64,
    pub frequency: i32,
    pub basis: DayCountBasis,
}

impl Terms {
    fn coupon(&self) -> f64 {
        100.0 * self.rate / self.frequency as f64
    }

    fn months(&self) -> i32 {
        12 / self.frequency
    }
}

/// The first or the last coupon period of a bond in periods of the usual length.
pub(super) struct FirstPeriod {
    /// From settlement to the first coupon.
    to_coupon: f64,
    /// From issue to the first coupon: what the first coupon pays.
    whole: f64,
    /// From issue to settlement: the interest accrued.
    accrued: f64,
    /// The coupons after the first.
    coupons_after: i32,
}

/// The months from `start` to `end`, whatever their days.
fn months_between(start: &NaiveDate, end: &NaiveDate) -> i32 {
    (end.year() - start.year()) * 12 + end.month() as i32 - start.month() as i32
}

/// `periods` + 1 dates, each `months` after (before) the one before it, from `start` on.
fn stepped(start: NaiveDate, months: i32, periods: usize) -> Vec<NaiveDate> {
    std::iter::successors(Some(start), |date| Some(add_months(date, months)))
        .take(periods + 1)
        .collect()
}

/// `date` `months` later: the same day of the month, or its last where it has no such day.
pub(super) fn add_months(date: &NaiveDate, months: i32) -> NaiveDate {
    let total = date.year() * 12 + date.month0() as i32 + months;
    let (year, month) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    (1..=date.day())
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year, month, day))
        .expect("every month has a first day")
}

/// The days between two dates that end a period. The US 30/360 count takes a month's last day at
/// either end for the 30th, February's too.
pub(super) fn period_days(start: &NaiveDate, end: &NaiveDate, basis: DayCountBasis) -> f64 {
    if !matches!(basis, DayCountBasis::UsNasd30360) {
        return days_between(start, end, basis) as f64;
    }
    let day = |date: &NaiveDate| {
        if is_last_day_of_month(date) {
            30
        } else {
            date.day() as i32
        }
    };
    (months_between(start, end) * 30 + day(end) - day(start)) as f64
}

impl FirstPeriod {
    /// `None` where Excel answers `#NUM!`: when `maturity` is not a coupon date of a bond that pays
    /// its first coupon on `first_coupon`, and when the first period is as long as any other.
    pub(super) fn new(
        settlement: &NaiveDate,
        maturity: &NaiveDate,
        issue: &NaiveDate,
        first_coupon: &NaiveDate,
        terms: &Terms,
    ) -> Option<Self> {
        let (basis, step) = (terms.basis, terms.months());
        let term = months_between(first_coupon, maturity);
        if term % step != 0 || coupon_date_back(maturity, term) != *first_coupon {
            return None;
        }
        let coupons_after = term / step;
        let period = coupon_period(settlement, first_coupon, terms.frequency);
        let last = coupon_period(&first_coupon.pred_opt()?, first_coupon, terms.frequency);
        let usual = coupon_days(&last, terms.frequency, basis);
        let days = |start: &NaiveDate, end: &NaiveDate| days_between(start, end, basis) as f64;
        let whole = days(issue, first_coupon);
        if whole == usual {
            return None;
        }
        if whole < usual {
            return Some(Self {
                to_coupon: days(settlement, first_coupon) / usual,
                whole: whole / usual,
                accrued: days(issue, settlement) / usual,
                coupons_after,
            });
        }

        let periods = coupon_period(issue, first_coupon, terms.frequency).num as usize;
        let mut dates = stepped(*first_coupon, -step, periods);
        dates.reverse();
        let length = |start: &NaiveDate, end: &NaiveDate| match basis {
            DayCountBasis::ActualActual => days(start, end),
            _ => usual,
        };
        let mut whole = (periods - 1) as f64;
        let mut accrued = 0.0;
        for (index, dates) in dates.windows(2).enumerate() {
            let (start, end) = (&dates[0], &dates[1]);
            if index == 0 {
                whole += days(issue, end).max(0.0) / length(start, end);
            }
            let from = start.max(issue);
            if from < settlement.min(end) {
                accrued += days(from, settlement.min(end)) / length(start, end);
            }
        }
        // The whole periods between settlement and the first coupon. For a coupon at a month's end
        // Excel counts them by the months alone, one too many for most settlements.
        let between = if is_last_day_of_month(first_coupon) && !is_last_day_of_month(settlement) {
            let months = months_between(settlement, first_coupon);
            ((months + step - 1) / step).max(1)
        } else {
            period.num - 1
        };
        let days_to_next = match basis {
            DayCountBasis::European30360 => coupon_days_left,
            _ => coupon_days_nc,
        };
        let to_next = days_to_next(&period, settlement, terms.frequency, basis)
            / coupon_days(&period, terms.frequency, basis);
        Some(Self {
            to_coupon: between as f64 + to_next,
            whole,
            accrued,
            coupons_after,
        })
    }

    pub(super) fn price(&self, terms: &Terms, yld: f64) -> f64 {
        let coupon = terms.coupon();
        let growth = 1.0 + yld / terms.frequency as f64;
        let discounted =
            |amount: f64, periods: i32| amount / growth.powf(periods as f64 + self.to_coupon);
        let mut price = discounted(terms.redemption, self.coupons_after)
            + discounted(coupon * self.whole, 0)
            - coupon * self.accrued;
        for period in 1..=self.coupons_after {
            price += discounted(coupon, period);
        }
        price
    }
}

/// The last coupon period of a bond in periods of the usual length.
pub(super) struct LastPeriod {
    /// From the last coupon to maturity.
    whole: f64,
    /// From settlement to maturity.
    left: f64,
    /// From the last coupon to settlement: the interest accrued.
    accrued: f64,
}

impl LastPeriod {
    pub(super) fn new(
        settlement: &NaiveDate,
        maturity: &NaiveDate,
        last_interest: &NaiveDate,
        terms: &Terms,
    ) -> Self {
        let (basis, step) = (terms.basis, terms.months());
        let periods = (1..)
            .find(|periods| coupon_date_back(last_interest, -periods * step) >= *maturity)
            .expect("coupon dates go past any maturity") as usize;
        let dates = stepped(*last_interest, step, periods);
        let days = |start: &NaiveDate, end: &NaiveDate| days_between(start, end, basis) as f64;
        let mut sums = Self {
            whole: (periods - 1) as f64,
            left: 0.0,
            accrued: 0.0,
        };
        for (index, dates) in dates.windows(2).enumerate() {
            let (start, end) = (&dates[0], &dates[1]);
            let length = period_days(start, end, basis);
            if index + 1 == periods {
                sums.whole += period_days(start, maturity, basis) / length;
            }
            if end <= settlement {
                sums.accrued += 1.0;
            } else if start < settlement {
                sums.accrued += days(start, settlement) / length;
            }
            let (from, to) = (start.max(settlement), end.min(maturity));
            if from < to {
                sums.left += days(from, to) / length;
            }
        }
        sums
    }

    pub(super) fn price(&self, terms: &Terms, yld: f64) -> f64 {
        let coupon = terms.coupon();
        (terms.redemption + self.whole * coupon) / (1.0 + self.left * yld / terms.frequency as f64)
            - self.accrued * coupon
    }

    pub(super) fn yield_at(&self, terms: &Terms, price: f64) -> f64 {
        let coupon = terms.coupon();
        let paid = price + self.accrued * coupon;
        (terms.redemption + self.whole * coupon - paid) / paid * terms.frequency as f64 / self.left
    }
}
