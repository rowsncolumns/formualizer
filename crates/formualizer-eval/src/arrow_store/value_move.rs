//! Values carried from row to row inside a column.
//!
//! A sort of many rows moves values and changes none. Written cell by cell each is read out,
//! keyed and laid over its chunk; here the lanes of a column are put together once from the
//! lanes they are.

use super::*;
use arrow_array::builder::ArrayBuilder;

/// No row lands on this one.
const NONE: u32 = u32::MAX;

/// Which row's value each row of a rectangle takes: `sources[i]` goes to `dest[i]`, 0-based.
/// Both name the same rows, each once.
pub(crate) struct RowMoves {
    first: u32,
    /// By the row's distance from `first`.
    from: Vec<u32>,
}

impl RowMoves {
    /// `None` where the two do not name the same rows.
    pub(crate) fn new(dest: &[u32], sources: &[u32]) -> Option<Self> {
        let (first, last) = (*dest.iter().min()?, *dest.iter().max()?);
        if dest.len() != sources.len() {
            return None;
        }
        let height = (last - first) as usize + 1;
        let (mut from, mut read) = (vec![NONE; height], vec![false; height]);
        for (&to, &source) in dest.iter().zip(sources) {
            let at = source.checked_sub(first)? as usize;
            if std::mem::replace(read.get_mut(at)?, true) {
                return None;
            }
            let landed = &mut from[(to - first) as usize];
            if std::mem::replace(landed, source) != NONE {
                return None;
            }
        }
        // Each row read once, and each written once: the rows read are the rows written.
        let same = from
            .iter()
            .zip(&read)
            .all(|(&from, &read)| (from != NONE) == read);
        same.then_some(Self { first, from })
    }

    pub(crate) fn first(&self) -> u32 {
        self.first
    }

    pub(crate) fn last(&self) -> u32 {
        self.first + (self.from.len() as u32 - 1)
    }

    /// The row whose value `row` takes, where that is another.
    pub(crate) fn source_of(&self, row: u32) -> Option<u32> {
        let at = row.checked_sub(self.first)? as usize;
        let from = *self.from.get(at)?;
        (from != NONE && from != row).then_some(from)
    }

    /// The moves that are not to the row's own place: `(dest, source)`.
    pub(crate) fn pairs(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        (self.first..=self.last()).filter_map(|row| Some((row, self.source_of(row)?)))
    }
}

/// The lanes of a chunk, to read a value at an offset.
struct Lanes<'a> {
    tags: &'a [u8],
    numbers: Option<&'a Float64Array>,
    booleans: Option<&'a BooleanArray>,
    texts: Option<&'a StringArray>,
    errors: Option<&'a UInt8Array>,
}

impl<'a> Lanes<'a> {
    fn of(chunk: &'a ColumnChunk) -> Self {
        Self {
            tags: chunk.type_tag.values(),
            numbers: chunk.numbers.as_deref(),
            booleans: chunk.booleans.as_deref(),
            texts: chunk.text.as_ref().and_then(|a| a.as_any().downcast_ref()),
            errors: chunk.errors.as_deref(),
        }
    }
}

/// The lanes of a chunk being put together: each is made from the first value of its kind on.
struct NewLanes {
    len: usize,
    tags: UInt8Builder,
    numbers: Option<Float64Builder>,
    booleans: Option<BooleanBuilder>,
    texts: Option<StringBuilder>,
    errors: Option<UInt8Builder>,
    counts: ColumnChunkMeta,
}

/// The builder in `lane`, with a null for each of the `held` rows before where it is new.
macro_rules! lane {
    ($lane:expr, $held:expr, $new:expr) => {{
        $lane.get_or_insert_with(|| {
            let mut lane = $new;
            for _ in 0..$held {
                lane.append_null();
            }
            lane
        })
    }};
}

impl NewLanes {
    fn new(len: usize) -> Self {
        Self {
            len,
            tags: UInt8Builder::with_capacity(len),
            numbers: None,
            booleans: None,
            texts: None,
            errors: None,
            counts: ColumnChunkMeta {
                len,
                non_null_num: 0,
                non_null_bool: 0,
                non_null_text: 0,
                non_null_err: 0,
            },
        }
    }

