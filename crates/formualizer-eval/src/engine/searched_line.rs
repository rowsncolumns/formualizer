//! The cells a search in order looks at: `MATCH` with 1 or -1, `VLOOKUP` and `HLOOKUP` with TRUE,
//! `LOOKUP`, and `XLOOKUP` and `XMATCH` for the next smaller or the next larger item.
//!
//! Such a search passes over a blank cell and over an error, wherever they stand in the range,
//! and then over a value of another type than the one looked up: a number is looked for among the
//! numbers. A range is often longer than what is in it, `C1:D100` over six filled rows, and the
//! blank rows are no part of its order. A range without a blank cell and without an error is
//! searched cell by cell as it stands, its types in the order numbers, text, logicals.
//!
//! Which cells those are is the same for every formula that searches the range, so it is found
//! out once per range and state of the sheet ([`SearchedLineCache`]). A search then reads only
//! the cells it compares.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::sync::{Arc, OnceLock, RwLock};

use formualizer_common::{ExcelError, LiteralValue};
use rustc_hash::FxHashMap;

use crate::builtins::lookup::lookup_utils::cmp_for_approx_lookup;
use crate::engine::lookup_index_cache::LookupIndexKey;
use crate::engine::range_view::RangeView;
use crate::traits::FunctionContext;

/// A row or a column of cells to search, in the order they stand.
pub enum Line<'a> {
    /// A view of one row or of one column.
    View(&'a RangeView<'a>),
    Values(&'a [LiteralValue]),
}

impl Line<'_> {
    pub fn len(&self) -> usize {
        match self {
            Line::View(view) => {
                let (rows, cols) = view.dims();
                rows * cols
            }
            Line::Values(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, at: usize) -> Cow<'_, LiteralValue> {
        match self {
            Line::View(view) if view.dims().1 == 1 => Cow::Owned(view.get_cell(at, 0)),
            Line::View(view) => Cow::Owned(view.get_cell(0, at)),
            Line::Values(values) => Cow::Borrowed(&values[at]),
        }
    }

    fn for_each_filled(&self, f: &mut dyn FnMut(usize, &LiteralValue)) -> Result<(), ExcelError> {
        match self {
            Line::View(view) => view.for_each_filled_cell_at(&mut |row, col, value| {
                f(row.max(col), value);
                Ok(())
            }),
            Line::Values(values) => {
                for (at, value) in values.iter().enumerate() {
                    if !matches!(value, LiteralValue::Empty) {
                        f(at, value);
                    }
                }
                Ok(())
            }
        }
    }
}

const TYPES: usize = 3;

/// The list a value is in: numbers (dates and times are numbers), text, logicals. A blank lookup
/// value is 0.
fn type_of(value: &LiteralValue) -> Option<usize> {
    match value {
        LiteralValue::Empty
        | LiteralValue::Int(_)
        | LiteralValue::Number(_)
        | LiteralValue::Date(_)
        | LiteralValue::DateTime(_)
        | LiteralValue::Time(_)
        | LiteralValue::Duration(_) => Some(0),
        LiteralValue::Text(_) => Some(1),
        LiteralValue::Boolean(_) => Some(2),
        LiteralValue::Error(_) | LiteralValue::Array(_) | LiteralValue::Pending => None,
    }
}

/// Whether the cells of one list ascend and descend, once somebody asked.
#[derive(Default)]
struct Order {
    ascends: OnceLock<bool>,
    descends: OnceLock<bool>,
}

/// Which cells of a [`Line`] a search looks at.
pub struct SearchedLine {
    len: usize,
    /// The positions of each type's values, where the line has a blank cell or an error.
    /// `None`: it has neither, and every cell is looked at.
    of_type: Option<[Vec<u32>; TYPES]>,
    orders: [Order; TYPES],
}

