//! `ACCRINT`: the interest a bond has accrued, in coupon periods of the usual length.
//!
//! Excel does not add up the days from issue to settlement. It takes the periods from issue to the
//! first interest date and adds those from there to settlement, a negative number when settlement
//! comes first. A period in between counts 1 whatever its days. The coupon dates are stepped one
//! from the other, back from the last one, so a bond that pays on the 30th pays on the 28th from
//! February on; only a first interest date at a month's end keeps every date at a month's end.
//!
//! Every choice below is Excel's own (16.118 for Mac), read from its answers to 1,410 bonds, a
//! thousand of them asked after the rule was written.

use super::bonds::{DayCountBasis, coupon_date_back, days_between, is_last_day_of_month};
use super::odd_period::{add_months, period_days};
use chrono::NaiveDate;

/// The periods accrued at `settlement`. `from_issue` is `calc_method`: when it is FALSE, only the
/// last period before the first interest date counts between that date and the one after issue.
pub(super) fn accrued_periods(
    issue: &NaiveDate,
    first_interest: &NaiveDate,
    settlement: &NaiveDate,
    frequency: i32,
    basis: DayCountBasis,
    from_issue: bool,
) -> f64 {
    let months = 12 / frequency;
    let at_month_end = is_last_day_of_month(first_interest);
    let step = |date: &NaiveDate, months: i32| {
        if at_month_end {
            coupon_date_back(date, -months)
        } else {
            add_months(date, months)
        }
    };
    let days = |start: &NaiveDate, end: &NaiveDate| days_between(start, end, basis) as f64;
    let year = match basis {
        DayCountBasis::Actual365 => 365.0,
        _ => 360.0,
    };
    let before_first = step(first_interest, -months);
    let usual = match basis {
        DayCountBasis::ActualActual => days(&before_first, first_interest),
        _ => year / frequency as f64,
    };

    let mut after = vec![*first_interest];
    while from_issue && after[after.len() - 1] < *settlement {
        after.push(step(&after[after.len() - 1], months));
    }

    // Back from the last coupon date to the period issue is in: `start` to `end`, the
    // `periods`-th before the first interest date.
    let mut end = after[after.len() - 1];
    let mut start = step(&end, -months);
    let mut periods = 2 - after.len() as i32;
    while start > *issue {
        end = start;
        start = step(&end, -months);
        periods += 1;
    }
    if periods <= 1 && (!from_issue || settlement <= first_interest) {
        return days(issue, settlement) / usual;
    }

    let issued_on_coupon_date = coupon_date_back(first_interest, periods * months) == *issue;
    let first = days(issue, &end)
        / match basis {
            DayCountBasis::Actual365 => usual,
            DayCountBasis::Actual360 => period_days(&start, &end, DayCountBasis::UsNasd30360),
            _ => period_days(&start, &end, basis),
        };
    if !from_issue {
        let last = days(&before_first, settlement) / usual;
        return if issued_on_coupon_date {
            last
        } else {
            first + last
        };
    }
    let to_first_interest = if issued_on_coupon_date { 1.0 } else { first } + (periods - 1) as f64;
    let from_there = if settlement > first_interest {
        let whole = after.len() - 2;
        whole as f64 + days(&after[whole], settlement) / usual
    } else {
        days(&before_first, settlement) / usual - 1.0
    };
    to_first_interest + from_there
}
