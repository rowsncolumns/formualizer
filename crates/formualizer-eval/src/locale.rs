/// Locale contract for the engine.
///
/// Milestone 0 intentionally uses an invariant locale:
///
/// - Numeric text is read as en-US Excel reads it: `.` decimal separator, `,` thousands
///   separators, `$` and `€`, accounting parentheses, a percent sign and fractions
///   (`"$1,000"` -> 1000, `"(5)"` -> -5, `"90%"` -> 0.9, `"1 1/2"` -> 1.5).
/// - Strings are case-folded with ASCII-only rules (`to_ascii_lowercase`).
///
/// This means locale-dependent inputs like `"1.234,56"` are *not* interpreted as numbers.
/// Callers should surface `#VALUE!` for locale-dependent numeric coercions (e.g. `VALUE()`)
/// rather than silently producing a wrong number.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Locale;

impl Locale {
    pub const fn invariant() -> Self {
        Locale
    }

    /// The number Excel reads the text as in a numeric context (en-US): `VALUE("$1,000")`,
    /// `"50%"*1`, `--"(5)"`, `"1 1/2"+0`. Dates and times are
    /// [`crate::coercion::parse_date_time_text`]'s.
    pub fn parse_number_invariant(&self, s: &str) -> Option<f64> {
        crate::number_text::read_number(s)
    }

    /// Case folding for comparisons; invariant = Unicode lower, so `="ÜBER"="über"` is TRUE as in
    /// Excel and agrees with what `COUNTIF` and the lookups match.
    pub fn fold_case_invariant(&self, s: &str) -> String {
        s.to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::Locale;

    #[test]
    fn parse_number_invariant_supports_percent_suffix() {
        let loc = Locale::invariant();
        assert_eq!(loc.parse_number_invariant("90%"), Some(0.9));
        assert_eq!(loc.parse_number_invariant(" 90.5% "), Some(0.905));
        assert_eq!(loc.parse_number_invariant("90 %"), Some(0.9));
    }

    #[test]
    fn parse_number_invariant_accepts_excel_numeric_text() {
        let loc = Locale::invariant();
        assert_eq!(loc.parse_number_invariant("1,000"), Some(1000.0));
        assert_eq!(loc.parse_number_invariant("$1,000.50"), Some(1000.5));
        assert_eq!(loc.parse_number_invariant("-$5"), Some(-5.0));
        assert_eq!(loc.parse_number_invariant("$-5"), Some(-5.0));
        assert_eq!(loc.parse_number_invariant("(5)"), Some(-5.0));
        assert_eq!(loc.parse_number_invariant("(12.5%)"), Some(-0.125));
        assert_eq!(loc.parse_number_invariant("1e3"), Some(1000.0));
        assert_eq!(loc.parse_number_invariant(".5"), Some(0.5));
        assert_eq!(loc.parse_number_invariant("5."), Some(5.0));
        assert_eq!(loc.parse_number_invariant(" 5 "), Some(5.0));
        assert_eq!(loc.parse_number_invariant("+7"), Some(7.0));
    }

    #[test]
    fn parse_number_invariant_rejects_non_numeric_text() {
        let loc = Locale::invariant();
        for s in [
            "", "abc", "TRUE", "1,,000", "1,000,", ",100", "0x10", "1/2/2024", "$", "()", "inf",
            "NaN", "1e", "1.2.3",
        ] {
            assert_eq!(loc.parse_number_invariant(s), None, "{s:?}");
        }
    }

    #[test]
    fn parse_number_invariant_rejects_invalid_percent_text() {
        let loc = Locale::invariant();
        assert_eq!(loc.parse_number_invariant("abc%"), None);
        assert_eq!(loc.parse_number_invariant("%"), None);
        assert_eq!(loc.parse_number_invariant("90% trailing"), None);
    }
}
