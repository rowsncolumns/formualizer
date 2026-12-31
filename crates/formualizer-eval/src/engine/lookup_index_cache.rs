use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use formualizer_common::{ExcelError, LiteralValue, SheetId};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::builtins::lookup::lookup_utils::cmp_for_lookup;
use crate::engine::range_view::RangeView;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct LookupIndexKey {
    pub(crate) sheet_id: SheetId,
    pub(crate) start_row: u32,
    pub(crate) start_col: u32,
    pub(crate) end_row: u32,
    pub(crate) end_col: u32,
    pub(crate) axis: LookupAxis,
    pub(crate) snapshot_id: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum LookupAxis {
    ColumnInView(usize),
    RowInView(usize),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LookupHashKey {
    Number(u64),
    Text(Box<str>),
    Boolean(bool),
    Empty,
}

impl Hash for LookupHashKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Number(bits) => {
                0u8.hash(state);
                well_spread(*bits).hash(state);
            }
            Self::Text(text) => {
                1u8.hash(state);
                text.hash(state);
            }
            Self::Boolean(value) => {
                2u8.hash(state);
                value.hash(state);
            }
            Self::Empty => {
                3u8.hash(state);
            }
        }
    }
}

/// A number's bits, all of which tell in its lowest ones too. The low bits of a whole number are
/// zeros, and `FxHasher`, which only multiplies, hands them on: the map, which goes by the lowest
/// bits of a hash, had a column of whole numbers in one place, and took the square of its cells to
/// build. One round of MurmurHash3's finish: the high half onto the low, a product, and once more.
fn well_spread(bits: u64) -> u64 {
    let folded = (bits ^ (bits >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    folded ^ (folded >> 33)
}

impl LookupHashKey {
    pub(crate) fn from_literal(value: &LiteralValue) -> Option<Self> {
        match value {
            LiteralValue::Number(n) => Some(Self::Number(steps_near(*n)[0])),
            LiteralValue::Int(i) => Some(Self::Number(steps_near(*i as f64)[0])),
            LiteralValue::Text(s) => Some(Self::Text(s.to_lowercase().into_boxed_str())),
            LiteralValue::Boolean(b) => Some(Self::Boolean(*b)),
            LiteralValue::Empty => Some(Self::Empty),
            LiteralValue::Error(_)
            | LiteralValue::Array(_)
            | LiteralValue::Date(_)
            | LiteralValue::DateTime(_)
            | LiteralValue::Time(_)
            | LiteralValue::Duration(_)
            | LiteralValue::Pending => None,
        }
    }
}

/// An exact lookup takes two numbers less than 1e-12 apart for one ([`cmp_for_lookup`]), so the
/// index files a number under the step of 2^-38 (3.6e-12) nearest to it, the first of these, and
/// a lookup value near the edge of its step reads the one beyond too, the second. From 2^14 on
/// two numbers are never that close unless they are equal, and each is filed under its own bits.
fn steps_near(n: f64) -> SmallVec<[u64; 2]> {
    const STEPS_IN_ONE: f64 = (1u64 << 38) as f64;
    /// 1e-12 in steps, rounded up.
    const REACH: f64 = 0.28;
    if n.is_nan() || n.abs() >= f64::from(1u32 << 14) {
        return SmallVec::from_slice(&[n.to_bits()]);
    }
    let at = n * STEPS_IN_ONE;
    let step = at.round();
    let mut steps = SmallVec::from_slice(&[step as i64 as u64]);
    if at - step + REACH > 0.5 {
        steps.push((step as i64 + 1) as u64);
    } else if at - step - REACH < -0.5 {
        steps.push((step as i64 - 1) as u64);
    }
    steps
}

#[derive(Debug, Clone, Default)]
pub struct DuplicateIndices {
    pub(crate) first: usize,
    pub(crate) last: usize,
    pub(crate) all: SmallVec<[usize; 1]>,
}

pub struct LookupIndex {
    pub(crate) len: usize,
    pub(crate) bytes: usize,
    pub(crate) entries: FxHashMap<LookupHashKey, DuplicateIndices>,
    pub(crate) cell_values: Box<[LiteralValue]>,
}

impl LookupIndex {
    pub(crate) fn build(
        view: &RangeView<'_>,
        axis: LookupAxis,
    ) -> Result<BuildOutcome, ExcelError> {
        let (rows, cols) = view.dims();
        let len = match axis {
            LookupAxis::ColumnInView(col) => {
                if col >= cols {
                    return Ok(BuildOutcome::Degenerate);
                }
                rows
            }
            LookupAxis::RowInView(row) => {
                if row >= rows {
                    return Ok(BuildOutcome::Degenerate);
                }
                cols
            }
        };
        if len == 0 {
            return Ok(BuildOutcome::Degenerate);
        }

        let mut entries: FxHashMap<LookupHashKey, DuplicateIndices> = FxHashMap::default();
        let mut cell_values = Vec::with_capacity(len);
        let mut error_count = 0usize;

        for idx in 0..len {
            let (row, col) = match axis {
                LookupAxis::ColumnInView(col) => (idx, col),
                LookupAxis::RowInView(row) => (row, idx),
            };
            let mut value = view.get_cell(row, col);
            // A date or a time is found by the number it is stored as.
            if matches!(
                value,
                LiteralValue::Date(_)
                    | LiteralValue::DateTime(_)
                    | LiteralValue::Time(_)
                    | LiteralValue::Duration(_)
            ) && let Some(Some(stored)) =
                view.sub_view(row, col, 1, 1).slice_numbers(0, 1).first()
            {
                value = LiteralValue::Number(stored.value(0));
            }
            if matches!(value, LiteralValue::Error(_)) {
                error_count += 1;
            }
            if let Some(key) = LookupHashKey::from_literal(&value) {
                let dups = entries.entry(key).or_insert_with(|| DuplicateIndices {
                    first: idx,
                    last: idx,
                    all: SmallVec::new(),
                });
                if dups.all.is_empty() {
                    dups.first = idx;
                }
                dups.last = idx;
                dups.all.push(idx);
            }
            cell_values.push(value);
        }

        if error_count > 0 {
            return Ok(BuildOutcome::ErrorInLookupAxis);
        }

        let bytes = estimate_bytes(len, entries.len());
        Ok(BuildOutcome::Built(Self {
            len,
            bytes,
            entries,
            cell_values: cell_values.into_boxed_slice(),
        }))
    }

    /// The first cell an exact match finds: the one a walk of the cells finds
    /// (`find_exact_index_in_view`), which answers instead while there is no index.
    pub(crate) fn find_first_exact(&self, needle: &LiteralValue) -> Option<usize> {
        let Some(n) = number_of(needle) else {
            let same = self.entries.get(&LookupHashKey::from_literal(needle)?)?;
            return Some(same.first);
        };
        steps_near(n)
            .into_iter()
            .filter_map(|step| {
                let near = self.entries.get(&LookupHashKey::Number(step))?;
                near.all
                    .iter()
                    .copied()
                    .find(|&idx| cmp_for_lookup(needle, &self.cell_values[idx]) == Some(0))
            })
            .min()
    }
}

fn number_of(value: &LiteralValue) -> Option<f64> {
    match value {
        LiteralValue::Number(n) => Some(*n),
        LiteralValue::Int(i) => Some(*i as f64),
        _ => None,
    }
}

pub(crate) fn estimate_bytes(len: usize, entries: usize) -> usize {
    len.saturating_mul(std::mem::size_of::<LiteralValue>().saturating_add(8))
        .saturating_add(entries.saturating_mul(96))
        .saturating_add(256)
}

pub(crate) enum BuildOutcome {
    Built(LookupIndex),
    ErrorInLookupAxis,
    Degenerate,
}

const LOOKUP_INDEX_BUILD_THRESHOLD: u32 = 3;
const CALL_COUNT_PRUNE_LIMIT: usize = 4096;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LookupIndexCacheReport {
    pub(crate) builds: usize,
    pub(crate) hits: usize,
    pub(crate) misses: usize,
    pub(crate) skipped_volatile: usize,
    pub(crate) skipped_error: usize,
    pub(crate) skipped_tiny: usize,
    pub(crate) skipped_cap: usize,
    pub(crate) skipped_below_threshold: usize,
    pub(crate) bytes_in_cache: usize,
    pub(crate) entries_count: usize,
}

pub struct LookupIndexCache {
    inner: RwLock<FxHashMap<LookupIndexKey, Arc<LookupIndex>>>,
    call_counts: RwLock<FxHashMap<LookupIndexKey, u32>>,
    volatile_keys: RwLock<FxHashMap<LookupIndexKey, ()>>,
    build_threshold: u32,
    bytes_in_use: AtomicUsize,
    max_bytes: usize,
    builds: AtomicUsize,
    hits: AtomicUsize,
    misses: AtomicUsize,
    skipped_volatile: AtomicUsize,
    skipped_error: AtomicUsize,
    skipped_tiny: AtomicUsize,
    skipped_cap: AtomicUsize,
    skipped_below_threshold: AtomicUsize,
}

fn volatile_key(mut key: LookupIndexKey) -> LookupIndexKey {
    key.snapshot_id = 0;
    key
}

impl LookupIndexCache {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            inner: RwLock::new(FxHashMap::default()),
            call_counts: RwLock::new(FxHashMap::default()),
            volatile_keys: RwLock::new(FxHashMap::default()),
            build_threshold: LOOKUP_INDEX_BUILD_THRESHOLD,
            bytes_in_use: AtomicUsize::new(0),
            max_bytes,
            builds: AtomicUsize::new(0),
            hits: AtomicUsize::new(0),
            misses: AtomicUsize::new(0),
            skipped_volatile: AtomicUsize::new(0),
            skipped_error: AtomicUsize::new(0),
            skipped_tiny: AtomicUsize::new(0),
            skipped_cap: AtomicUsize::new(0),
            skipped_below_threshold: AtomicUsize::new(0),
        }
    }

    pub(crate) fn get(&self, key: &LookupIndexKey) -> Option<Arc<LookupIndex>> {
        let found = self
            .inner
            .read()
            .ok()
            .and_then(|guard| guard.get(key).cloned());
        if found.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        found
    }

    pub(crate) fn should_build(&self, key: LookupIndexKey) -> bool {
        let Ok(mut guard) = self.call_counts.write() else {
            self.skipped_below_threshold.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        if guard.len() > CALL_COUNT_PRUNE_LIMIT {
            guard.retain(|existing_key, _| existing_key.snapshot_id == key.snapshot_id);
        }
        let count = guard.entry(key).or_insert(0);
        *count = count.saturating_add(1);
        if *count <= self.build_threshold {
            self.skipped_below_threshold.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }

    pub(crate) fn would_exceed_cap(&self, bytes: usize) -> bool {
        self.bytes_in_use
            .load(Ordering::Relaxed)
            .saturating_add(bytes)
            > self.max_bytes
    }

    pub(crate) fn is_known_volatile(&self, key: &LookupIndexKey) -> bool {
        let volatile_key = volatile_key(*key);
        self.volatile_keys
            .read()
            .map(|guard| guard.contains_key(&volatile_key))
            .unwrap_or(false)
    }

    pub(crate) fn note_volatile_key(&self, key: LookupIndexKey) {
        if let Ok(mut guard) = self.volatile_keys.write() {
            if guard.len() > CALL_COUNT_PRUNE_LIMIT {
                guard.clear();
            }
            guard.insert(volatile_key(key), ());
        }
    }

    pub(crate) fn insert_if_room(
        &self,
        key: LookupIndexKey,
        index: LookupIndex,
    ) -> Option<Arc<LookupIndex>> {
        let bytes = index.bytes;
        let current = self.bytes_in_use.load(Ordering::Relaxed);
        if current.saturating_add(bytes) > self.max_bytes {
            self.skipped_cap.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let index = Arc::new(index);
        if let Ok(mut guard) = self.inner.write() {
            if let Some(existing) = guard.get(&key) {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Some(existing.clone());
            }
            guard.insert(key, index.clone());
            self.bytes_in_use.fetch_add(bytes, Ordering::Relaxed);
            self.builds.fetch_add(1, Ordering::Relaxed);
            Some(index)
        } else {
            None
        }
    }

    pub(crate) fn note_skipped_volatile(&self) {
        self.skipped_volatile.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_skipped_error(&self) {
        self.skipped_error.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_skipped_tiny(&self) {
        self.skipped_tiny.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_skipped_cap(&self) {
        self.skipped_cap.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn reset_counters(&self) {
        self.builds.store(0, Ordering::Relaxed);
        self.hits.store(0, Ordering::Relaxed);
        self.misses.store(0, Ordering::Relaxed);
        self.skipped_volatile.store(0, Ordering::Relaxed);
        self.skipped_error.store(0, Ordering::Relaxed);
        self.skipped_tiny.store(0, Ordering::Relaxed);
        self.skipped_cap.store(0, Ordering::Relaxed);
        self.skipped_below_threshold.store(0, Ordering::Relaxed);
    }

    pub(crate) fn report(&self) -> LookupIndexCacheReport {
        let entries_count = self
            .inner
            .read()
            .map(|guard| guard.len())
            .unwrap_or_default();
        LookupIndexCacheReport {
            builds: self.builds.load(Ordering::Relaxed),
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            skipped_volatile: self.skipped_volatile.load(Ordering::Relaxed),
            skipped_error: self.skipped_error.load(Ordering::Relaxed),
            skipped_tiny: self.skipped_tiny.load(Ordering::Relaxed),
            skipped_cap: self.skipped_cap.load(Ordering::Relaxed),
            skipped_below_threshold: self.skipped_below_threshold.load(Ordering::Relaxed),
            bytes_in_cache: self.bytes_in_use.load(Ordering::Relaxed),
            entries_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustc_hash::{FxHashSet, FxHasher};

    /// The places a map of `slots` puts these numbers in: it goes by the lowest bits of a hash.
    fn places(numbers: impl Iterator<Item = f64>, slots: u64) -> usize {
        numbers
            .map(|n| {
                let mut hasher = FxHasher::default();
                LookupHashKey::from_literal(&LiteralValue::Number(n))
                    .expect("a number has a key")
                    .hash(&mut hasher);
                hasher.finish() % slots
            })
            .collect::<FxHashSet<_>>()
            .len()
    }

    #[test]
    fn whole_numbers_stand_all_over_the_index() {
        // 4,096 numbers thrown at 4,096 places by chance fall on some 2,590 of them.
        for first in [1, 40_000, 5_000_000] {
            let whole = (first..first + 4_096).map(f64::from);
            assert!(places(whole, 4_096) > 2_000, "from {first}");
        }
        let halves = (0..4_096).map(|n| f64::from(n) * 0.5);
        assert!(places(halves, 4_096) > 2_000);
    }
}
