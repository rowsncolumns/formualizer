//! How large an array may be, asked before its values are built.
//!
//! A range may name every cell of a sheet, 2^34 of them, and an array holds its values one by
//! one. In a browser the engine has 4 GB in all, so a formula that asks for more than that is
//! answered with an error, before any of it is built. Sizes are multiplied in 64 bits: `usize`
//! has 32 in the browser, where a whole sheet's rows times its columns is 0.
//!
//! The limits lie above every array that could be built when they were set, with values of 72
//! bytes in the browser (now 32): one array ended at about 25 million values, a second one beside
//! it at about 17 million.

use formualizer_common::{ExcelError, ExcelErrorExtra, ExcelErrorKind};

/// The most values one array may have: 48 columns of a sheet's full height.
pub const MAX_ARRAY_VALUES: u64 = 48 << 20;

/// The most values one step may hold at once, its operands and its result together.
pub const MAX_VALUES_AT_ONCE: u64 = 2 * MAX_ARRAY_VALUES;

/// The most cells one formula may fill. A filled cell costs far more than a value of an array
/// does: a browser's 4 GB hold this many of them and no more. A column of a sheet's full height
/// and half of the next one.
pub const MAX_FILLED_CELLS: u64 = 3 << 19;

/// `#NUM!` for an array of more values than [`MAX_ARRAY_VALUES`]. Its size goes with the error, so
/// that a formula which would have shown the array can say `#SPILL!` where it does not fit.
pub fn check_array_size(rows: usize, cols: usize) -> Result<(), ExcelError> {
    check_held(&[], (rows, cols))
}

/// [`check_array_size`] for the array `result`, made while the arrays `operands` are still there.
pub fn check_held(operands: &[(usize, usize)], result: (usize, usize)) -> Result<(), ExcelError> {
    let values = |&(r, c): &(usize, usize)| (r as u64).saturating_mul(c as u64);
    let held = operands
        .iter()
        .chain([&result])
        .map(values)
        .fold(0u64, u64::saturating_add);
    if values(&result) <= MAX_ARRAY_VALUES && held <= MAX_VALUES_AT_ONCE {
        return Ok(());
    }
    Err(ExcelError::new(ExcelErrorKind::Num)
        .with_message("The array has too many values")
        .with_extra(ExcelErrorExtra::Spill {
            expected_rows: u32::try_from(result.0).unwrap_or(u32::MAX),
            expected_cols: u32::try_from(result.1).unwrap_or(u32::MAX),
        }))
}
