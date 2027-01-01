//! The cells a search in order looks at, and where it ends: `MATCH` with 1 or -1, `VLOOKUP` and
//! `HLOOKUP` with TRUE and `LOOKUP`. `XLOOKUP` and `XMATCH` for the next smaller or the next
//! larger item look at every cell; they ask here for those that hold something.
//!
//! Such a search passes over a blank cell and over an error, wherever they stand in the range,
//! and over a value of another type than the one looked up: a number is looked for among the
//! numbers. A range is often longer than what is in it, `C1:D100` over six filled rows, and the
//! blank rows are no part of its order. They count where it is halved: a whole column is
//! searched as 1,048,576 cells.
//!
//! Which cells those are is the same for every formula that searches the range, so it is found
//! out once per range and state of the sheet ([`SearchedLineCache`]). A search then reads only
//! the cells it compares.
//!
//! No search asks whether the cells are in order. It halves the range where Excel does, so among
//! cells in no order it ends at the cell Excel ends at. `MATCH` with -1 does not halve: it reads
//! from the first cell on, as Excel does.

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

/// Which cells of a [`Line`] a search looks at.
pub struct SearchedLine {
    len: usize,
    cells: Cells,
    /// Among the cells of each type, the first of every run of equal ones, once a search ended
    /// in a long run.
    runs: [OnceLock<Vec<u32>>; TYPES],
    /// Among the cells of each type, those below every one before them, once a search for the
    /// first cell not above a value read past the first few.
    lows: [OnceLock<Vec<u32>>; TYPES],
}

enum Cells {
    /// Every cell holds a value of this type.
    Each(usize),
    /// The positions of each type's values and of the errors. The rest are blank cells.
    Listed {
        of_type: [Vec<u32>; TYPES],
        errors: Vec<u32>,
        /// All of them, once a search over every type asked.
        filled: OnceLock<Vec<u32>>,
    },
}

