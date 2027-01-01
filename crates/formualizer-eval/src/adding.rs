//! Adding numbers as Excel adds them.
//!
//! Excel adds one number after another in the order they stand, a range row by row, so the last
//! digits of a sum are those of that order. Adding the numbers of a column in lanes, or a range
//! column by column, gives other last digits, and a total that should come out as nothing does not.
//!
//! The last step of a formula, and of `SUM` and its kind, is also settled: a result that is
//! nothing but the rounding of its two numbers is 0. So `=0.1+0.2-0.3` is 0 while
//! `=(0.1+0.2-0.3)*1E17` is 5.55 and `=0.1+0.2-0.3=0` is FALSE. A step that is not the last one, or
//! that stands in brackets or in another function's argument, keeps what it left.

use arrow_array::{Array, Float64Array};

/// `a + b`, or 0 where the result is under 8 units of the last binary digit of `a`, the number
/// added to: Excel's answer where this is the last step of a formula or of a `SUM`.
///
/// It is the first number's digit and not the larger one's: just under 1 a unit is half of what it
/// is from 1 on, and Excel gives `=(1-8*2^-53)-1` as -8.9E-16 and `=1-(1-8*2^-53)` as 0.
#[inline]
pub(crate) fn settled(a: f64, b: f64) -> f64 {
    const EXPONENT: u64 = 0x7ff << 52;
    let sum = a + b;
    // The power of two `a` begins with, taken down by the 52 digits after the first and up again by
    // the 3 that 8 units are.
    let leading = f64::from_bits(a.to_bits() & EXPONENT);
    if sum.abs() < leading * (8.0 * f64::EPSILON) {
        0.0
    } else {
        sum
    }
}

/// A sum under way, which knows its last step.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Adding {
    before: f64,
    last: f64,
}

impl Adding {
    #[inline]
    pub(crate) fn add(&mut self, number: f64) {
        self.before += self.last;
        self.last = number;
    }

    /// The numbers of a column, from its first row to its last. A null is a cell that holds none.
    pub(crate) fn add_column(&mut self, column: &Float64Array) {
        match column.nulls().filter(|nulls| nulls.null_count() > 0) {
            None => self.add_run(column.values()),
            Some(nulls) => {
                for (start, end) in nulls.valid_slices() {
                    self.add_run(&column.values()[start..end]);
                }
            }
        }
    }

    /// The numbers of columns that stand beside each other, row by row.
    pub(crate) fn add_rows<'c>(&mut self, columns: impl IntoIterator<Item = &'c Float64Array>) {
        let filled: Vec<&Float64Array> = columns
            .into_iter()
            .filter(|column| column.null_count() < column.len())
            .collect();
        match filled[..] {
            [] => {}
            [column] => self.add_column(column),
            _ => {
                for row in 0..filled.iter().map(|column| column.len()).max().unwrap_or(0) {
                    for column in &filled {
                        if row < column.len() && column.is_valid(row) {
                            self.add(column.value(row));
                        }
                    }
                }
            }
        }
    }

    #[inline]
    fn add_run(&mut self, numbers: &[f64]) {
        let Some((last, rest)) = numbers.split_last() else {
            return;
        };
        let mut sum = self.before + self.last;
        for number in rest {
            sum += number;
        }
        *self = Self {
            before: sum,
            last: *last,
        };
    }

    /// What was added, with the last step left as it came out: `SUMIF`, `SUMPRODUCT` and the
    /// others that Excel does not settle.
    pub(crate) fn plain(self) -> f64 {
        self.before + self.last
    }

    /// What was added, with the last step settled: `SUM`, `AVERAGE`, `SUBTOTAL`, `AGGREGATE`.
    pub(crate) fn total(self) -> f64 {
        settled(self.before, self.last)
    }
}