impl SearchedLine {
    pub fn of(line: &Line<'_>) -> Result<Self, ExcelError> {
        let len = line.len();
        let mut of_type: [Vec<u32>; TYPES] = Default::default();
        let mut filled = 0;
        let mut errors = false;
        line.for_each_filled(&mut |at, value| {
            filled += 1;
            errors |= matches!(value, LiteralValue::Error(_));
            if let Some(list) = type_of(value) {
                of_type[list].push(at as u32);
            }
        })?;
        for list in &mut of_type {
            list.shrink_to_fit();
        }
        Ok(Self {
            len,
            of_type: (errors || filled < len).then_some(of_type),
            orders: Default::default(),
        })
    }

    /// [`Self::of`] a view of one row or one column, or the one `ctx` keeps for it.
    pub fn in_view<'b>(
        view: &RangeView<'_>,
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<Arc<Self>, ExcelError> {
        match ctx.get_searched_line(view) {
            Some(kept) => Ok(kept),
            None => Self::of(&Line::View(view)).map(Arc::new),
        }
    }

    /// The cells `needle` is compared with.
    pub fn candidates(&self, needle: &LiteralValue) -> Candidates<'_> {
        let list = type_of(needle);
        let (len, positions) = match (&self.of_type, list) {
            (None, _) => (self.len, None),
            (Some(of_type), Some(list)) => (of_type[list].len(), Some(of_type[list].as_slice())),
            (Some(_), None) => (0, Some([].as_slice())),
        };
        Candidates {
            line_len: self.len,
            len,
            positions,
            // A line without positions of its own is one list, whatever is looked up.
            order: &self.orders[positions.and(list).unwrap_or(0)],
        }
    }

    fn bytes(&self) -> usize {
        let positions = self.of_type.iter().flatten().map(Vec::len).sum::<usize>();
        positions * size_of::<u32>() + size_of::<Self>() + size_of::<LookupIndexKey>()
    }
}

/// The cells of a line that one lookup value is compared with, in the order they stand.
pub struct Candidates<'s> {
    line_len: usize,
    /// How many cells are looked at.
    len: usize,
    positions: Option<&'s [u32]>,
    order: &'s Order,
}