impl SearchedLine {
    pub fn of(line: &Line<'_>) -> Result<Self, ExcelError> {
        let len = line.len();
        let mut of_type: [Vec<u32>; TYPES] = Default::default();
        let mut errors = Vec::new();
        line.for_each_filled(&mut |at, value| match type_of(value) {
            Some(list) => of_type[list].push(at as u32),
            None => errors.push(at as u32),
        })?;
        let cells = match of_type.iter().position(|list| list.len() == len) {
            Some(list) => Cells::Each(list),
            None => {
                for list in of_type.iter_mut().chain([&mut errors]) {
                    list.shrink_to_fit();
                }
                Cells::Listed {
                    of_type,
                    errors,
                    filled: OnceLock::new(),
                }
            }
        };
        Ok(Self {
            len,
            cells,
            runs: Default::default(),
            lows: Default::default(),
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

    /// The cells `needle` is compared with, those of its type.
    pub fn candidates(&self, needle: &LiteralValue) -> Candidates<'_> {
        let list = type_of(needle);
        let positions = match (&self.cells, list) {
            (Cells::Each(all), Some(list)) if *all == list => None,
            (Cells::Listed { of_type, .. }, Some(list)) => Some(of_type[list].as_slice()),
            _ => Some([].as_slice()),
        };
        Candidates {
            line_len: self.len,
            positions,
            runs: list.map(|list| &self.runs[list]),
            lows: list.map(|list| &self.lows[list]),
        }
    }

    /// Every cell that is not blank, the errors too.
    pub fn filled(&self) -> Candidates<'_> {
        Candidates {
            line_len: self.len,
            positions: self.filled_positions(),
            runs: None,
            lows: None,
        }
    }

    /// `None`: every cell of the line.
    fn filled_positions(&self) -> Option<&[u32]> {
        let Cells::Listed {
            of_type,
            errors,
            filled,
        } = &self.cells
        else {
            return None;
        };
        let lists = || of_type.iter().chain([errors]);
        let all = lists().map(Vec::len).sum::<usize>();
        Some(match lists().find(|list| list.len() == all) {
            Some(only) => only,
            None => filled.get_or_init(|| {
                let mut positions: Vec<u32> = lists().flatten().copied().collect();
                positions.sort_unstable();
                positions
            }),
        })
    }

    /// The first blank cell, or the `last`, of `len` cells of which this line is the first ones.
    pub fn blank_cell(&self, len: usize, last: bool) -> Option<usize> {
        if last && len > self.len {
            return Some(len - 1);
        }
        let filled = self.filled_positions();
        let count = filled.map_or(self.len, <[u32]>::len);
        // How many blank cells stand before the `i`th filled one.
        let blanks_before = |i: usize| filled.map_or(0, |filled| filled[i] as usize - i);
        let blanks = if last { self.len - count } else { 1 };
        // The filled cells with fewer blank cells before them than that stand before the one
        // looked for.
        let (mut low, mut high) = (0, count);
        while low < high {
            let middle = (low + high) / 2;
            if blanks_before(middle) < blanks {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let at = (low + blanks).checked_sub(1)?;
        (blanks > 0 && at < len).then_some(at)
    }

    /// What it holds, or will once a search over every type asked. The runs and the lows are not
    /// counted: a line has them only where a search read more than [`SHORT_RUN`] cells one by one.
    fn bytes(&self) -> usize {
        let positions = match &self.cells {
            Cells::Each(_) => 0,
            Cells::Listed {
                of_type, errors, ..
            } => {
                let lists = || of_type.iter().chain([errors]);
                let types = lists().filter(|list| !list.is_empty()).count();
                types.min(2) * lists().map(Vec::len).sum::<usize>()
            }
        };
        positions * size_of::<u32>() + size_of::<Self>() + size_of::<LookupIndexKey>()
    }
}

/// The cells of a line that a lookup value is compared with, in the order they stand.
pub struct Candidates<'s> {
    line_len: usize,
    /// `None`: every cell of the line.
    positions: Option<&'s [u32]>,
    runs: Option<&'s OnceLock<Vec<u32>>>,
    lows: Option<&'s OnceLock<Vec<u32>>>,
}

/// So many cells are read one by one before the runs or the lows of the whole line are looked up.
const SHORT_RUN: usize = 32;

impl<'s> Candidates<'s> {
    pub fn into_positions(self) -> impl DoubleEndedIterator<Item = usize> + 's {
        let positions = self.positions;
        (0..self.len()).map(move |i| positions.map_or(i, |p| p[i] as usize))
    }

    fn len(&self) -> usize {
        self.positions.map_or(self.line_len, <[u32]>::len)
    }

    /// The position in the line of the `i`th cell looked at.
    fn position(&self, i: usize) -> usize {
        self.positions.map_or(i, |p| p[i] as usize)
    }

    /// Which of the cells looked at is the first that stands at `at` or after it.
    fn first_from(&self, at: usize) -> usize {
        match self.positions {
            Some(positions) => positions.partition_point(|&p| (p as usize) < at),
            None => at.min(self.line_len),
        }
    }

    /// Whether no cell is above the next one, or with `descending` below it.
    pub fn in_order(&self, line: &Line<'_>, descending: bool) -> bool {
        let wrong = if descending {
            Ordering::Less
        } else {
            Ordering::Greater
        };
        let mut before: Option<Cow<'_, LiteralValue>> = None;
        (0..self.len()).all(|i| {
            let value = line.get(self.position(i));
            let fits = before
                .as_ref()
                .is_none_or(|b| cmp_for_approx_lookup(b, &value) != wrong);
            before = Some(value);
            fits
        })
    }

    /// The last cell that is not above `needle`, where a search of ascending cells by halving ends.
    pub fn last_up_to(&self, line: &Line<'_>, needle: &LiteralValue) -> Option<usize> {
        match self.halve(line, |value| cmp_for_approx_lookup(value, needle)) {
            Halved::Equal(i) => Some(self.position(self.last_of_run(line, i))),
            Halved::Between(before) => before.map(|i| self.position(i)),
        }
    }

    /// Where a search of descending cells from the first one on ends: at the first cell that
    /// equals `needle`, or else before the first one below it.
    pub fn last_down_to(&self, line: &Line<'_>, needle: &LiteralValue) -> Option<usize> {
        let side = |i: usize| cmp_for_approx_lookup(&line.get(self.position(i)), needle);
        let not_above = |i: usize| side(i) != Ordering::Greater;
        let near = (0..self.len().min(SHORT_RUN)).find(|&i| not_above(i));
        let end = near.or_else(|| {
            // The first cell not above the needle is below every one before it.
            let lows = self.lows?.get_or_init(|| self.lows_of(line));
            let first = lows.partition_point(|&i| !not_above(i as usize));
            lows.get(first).map(|&i| i as usize)
        });
        let i = match end {
            Some(i) if side(i) == Ordering::Equal => i,
            Some(i) => i.checked_sub(1)?,
            None => self.len().checked_sub(1)?,
        };
        Some(self.position(i))
    }

    /// The cells looked at that are below every one before them.
    fn lows_of(&self, line: &Line<'_>) -> Vec<u32> {
        let mut lowest: Option<Cow<'_, LiteralValue>> = None;
        (0..self.len())
            .filter(|&i| {
                let value = line.get(self.position(i));
                let lower = lowest
                    .as_ref()
                    .is_none_or(|l| cmp_for_approx_lookup(&value, l) == Ordering::Less);
                if lower {
                    lowest = Some(value);
                }
                lower
            })
            .map(|i| i as u32)
            .collect()
    }

    /// The last of the equal cells that follow the `i`th, itself among them. A cell passed over
    /// between two of them ends the run.
    fn last_of_run(&self, line: &Line<'_>, i: usize) -> usize {
        let first = line.get(self.position(i));
        let apart = |i: usize| i > 0 && self.position(i) != self.position(i - 1) + 1;
        let ends = |i: usize| {
            apart(i)
                || cmp_for_approx_lookup(&line.get(self.position(i)), &first) != Ordering::Equal
        };
        let near = (i + 1..self.len()).take(SHORT_RUN).find(|&i| ends(i));
        if let Some(next) = near {
            return next - 1;
        }
        let end = match self.runs {
            _ if i + SHORT_RUN >= self.len() => self.len(),
            None => (i + SHORT_RUN..self.len())
                .find(|&i| ends(i))
                .unwrap_or(self.len()),
            Some(runs) => {
                let runs = runs.get_or_init(|| {
                    let mut before: Option<Cow<'_, LiteralValue>> = None;
                    (0..self.len())
                        .filter(|&i| {
                            let value = line.get(self.position(i));
                            let starts = apart(i)
                                || before.as_ref().is_none_or(|b| {
                                    cmp_for_approx_lookup(b, &value) != Ordering::Equal
                                });
                            before = Some(value);
                            starts
                        })
                        .map(|i| i as u32)
                        .collect()
                });
                runs.get(runs.partition_point(|&start| start as usize <= i))
                    .map_or(self.len(), |&start| start as usize)
            }
        };
        end - 1
    }

    /// Halves the line with all its cells, those passed over too: where the middle is one of
    /// them, the next cell that is looked at stands for it. So an answer among cells in no order
    /// is the one Excel gives, which depends on where the middles fall.
    fn halve(&self, line: &Line<'_>, side: impl Fn(&LiteralValue) -> Ordering) -> Halved {
        let mut before = None;
        let (mut lo, mut hi) = (0, self.line_len);
        while lo < hi {
            let mid = lo + (hi - 1 - lo) / 2;
            let i = self.first_from(mid);
            let at = if i < self.len() { self.position(i) } else { hi };
            if at >= hi {
                hi = mid;
                continue;
            }
            match side(&line.get(at)) {
                Ordering::Greater => hi = if at + 1 == hi { mid } else { at },
                Ordering::Less => {
                    before = Some(i);
                    lo = at + 1;
                }
                Ordering::Equal => return Halved::Equal(i),
            }
        }
        Halved::Between(before)
    }
}

/// Where a halving ended, as the `i`th of the cells looked at.
enum Halved {
    /// At a cell that equals the lookup value.
    Equal(usize),
    /// After this cell, or before the first one.
    Between(Option<usize>),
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
                "T" | "F" => LiteralValue::Boolean(s == "T"),
                "''" => LiteralValue::Text(String::new()),
                s => s
                    .parse()
                    .map(LiteralValue::Number)
                    .unwrap_or_else(|_| LiteralValue::Text(s.into())),
            })
            .collect()
    }

    /// Where `MATCH` with 1, or with `descending` -1, ends, counted from 1.
    fn matched(spec: &str, needle: &str, descending: bool) -> Option<usize> {
        let (values, needle) = (values(spec), values(needle).remove(0));
        let line = Line::Values(&values);
        let searched = SearchedLine::of(&line).unwrap();
        let cells = searched.candidates(&needle);
        let found = if descending {
            cells.last_down_to(&line, &needle)
        } else {
            cells.last_up_to(&line, &needle)
        };
        found.map(|at| at + 1)
    }

    #[test]
    fn blanks_errors_and_other_types_are_passed_over_and_keep_their_places() {
        let ascending = |spec, needle| matched(spec, needle, false);
        assert_eq!(ascending("10 20 30 _ _ _ _ _", "25"), Some(2));
        assert_eq!(ascending("_ _ 10 _ 20 E 30", "25"), Some(5));
        assert_eq!(ascending("_ _ 10 _ 20 E 30", "9"), None);
        assert_eq!(ascending("_ _ _", "9"), None);
        assert_eq!(ascending("E E", "9"), None);
        assert_eq!(ascending("a 10 '' 20 _", "15"), Some(2));
        assert_eq!(ascending("a 10 b 20 _", "zz"), Some(3));
        assert_eq!(ascending("'' 10 _", "a"), Some(1));
        assert_eq!(ascending("10 T _", "T"), Some(2));
        assert_eq!(ascending("10 T _", "E"), None);
        assert_eq!(ascending("10 20 30", "a"), None);
        assert_eq!(ascending("a 10 20", "15"), Some(2));
        assert_eq!(ascending("a b", "5"), None);
        assert_eq!(matched("d b 3 1", "4", true), None);
    }

    /// Answers of Excel's: the lists of Apache POI's `LookupFunctionsTestCaseData.xls` and
    /// `MatchFunctionTestCaseData.xls`, saved by Excel, and what people posted in Microsoft's and
    /// MrExcel's forums.
    #[test]
    fn cells_in_no_order_are_halved_where_excel_halves_them() {
        let list = |low: &str, others: &[(usize, &str)], len: usize| {
            let mut cells = vec![low; len];
            for &(at, value) in others {
                cells[at] = value;
            }
            cells.join(" ")
        };
        let poi = "Albert Charles Ed Greg Ian Cedric";
        let omega = "w x y z zz Ω ΩΩ _ _ _ _ w x y z zz Ω ΩΩ";
        let whole = format!("z {}a {}", "_ ".repeat(8), "_ ".repeat(5000));
        for (cells, needle, at) in [
            (&*list("33", &[(3, "100")], 10), "33", Some(10)),
            (&list("33", &[(4, "100")], 10), "33", Some(4)),
            (&list("33", &[(6, "5"), (8, "100")], 10), "33", Some(6)),
            (&list("32", &[(3, "31"), (4, "100")], 10), "33", Some(4)),
            (
                &list("33", &[(10, "8"), (13, "6"), (16, "4")], 21),
                "33",
                Some(16),
            ),
            (
                &list("33", &[(10, "8"), (13, "6"), (16, "4")], 21),
                "10",
                Some(11),
            ),
            (
                &list("33", &[(4, "10"), (8, "5"), (10, "100"), (20, "22")], 21),
                "33",
                Some(8),
            ),
            (poi, "ed*", Some(3)),
            (poi, "??eg", None),
            (poi, "G?eg", Some(3)),
            (poi, "Ian*", Some(6)),
            ("1 1 1 1 1 0 1", "1", Some(5)),
            ("1 1 1 1 1 0 1 -1 1 1 1 1 1 0 1", "1", Some(13)),
            ("1 1 1 1 1 0 1 2 1 1 1 1 1 0 1", "1", Some(5)),
            (omega, "z", Some(15)),
            (omega, "Ω", Some(17)),
            (&omega.replacen("_ _ _ _", "_ ΩΩ ΩΩ _", 1), "z", Some(4)),
            (&omega.replacen("_ _ _ _", "_ ΩΩ ΩΩ _", 1), "Ω", Some(6)),
            (whole.trim_end(), "Ω", Some(10)),
        ] {
            assert_eq!(matched(cells, needle, false), at, "{cells} for {needle}");
        }
        for (cells, needle, at) in [
            (poi, "ed*", None),
            (poi, "??eg", Some(6)),
            (poi, "Ian*", None),
            ("3 2 2", "0", Some(3)),
            ("T T T", "F", Some(3)),
            ("25 38 40 41", "40", None),
        ] {
            assert_eq!(matched(cells, needle, true), at, "{cells} for {needle}");
        }

        let names = "Yvonne Freddi Danielle Samantha Karen Bette Kate Jo Lou Lee Rudy Zed Thomas \
                     Todd Harrison Craig Maurice";
        for (needle, at) in [
            ("Samantha", Some(11)),
            ("Craig", None),
            ("Kate", Some(3)),
            ("Jo", Some(3)),
            ("Rudy", Some(11)),
            ("Lou", Some(9)),
            ("Todd", Some(17)),
            ("Harrison", Some(3)),
            ("Yvonne", Some(17)),
            ("Bette", None),
            ("Lee", Some(3)),
            ("Thomas", Some(13)),
            ("Zed", Some(17)),
            ("Maurice", Some(10)),
            ("Danielle", None),
            ("Karen", Some(3)),
            ("Freddi", Some(2)),
            ("Xavier", Some(17)),
        ] {
            assert_eq!(matched(names, needle, false), at, "{needle}");
        }
    }

    #[test]
    fn the_last_of_many_equal_cells_is_found() {
        for (equal, tail) in [(1, 0), (32, 1), (33, 1), (34, 0), (1000, 40)] {
            let run = "5 ".repeat(equal);
            let up = format!("1 {run}{}", "9 ".repeat(tail));
            assert_eq!(matched(up.trim_end(), "5", false), Some(equal + 1));
        }
        // In no order the run ends at the first other cell: the middle is the 60th.
        let broken = format!("{}7 {}", "5 ".repeat(100), "5 ".repeat(18));
        assert_eq!(matched(broken.trim_end(), "5", false), Some(100));
    }

    /// Answers of Excel's. A search of descending cells does not halve: it ends at the first cell
    /// that equals the value looked up, or else before the first one below it.
    #[test]
    fn descending_cells_are_read_from_the_first_one_on() {
        for (cells, needle, at) in [
            ("6 6 6", "6", Some(1)),
            ("24 12 12 19 20", "12", Some(2)),
            ("18 12 4 14 4 11 3", "4", Some(3)),
            ("3 5 23 20 27 27 24 6 17 4", "4", None),
            ("11 25 24 19 17 19 26 2 10 3 3 1", "8.5", Some(7)),
            ("17 10 21 7 27 9 8 3 4 16 17 13 30", "7", Some(4)),
            ("1 1 17 23 19 29 2 15 10 16 9 13 6 10", "1", Some(1)),
        ] {
            assert_eq!(matched(cells, needle, true), at, "{cells} for {needle}");
        }
        // Past the cells read one by one, among blanks and texts too.
        for between in ["", "_ a "] {
            let step = 1 + between.split_whitespace().count();
            let cells: String = (0..300)
                .map(|i| format!("{} {between}", 1000 - i / 3))
                .collect();
            for (needle, nth) in [
                ("1000", 0),
                ("1000.5", -1),
                ("950", 150),
                ("949.5", 152),
                ("1", 299),
            ] {
                let at = (nth >= 0).then(|| nth as usize * step + 1);
                assert_eq!(matched(cells.trim_end(), needle, true), at, "{needle}");
            }
        }
    }

    #[test]
    fn the_first_and_the_last_blank_cell_are_found() {
        for (cells, first, last) in [
            ("_", Some(1), Some(1)),
            ("5", None, None),
            ("5 E a T", None, None),
            ("_ 5", Some(1), Some(1)),
            ("5 _", Some(2), Some(2)),
            ("_ _ 5 E _ a _ _", Some(1), Some(8)),
            ("5 _ E _ _ a T", Some(2), Some(5)),
            ("5 6 _ 7 8", Some(3), Some(3)),
        ] {
            let values = values(cells);
            let line = SearchedLine::of(&Line::Values(&values)).unwrap();
            let len = values.len();
            let blank = |len, last| line.blank_cell(len, last).map(|at| at + 1);
            assert_eq!(
                (blank(len, false), blank(len, true)),
                (first, last),
                "{cells}"
            );
            // The blank cells that follow the stored ones of a whole column.
            let after = (first.or(Some(len + 1)), Some(len + 9));
            assert_eq!(
                (blank(len + 9, false), blank(len + 9, true)),
                after,
                "{cells}"
            );
        }
    }
}