impl FromIterator<f64> for Adding {
    fn from_iter<I: IntoIterator<Item = f64>>(numbers: I) -> Self {
        let mut adding = Self::default();
        numbers.into_iter().for_each(|number| adding.add(number));
        adding
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `1.3` and the numbers just above it, one unit of the last digit apart.
    fn above(units: u32) -> f64 {
        1.3 + f64::from(units) * f64::EPSILON
    }

    #[test]
    fn a_rest_of_under_eight_units_is_nothing() {
        for units in 1..8 {
            assert_eq!(settled(above(units), -1.3), 0.0, "{units}");
            assert_eq!(settled(-1.3, above(units)), 0.0, "{units}");
            assert_eq!(settled(1.3, -above(units)), 0.0, "{units}");
        }
        assert_eq!(settled(above(8), -1.3), 8.0 * f64::EPSILON);
        assert_eq!(settled(1.3, -above(9)), -9.0 * f64::EPSILON);
    }

    #[test]
    fn the_units_are_those_of_the_first_number() {
        // Just under 1 a unit is half as much as from 1 on.
        let under_one = |units: u32| 1.0 - f64::from(units) * f64::EPSILON / 2.0;
        for units in 1..8 {
            assert_eq!(settled(under_one(units), -1.0), 0.0, "{units}");
            assert_eq!(settled(-under_one(units), 1.0), 0.0, "{units}");
        }
        for units in 8..16 {
            let rest = f64::from(units) * f64::EPSILON / 2.0;
            assert_eq!(settled(under_one(units), -1.0), -rest, "{units}");
            assert_eq!(settled(1.0, -under_one(units)), 0.0, "{units}");
            assert_eq!(settled(-1.0, under_one(units)), 0.0, "{units}");
        }
        assert_eq!(settled(1.0, -under_one(16)), 8.0 * f64::EPSILON);
        assert_eq!(settled(8.0 + 7.0 * 8.0 * f64::EPSILON, -8.0), 0.0);
        assert_ne!(settled(8.0 + 8.0 * 8.0 * f64::EPSILON, -8.0), 0.0);
        // From 2^50 on a unit is a quarter, so 1 is four of them; under it an eighth.
        assert_eq!(settled(1.2e15 + 1.0, -1.2e15), 0.0);
        assert_eq!(settled(1e15 + 1.0, -1e15), 1.0);
        assert_eq!(settled(9e15 + 2.0, -9e15), 0.0);
    }

    #[test]
    fn what_is_no_rest_stays() {
        assert_eq!(settled(5e-324, 0.0), 5e-324);
        assert_eq!(settled(0.0, 0.0), 0.0);
        assert_eq!(settled(1e-300, 1e-310), 1e-300 + 1e-310);
        assert_eq!(settled(100.0 - 99.99, -0.01), 100.0 - 99.99 - 0.01);
        assert!(settled(f64::INFINITY, f64::NEG_INFINITY).is_nan());
        assert_eq!(settled(f64::INFINITY, 1.0), f64::INFINITY);
    }

    #[test]
    fn only_the_last_step_is_settled() {
        let rest = above(2) - 1.3;
        let of = |numbers: &[f64]| numbers.iter().copied().collect::<Adding>();
        assert_eq!(of(&[above(2), -1.3]).total(), 0.0);
        assert_eq!(of(&[above(2), -1.3]).plain(), rest);
        assert_eq!(of(&[above(2), -1.3, 0.0]).total(), rest);
        assert_eq!(of(&[0.0, above(2), -1.3]).total(), 0.0);
        assert_eq!(of(&[]).total(), 0.0);
        assert_eq!(of(&[-0.0]).total().to_bits(), 0.0f64.to_bits());
    }

    #[test]
    fn a_column_is_added_from_the_top_and_a_range_row_by_row() {
        let numbers: Vec<Option<f64>> = (0..1000)
            .map(|i| (i % 7 != 3).then(|| f64::from(i).sin() * 1e3 / 7.0))
            .collect();
        let one_by_one = |numbers: &mut dyn Iterator<Item = &Option<f64>>| {
            numbers.flatten().fold(0.0, |sum, n| sum + n)
        };
        let column = Float64Array::from(numbers.clone());
        let mut adding = Adding::default();
        adding.add_column(&column);
        assert_eq!(adding.plain(), one_by_one(&mut numbers.iter()));

        let (left, right) = numbers.split_at(500);
        let mut rows = Adding::default();
        rows.add_rows([
            &Float64Array::from(left.to_vec()),
            &Float64Array::from(vec![None::<f64>; 500]),
            &Float64Array::from(right.to_vec()),
        ]);
        let mut in_rows = left.iter().zip(right).flat_map(|(l, r)| [l, r]);
        assert_eq!(rows.plain(), one_by_one(&mut in_rows));
    }
}
