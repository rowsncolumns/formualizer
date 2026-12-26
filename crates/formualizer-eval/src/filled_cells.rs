//! An argument's cells with the blank ones counted instead of held, for a function that pairs or
//! joins cells by their place: a range may name 2^34 of them, nearly all blank.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use formualizer_common::{ExcelError, LiteralValue};

use crate::array_size::check_array_size;
use crate::coercion::MAX_CELL_TEXT_CHARS;
use crate::engine::range_view::RangeView;

/// The cells that are not blank, each with its place in row-major order, and how many cells there
/// are in all.
#[derive(Debug, Default)]
pub struct FilledCells {
    pub len: u64,
    pub cells: Vec<(u64, LiteralValue)>,
}

impl FilledCells {
    pub fn of_view(view: &RangeView<'_>) -> Result<Self, ExcelError> {
        let (rows, cols) = view.dims();
        let mut cells = Vec::new();
        view.for_each_filled_cell_at(&mut |r, c, v| {
            cells.push((r as u64 * cols as u64 + c as u64, v.clone()));
            Ok(())
        })?;
        Ok(Self {
            len: rows as u64 * cols as u64,
            cells,
        })
    }

    pub fn of_values(values: impl IntoIterator<Item = LiteralValue>) -> Self {
        let mut filled = Self::default();
        for v in values {
            if !matches!(v, LiteralValue::Empty) {
                filled.cells.push((filled.len, v));
            }
            filled.len += 1;
        }
        filled
    }

    /// The first error among the cells, as the result it is for most functions.
    pub fn or_first_error(self) -> Result<Self, ExcelError> {
        match self.cells.iter().find_map(|(_, v)| match v {
            LiteralValue::Error(e) => Some(e.clone()),
            _ => None,
        }) {
            Some(e) => Err(e),
            None => Ok(self),
        }
    }

    /// Goes through the places where either side has a value, in order; the other side reads as
    /// blank where it has none. The places left out are blank on both sides.
    pub fn for_each_pair<E>(
        &self,
        other: &Self,
        mut f: impl FnMut(&LiteralValue, &LiteralValue) -> Result<(), E>,
    ) -> Result<(), E> {
        const BLANK: &LiteralValue = &LiteralValue::Empty;
        let (mut a, mut b) = (self.cells.iter().peekable(), other.cells.iter().peekable());
        loop {
            let at = match (a.peek(), b.peek()) {
                (Some((i, _)), Some((j, _))) => *i.min(j),
                (Some((i, _)), None) | (None, Some((i, _))) => *i,
                (None, None) => return Ok(()),
            };
            let left = a.next_if(|(i, _)| *i == at).map_or(BLANK, |(_, v)| v);
            let right = b.next_if(|(i, _)| *i == at).map_or(BLANK, |(_, v)| v);
            f(left, right)?;
        }
    }
}

/// The rows of a range, or its columns, each by its filled cells and their places in it, for a
/// function that compares whole lines.
pub struct FilledLines {
    lines: Vec<Vec<(u32, LiteralValue)>>,
    width: usize,
    by_col: bool,
}

impl FilledLines {
    pub fn of_view(view: &RangeView<'_>, by_col: bool) -> Result<Self, ExcelError> {
        let (rows, cols) = view.dims();
        let (count, width) = if by_col { (cols, rows) } else { (rows, cols) };
        let mut lines = vec![Vec::new(); count];
        view.for_each_filled_cell_at(&mut |r, c, v| {
            let (line, at) = if by_col { (c, r) } else { (r, c) };
            lines[line].push((at as u32, v.clone()));
            Ok(())
        })?;
        Ok(Self {
            lines,
            width,
            by_col,
        })
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The first of each line that differs from those before it, in the order met, with how many
    /// times it was met. `compared` is a cell as the lines are compared by.
    pub fn distinct(
        &self,
        compared: impl Fn(&LiteralValue) -> LiteralValue,
    ) -> Vec<(usize, usize)> {
        let mut met: HashMap<Vec<(u32, LiteralValue)>, usize> = HashMap::new();
        let mut order: Vec<(usize, usize)> = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            let key = line.iter().map(|(at, v)| (*at, compared(v))).collect();
            match met.entry(key) {
                Entry::Occupied(at) => order[*at.get()].1 += 1,
                Entry::Vacant(place) => {
                    place.insert(order.len());
                    order.push((i, 1));
                }
            }
        }
        order
    }

    /// The lines `kept` as the rows of an array, columns side by side where they are columns.
    pub fn rows_of(&self, kept: &[usize]) -> Result<Vec<Vec<LiteralValue>>, ExcelError> {
        let (rows, cols) = if self.by_col {
            (self.width, kept.len())
        } else {
            (kept.len(), self.width)
        };
        check_array_size(rows, cols)?;
        if kept.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = vec![vec![LiteralValue::Empty; cols]; rows];
        for (i, &line) in kept.iter().enumerate() {
            for (at, v) in &self.lines[line] {
                let (r, c) = if self.by_col {
                    (*at as usize, i)
                } else {
                    (i, *at as usize)
                };
                out[r][c] = v.clone();
            }
        }
        Ok(out)
    }
}

/// Texts joined with delimiters that take turns. Where the empty ones are kept, a blank cell is
/// one, and the result is `#VALUE!` past the characters a cell can hold: a range's blank cells
/// alone may reach that. (Where they are left out, the length is the caller's to check.)
pub struct JoinedTexts<'a> {
    delimiters: &'a [String],
    ignore_empty: bool,
    text: String,
    chars: usize,
    joined: u64,
}

impl<'a> JoinedTexts<'a> {
    pub fn new(delimiters: &'a [String], ignore_empty: bool) -> Self {
        Self {
            delimiters,
            ignore_empty,
            text: String::new(),
            chars: 0,
            joined: 0,
        }
    }

    fn too_long(&self) -> bool {
        !self.ignore_empty && self.chars > MAX_CELL_TEXT_CHARS
    }

    fn add(&mut self, text: &str) {
        if !self.ignore_empty {
            self.chars += text.chars().count();
        }
        if !self.too_long() {
            self.text.push_str(text);
        }
    }

    pub fn push(&mut self, text: &str) {
        if self.ignore_empty && text.is_empty() {
            return;
        }
        if self.joined > 0 && !self.delimiters.is_empty() {
            let turn = (self.joined - 1) % self.delimiters.len() as u64;
            let delimiters = self.delimiters;
            self.add(&delimiters[turn as usize]);
        }
        self.joined += 1;
        self.add(text);
    }

    /// `n` empty texts, one after another.
    pub fn push_blanks(&mut self, n: u64) {
        if self.ignore_empty {
            return;
        }
        if self.delimiters.iter().all(String::is_empty) {
            self.joined += n;
            return;
        }
        for _ in 0..n {
            // One delimiter at least has a character, so this ends within the limit.
            if self.too_long() {
                return;
            }
            self.push("");
        }
    }

    /// Every cell of `cells`, each written by `text`.
    pub fn push_cells(
        &mut self,
        cells: FilledCells,
        mut text: impl FnMut(LiteralValue) -> Result<String, ExcelError>,
    ) -> Result<(), ExcelError> {
        let mut next = 0;
        for (at, v) in cells.cells {
            self.push_blanks(at - next);
            self.push(&text(v)?);
            next = at + 1;
        }
        self.push_blanks(cells.len - next);
        Ok(())
    }

    pub fn finish(self) -> Result<String, ExcelError> {
        if self.too_long() {
            return Err(ExcelError::new_value());
        }
        Ok(self.text)
    }
}