impl<'s> Candidates<'s> {
    pub fn into_positions(self) -> impl DoubleEndedIterator<Item = usize> + 's {
        let positions = self.positions;
        (0..self.len).map(move |i| positions.map_or(i, |p| p[i] as usize))
    }

    /// The position in the line of the `i`th cell looked at.
    fn position(&self, i: usize) -> usize {
        self.positions.map_or(i, |p| p[i] as usize)
    }

    fn each_pair(&self, line: &Line<'_>, fits: impl Fn(Ordering) -> bool) -> bool {
        let mut before: Option<Cow<'_, LiteralValue>> = None;
        (0..self.len).map(|i| self.position(i)).all(|at| {
            let value = line.get(at);
            let fit = before
                .as_ref()
                .is_none_or(|b| fits(cmp_for_approx_lookup(b, &value)));
            before = Some(value);
            fit
        })
    }

    pub fn ascend(&self, line: &Line<'_>) -> bool {
        *self
            .order
            .ascends
            .get_or_init(|| self.each_pair(line, |o| o != Ordering::Greater))
    }

    pub fn descend(&self, line: &Line<'_>) -> bool {
        *self
            .order
            .descends
            .get_or_init(|| self.each_pair(line, |o| o != Ordering::Less))
    }

    /// The last cell that is not above `needle`, in ascending cells, by halving.
    pub fn last_at_most(&self, line: &Line<'_>, needle: &LiteralValue) -> Option<usize> {
        self.halve(line, |v| cmp_for_approx_lookup(v, needle))
    }

    /// The last cell that is not below `needle`, in descending cells, by halving.
    pub fn last_at_least(&self, line: &Line<'_>, needle: &LiteralValue) -> Option<usize> {
        self.halve(line, |v| cmp_for_approx_lookup(needle, v))
    }

    fn halve(&self, line: &Line<'_>, side: impl Fn(&LiteralValue) -> Ordering) -> Option<usize> {
        match self.positions {
            Some(positions) => self.halve_over_gaps(line, positions, side),
            None => {
                let (mut lo, mut hi) = (0, self.line_len);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    if side(&line.get(mid)) == Ordering::Greater {
                        hi = mid;
                    } else {
                        lo = mid + 1;
                    }
                }
                lo.checked_sub(1)
            }
        }
    }

    /// Halves the line with all its cells, those passed over too: where the middle is one of
    /// them, the next cell that is looked at stands for it. A cell that equals the lookup value
    /// ends the search at the last of the equal ones that follow it. So an answer among cells in
    /// no order is the one Excel gives, which depends on where the middles fall.
    fn halve_over_gaps(
        &self,
        line: &Line<'_>,
        positions: &[u32],
        side: impl Fn(&LiteralValue) -> Ordering,
    ) -> Option<usize> {
        let mut found = None;
        let (mut lo, mut hi) = (0, self.line_len);
        while lo < hi {
            let mid = lo + (hi - 1 - lo) / 2;
            let i = positions.partition_point(|&at| (at as usize) < mid);
            let Some(at) = positions
                .get(i)
                .map(|&at| at as usize)
                .filter(|&at| at < hi)
            else {
                hi = mid;
                continue;
            };
            match side(&line.get(at)) {
                Ordering::Greater => hi = if at + 1 == hi { mid } else { at },
                Ordering::Less => {
                    found = Some(at);
                    lo = at + 1;
                }
                Ordering::Equal => {
                    return positions[i..]
                        .iter()
                        .map(|&at| at as usize)
                        .take_while(|&at| side(&line.get(at)) == Ordering::Equal)
                        .last();
                }
            }
        }
        found
    }

    /// The first cell that equals `needle`, or else the first of the smallest value above it.
    pub fn first_smallest_at_least(&self, line: &Line<'_>, needle: &LiteralValue) -> Option<usize> {
        let mut best: Option<(usize, Cow<'_, LiteralValue>)> = None;
        for at in (0..self.len).map(|i| self.position(i)) {
            let value = line.get(at);
            match cmp_for_approx_lookup(&value, needle) {
                Ordering::Equal => return Some(at),
                Ordering::Greater
                    if best.as_ref().is_none_or(|(_, b)| {
                        cmp_for_approx_lookup(&value, b) == Ordering::Less
                    }) =>
                {
                    best = Some((at, value));
                }
                _ => {}
            }
        }
        best.map(|(at, _)| at)
    }

    /// `MATCH` with -1 over a range, whose cells descend.
    pub fn match_descending(&self, line: &Line<'_>, needle: &LiteralValue) -> Option<usize> {
        if self.len < 8 {
            self.last_at_least(line, needle)
        } else {
            self.first_smallest_at_least(line, needle)
        }
    }
}

type Slot = Arc<OnceLock<Option<Arc<SearchedLine>>>>;

/// The searched lines of the ranges of one state of the workbook. The key holds the sheet's
/// state, so an edit asks anew; past [`Self::MOST_BYTES`] everything is dropped.
#[derive(Default)]
pub struct SearchedLineCache {
    inner: RwLock<(FxHashMap<LookupIndexKey, Slot>, usize)>,
}

impl SearchedLineCache {
    const MOST_BYTES: usize = 16 << 20;