    /// Adds the value `lanes` hold at `off`; the blank where there are none.
    fn push(&mut self, lanes: Option<&Lanes<'_>>, off: usize) {
        let held = self.tags.len();
        let len = self.len;
        let tag = lanes
            .and_then(|lanes| lanes.tags.get(off))
            .map_or(TypeTag::Empty, |&tag| TypeTag::from_u8(tag));
        let (mut number, mut boolean, mut text, mut error) = (None, None, None, None);
        if let Some(lanes) = lanes {
            match tag {
                TypeTag::Number | TypeTag::DateTime | TypeTag::Duration => {
                    number = lanes
                        .numbers
                        .filter(|a| a.is_valid(off))
                        .map(|a| a.value(off));
                }
                TypeTag::Boolean => {
                    boolean = lanes
                        .booleans
                        .filter(|a| a.is_valid(off))
                        .map(|a| a.value(off));
                }
                TypeTag::Text => {
                    text = lanes
                        .texts
                        .filter(|a| a.is_valid(off))
                        .map(|a| a.value(off));
                }
                TypeTag::Error => {
                    error = lanes
                        .errors
                        .filter(|a| a.is_valid(off))
                        .map(|a| a.value(off));
                }
                TypeTag::Empty | TypeTag::Pending => {}
            }
        }
        if number.is_some() {
            lane!(self.numbers, held, Float64Builder::with_capacity(len));
            self.counts.non_null_num += 1;
        }
        if boolean.is_some() {
            lane!(self.booleans, held, BooleanBuilder::with_capacity(len));
            self.counts.non_null_bool += 1;
        }
        if text.is_some() {
            lane!(self.texts, held, StringBuilder::with_capacity(len, len * 8));
            self.counts.non_null_text += 1;
        }
        if error.is_some() {
            lane!(self.errors, held, UInt8Builder::with_capacity(len));
            self.counts.non_null_err += 1;
        }
        self.tags.append_value(tag as u8);
        if let Some(lane) = &mut self.numbers {
            lane.append_option(number);
        }
        if let Some(lane) = &mut self.booleans {
            lane.append_option(boolean);
        }
        if let Some(lane) = &mut self.texts {
            lane.append_option(text);
        }
        if let Some(lane) = &mut self.errors {
            lane.append_option(error);
        }
    }

    fn put_into(mut self, chunk: &mut ColumnChunk) {
        chunk.type_tag = Arc::new(self.tags.finish());
        chunk.numbers = self.numbers.map(|mut lane| Arc::new(lane.finish()));
        chunk.booleans = self.booleans.map(|mut lane| Arc::new(lane.finish()));
        chunk.text = self
            .texts
            .map(|mut lane| Arc::new(lane.finish()) as ArrayRef);
        chunk.errors = self.errors.map(|mut lane| Arc::new(lane.finish()));
        chunk.meta = self.counts;
        chunk.overlay.clear();
        chunk.forget_lowered_text();
    }
}

impl ArrowSheet {
    /// Whether what a formula or an array computed is held in the column `col` at one of `rows`.
    pub(crate) fn computed_among(&self, col: usize, rows: impl IntoIterator<Item = u32>) -> bool {
        let Some(column) = self.columns.get(col) else {
            return false;
        };
        let computed = |chunk: usize| column.chunk(chunk).map(|c| &c.computed_overlay);
        if (0..self.chunk_starts.len()).all(|c| computed(c).is_none_or(|held| held.is_empty())) {
            return false;
        }
        rows.into_iter().any(|row| {
            self.chunk_of_row(row as usize).is_some_and(|(chunk, off)| {
                computed(chunk).is_some_and(|held| held.get_scalar(off).is_some())
            })
        })
    }

    /// Carries the values of the column `col` from row to row as `moves` says. The rows `keeps`
    /// names keep what they hold, and no other row may take it.
    pub(crate) fn move_column_values(
        &mut self,
        col: usize,
        moves: &RowMoves,
        keeps: &dyn Fn(u32) -> bool,
    ) {
        if col >= self.columns.len() {
            return;
        }
        self.ensure_row_capacity(moves.last() as usize + 1);
        let place = |sheet: &Self, row: u32| sheet.chunk_of_row(row as usize);
        let (Some((first, _)), Some((last, _))) =
            (place(self, moves.first()), place(self, moves.last()))
        else {
            return;
        };
        for chunk in first..=last {
            // What was typed over the chunk, into its lanes.
            self.maybe_compact_chunk(col, chunk, 0, 1);
        }
        let mut made: Vec<(usize, NewLanes)> = Vec::with_capacity(last - first + 1);
        {
            let column = &self.columns[col];
            let lanes: Vec<Option<Lanes<'_>>> = (first..=last)
                .map(|c| column.chunk(c).map(Lanes::of))
                .collect();
            if lanes.iter().all(Option::is_none) {
                return;
            }
            for chunk in first..=last {
                let start = self.chunk_starts.get(chunk).copied().unwrap_or(0);
                let end = self.chunk_starts.get(chunk + 1).copied();
                let len = end.unwrap_or(self.nrows as usize).saturating_sub(start);
                let mut new = NewLanes::new(len);
                for off in 0..len {
                    let row = (start + off) as u32;
                    let source = moves.source_of(row).filter(|_| !keeps(row));
                    let (from, off) = match source.and_then(|row| place(self, row)) {
                        Some(from) => from,
                        None => (chunk, off),
                    };
                    new.push(lanes[from - first].as_ref(), off);
                }
                made.push((chunk, new));
            }
        }
        for (chunk, new) in made {
            if let Some(held) = self.ensure_column_chunk_mut(col, chunk) {
                new.put_into(held);
            }
        }
    }
}