    /// The line kept for `key`, or the one `build` makes. `None` from `build` is kept as well: a
    /// range that may not be kept is not asked about again.
    pub(crate) fn get_or_build(
        &self,
        key: LookupIndexKey,
        build: impl FnOnce() -> Option<SearchedLine>,
    ) -> Option<Arc<SearchedLine>> {
        let kept = self.inner.read().ok()?.0.get(&key).cloned();
        let slot = match kept {
            Some(slot) => slot,
            None => self.inner.write().ok()?.0.entry(key).or_default().clone(),
        };
        let mut added = 0;
        let line = slot
            .get_or_init(|| {
                let line = build().map(Arc::new);
                added = line
                    .as_ref()
                    .map_or(size_of::<LookupIndexKey>(), |l| l.bytes());
                line
            })
            .clone();
        if added > 0
            && let Ok(mut inner) = self.inner.write()
        {
            inner.1 += added;
            if inner.1 > Self::MOST_BYTES {
                inner.0.clear();
                inner.1 = 0;
            }
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(spec: &str) -> Vec<LiteralValue> {
        spec.split(' ')
            .map(|s| match s {
                "_" => LiteralValue::Empty,
                "E" => LiteralValue::Error(ExcelError::new_na()),
                "T" => LiteralValue::Boolean(true),
                "''" => LiteralValue::Text(String::new()),
                s => s
                    .parse()
                    .map(LiteralValue::Number)
                    .unwrap_or_else(|_| LiteralValue::Text(s.into())),
            })
            .collect()
    }

    fn at_most(spec: &str, needle: &str) -> Option<usize> {
        let (values, needle) = (values(spec), values(needle).remove(0));
        let line = Line::Values(&values);
        let searched = SearchedLine::of(&line).unwrap();
        searched.candidates(&needle).last_at_most(&line, &needle)
    }

    #[test]
    fn blanks_and_errors_are_passed_over_and_keep_their_places() {
        assert_eq!(at_most("10 20 30 _ _ _ _ _", "25"), Some(1));
        assert_eq!(at_most("_ _ 10 _ 20 E 30", "25"), Some(4));
        assert_eq!(at_most("_ _ 10 _ 20 E 30", "9"), None);
        assert_eq!(at_most("_ _ _", "9"), None);
        assert_eq!(at_most("E E", "9"), None);
        assert_eq!(at_most("a 10 '' 20 _", "15"), Some(1));
        assert_eq!(at_most("a 10 b 20 _", "zz"), Some(2));
        assert_eq!(at_most("'' 10 _", "a"), Some(0));
        assert_eq!(at_most("10 T _", "T"), Some(1));
        assert_eq!(at_most("10 T _", "E"), None);
    }

    /// The lists in no order of Apache POI's `LookupFunctionsTestCaseData.xls`, whose answers
    /// are Excel's. The last cell of each is an error here, which no search looks at.
    #[test]
    fn cells_in_no_order_are_halved_where_excel_halves_them() {
        let list = |low: &str, others: &[(usize, &str)], len: usize| {
            let mut cells = vec![low; len];
            for &(at, value) in others {
                cells[at] = value;
            }
            cells.join(" ")
        };
        for (cells, needle, at) in [
            (list("33", &[(3, "100")], 10), "33", 8),
            (list("33", &[(4, "100")], 10), "33", 3),
            (list("33", &[(6, "5"), (8, "100")], 10), "33", 5),
            (list("32", &[(3, "31"), (4, "100")], 10), "33", 3),
            (list("33", &[(10, "8"), (13, "6"), (16, "4")], 21), "33", 15),
            (list("33", &[(10, "8"), (13, "6"), (16, "4")], 21), "10", 10),
            (
                list("33", &[(4, "10"), (8, "5"), (10, "100"), (20, "22")], 21),
                "33",
                7,
            ),
        ] {
            let mut values = values(&cells);
            let needle = LiteralValue::Number(needle.parse().unwrap());
            let spare = values.len() - 1;
            values[spare] = LiteralValue::Error(ExcelError::new_na());
            let line = Line::Values(&values);
            let searched = SearchedLine::of(&line).unwrap();
            let found = searched.candidates(&needle).last_at_most(&line, &needle);
            assert_eq!(found, Some(at), "{cells} for {needle:?}");
        }
    }

    #[test]
    fn without_a_blank_or_an_error_every_cell_is_compared() {
        assert_eq!(at_most("10 20 30", "a"), Some(2));
        assert_eq!(at_most("a 10 20", "5"), None);
        assert_eq!(at_most("30 10 20", "25"), Some(2));
    }
}
