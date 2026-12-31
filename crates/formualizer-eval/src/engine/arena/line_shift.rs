//! What a row or column edit leaves of a formula that reads the same cells after it.
//!
//! A row put into a sheet moves every formula under it and every reference below the line, and
//! changes the answer of almost none of them: `=E5*F5` is `=E6*F6` on the same two cells. Such a
//! formula takes its new text here and keeps its result, where the general way renders it to a
//! tree, moves the references, stores it again, re-binds its edges and evaluates it.

use super::ast::{AstNodeData, AstNodeId, CompactRefType, SheetKey};
use super::data_store::DataStore;
use crate::engine::graph::editor::reference_adjuster::ShiftOperation;
use crate::{CellRef, SheetId};

/// An edit of lines: `count` rows or columns put in before the 0-based line `at`, or taken out
/// from it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineShift {
    pub(crate) sheet: SheetId,
    pub(crate) rows: bool,
    pub(crate) at: u32,
    pub(crate) count: u32,
    pub(crate) insert: bool,
}

impl From<&ShiftOperation> for LineShift {
    fn from(op: &ShiftOperation) -> Self {
        let (sheet, rows, at, count, insert) = match *op {
            ShiftOperation::InsertRows {
                sheet_id,
                before,
                count,
            } => (sheet_id, true, before, count, true),
            ShiftOperation::DeleteRows {
                sheet_id,
                start,
                count,
            } => (sheet_id, true, start, count, false),
            ShiftOperation::InsertColumns {
                sheet_id,
                before,
                count,
            } => (sheet_id, false, before, count, true),
            ShiftOperation::DeleteColumns {
                sheet_id,
                start,
                count,
            } => (sheet_id, false, start, count, false),
        };
        Self {
            sheet,
            rows,
            at,
            count,
            insert,
        }
    }
}

impl LineShift {
    /// The 0-based line `cell` is on, of the kind this moves.
    pub(crate) fn line_of(&self, cell: &CellRef) -> u32 {
        if self.rows {
            cell.coord.row()
        } else {
            cell.coord.col()
        }
    }

    /// The first 0-based line that moves.
    pub(crate) fn first_moved(&self) -> u32 {
        if self.insert {
            self.at
        } else {
            self.at + self.count
        }
    }

    /// Where a line that moves goes.
    pub(crate) fn moved(&self, line: u32) -> u32 {
        if self.insert {
            line + self.count
        } else {
            line - self.count
        }
    }

    /// Where the 1-based lines `start..=end` stand after the edit, when they are the same lines:
    /// all before the edit, or all moved by it. `None` where the edit puts a line between them,
    /// takes one out, or pushes one off the sheet.
    fn block(&self, start: u32, end: u32) -> Option<(u32, u32)> {
        let last = if self.rows { 1_048_576 } else { 16_384 };
        if start == 0 || end > last || end < start {
            return None;
        }
        if end <= self.at {
            return Some((start, end));
        }
        if start <= self.first_moved() {
            return None;
        }
        let (start, end) = (self.moved(start), self.moved(end));
        (end <= last).then_some((start, end))
    }
}

/// The formula as the edit leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShiftedFormula {
    pub(crate) id: AstNodeId,
    /// A range of it moved: its edges name places, not cells, and are bound again.
    pub(crate) ranges_moved: bool,
}

/// The functions whose answer is one value, made of the values they are given and nothing else:
/// not of where the formula or an argument stands, of what is hidden, of the time or of a text
/// that names a cell. In order, for a binary search.
const OF_VALUES_ALONE: &[&str] = &[
    "ABS",
    "ACOS",
    "ACOSH",
    "ACOT",
    "ACOTH",
    "AND",
    "ASIN",
    "ASINH",
    "ATAN",
    "ATAN2",
    "ATANH",
    "AVERAGE",
    "AVERAGEA",
    "CEILING",
    "CHAR",
    "CLEAN",
    "CODE",
    "COMBIN",
    "CONCAT",
    "CONCATENATE",
    "COS",
    "COSH",
    "COUNT",
    "COUNTA",
    "COUNTBLANK",
    "DATE",
    "DATEDIF",
    "DATEVALUE",
    "DAY",
    "DAYS",
    "DEGREES",
    "EDATE",
    "EOMONTH",
    "EVEN",
    "EXACT",
    "EXP",
    "FACT",
    "FALSE",
    "FIND",
    "FIXED",
    "FLOOR",
    "FV",
    "GCD",
    "HOUR",
    "IF",
    "IFERROR",
    "IFNA",
    "IFS",
    "INT",
    "IPMT",
    "ISBLANK",
    "ISERR",
    "ISERROR",
    "ISEVEN",
    "ISLOGICAL",
    "ISNA",
    "ISNONTEXT",
    "ISNUMBER",
    "ISODD",
    "ISTEXT",
    "LCM",
    "LEFT",
    "LEN",
    "LN",
    "LOG",
    "LOG10",
    "LOWER",
    "MAX",
    "MAXA",
    "MEDIAN",
    "MID",
    "MIN",
    "MINA",
    "MINUTE",
    "MOD",
    "MONTH",
    "MROUND",
    "N",
    "NA",
    "NOT",
    "NPER",
    "ODD",
    "OR",
    "PI",
    "PMT",
    "POWER",
    "PPMT",
    "PRODUCT",
    "PROPER",
    "PV",
    "QUOTIENT",
    "RADIANS",
    "REPLACE",
    "REPT",
    "RIGHT",
    "ROUND",
    "ROUNDDOWN",
    "ROUNDUP",
    "SEARCH",
    "SECOND",
    "SIGN",
    "SIN",
    "SINH",
    "SQRT",
    "STDEV",
    "STDEV.P",
    "STDEV.S",
    "STDEVP",
    "SUBSTITUTE",
    "SUM",
    "SUMSQ",
    "SWITCH",
    "T",
    "TAN",
    "TANH",
    "TEXT",
    "TEXTJOIN",
    "TIME",
    "TIMEVALUE",
    "TRIM",
    "TRUE",
    "TRUNC",
    "UPPER",
    "VALUE",
    "VAR",
    "VAR.P",
    "VAR.S",
    "VARP",
    "WEEKDAY",
    "WEEKNUM",
    "XOR",
    "YEAR",
];

/// Those of [`OF_VALUES_ALONE`] that make one value of a whole range. Any other makes an array of
/// one, whose place the edit may free or take.
const OVER_A_RANGE: &[&str] = &[
    "AND",
    "AVERAGE",
    "AVERAGEA",
    "CONCAT",
    "COUNT",
    "COUNTA",
    "COUNTBLANK",
    "GCD",
    "LCM",
    "MAX",
    "MAXA",
    "MEDIAN",
    "MIN",
    "MINA",
    "OR",
    "PRODUCT",
    "STDEV",
    "STDEV.P",
    "STDEV.S",
    "STDEVP",
    "SUM",
    "SUMSQ",
    "TEXTJOIN",
    "VAR",
    "VAR.P",
    "VAR.S",
    "VARP",
    "XOR",
];

/// Is `name` in the sorted list, in any case and with or without the prefix a file gives a newer
/// function?
fn listed(list: &[&str], name: &str) -> bool {
    let name = name.strip_prefix("_xlfn.").unwrap_or(name);
    let upper = |b: &u8| b.to_ascii_uppercase();
    list.binary_search_by(|have| have.bytes().cmp(name.as_bytes().iter().map(upper)))
        .is_ok()
}

impl DataStore {
    /// The formula `id` of a cell on `own` as `shift` leaves it, when it reads the same cells
    /// after the edit and so gives the same answer. `None` for every other formula, and for one
    /// this cannot tell: the caller moves its references and evaluates it.
    pub(crate) fn formula_with_the_same_cells(
        &mut self,
        id: AstNodeId,
        own: SheetId,
        shift: &LineShift,
    ) -> Option<ShiftedFormula> {
        let (cells_moved, ranges_moved) = self.reads_the_same_cells(id, own, shift)?;
        let id = if cells_moved || ranges_moved {
            self.with_moved_references(id, own, shift)
        } else {
            id
        };
        Some(ShiftedFormula { id, ranges_moved })
    }

    /// Whether a cell and whether a range of the formula moves; `None` when the formula may read
    /// other cells after the edit, or answer by where it stands.
    fn reads_the_same_cells(
        &self,
        id: AstNodeId,
        own: SheetId,
        shift: &LineShift,
    ) -> Option<(bool, bool)> {
        let (mut cells, mut ranges) = (false, false);
        // Each with whether a range may stand there.
        let mut stack = vec![(id, false)];
        while let Some((id, range_here)) = stack.pop() {
            match self.get_node(id)? {
                AstNodeData::Literal(_) => {}
                AstNodeData::Reference { ref_type, .. } => {
                    if matches!(ref_type, CompactRefType::Range { .. }) && !range_here {
                        return None;
                    }
                    let moved = shifted_reference(ref_type, own, shift)?;
                    if moved != *ref_type {
                        match ref_type {
                            CompactRefType::Cell { .. } => cells = true,
                            _ => ranges = true,
                        }
                    }
                }
                AstNodeData::UnaryOp { op_id, expr_id } => {
                    if !matches!(self.resolve_ast_string(*op_id), "+" | "-" | "%") {
                        return None;
                    }
                    stack.push((*expr_id, false));
                }
                AstNodeData::BinaryOp {
                    op_id,
                    left_id,
                    right_id,
                } => {
                    if !matches!(
                        self.resolve_ast_string(*op_id),
                        "+" | "-" | "*" | "/" | "^" | "&" | "=" | "<>" | "<" | ">" | "<=" | ">="
                    ) {
                        return None;
                    }
                    stack.push((*right_id, false));
                    stack.push((*left_id, false));
                }
                AstNodeData::Function { name_id, .. } => {
                    let name = self.resolve_ast_string(*name_id);
                    if !listed(OF_VALUES_ALONE, name) {
                        return None;
                    }
                    let over_a_range = listed(OVER_A_RANGE, name);
                    stack.extend(self.get_args(id)?.iter().map(|&arg| (arg, over_a_range)));
                }
                AstNodeData::Array { .. } => return None,
            }
        }
        Some((cells, ranges))
    }

    /// The formula with its references moved. Only for one [`Self::reads_the_same_cells`] passed.
    fn with_moved_references(
        &mut self,
        id: AstNodeId,
        own: SheetId,
        shift: &LineShift,
    ) -> AstNodeId {
        let Some(node) = self.get_node(id).cloned() else {
            return id;
        };
        match node {
            AstNodeData::Literal(_) | AstNodeData::Array { .. } => id,
            AstNodeData::Reference {
                original_id,
                ref_type,
            } => match shifted_reference(&ref_type, own, shift) {
                Some(moved) if moved != ref_type => {
                    self.asts_mut().insert(AstNodeData::Reference {
                        original_id,
                        ref_type: moved,
                    })
                }
                _ => id,
            },
            AstNodeData::UnaryOp { op_id, expr_id } => {
                let moved = self.with_moved_references(expr_id, own, shift);
                if moved == expr_id {
                    return id;
                }
                self.asts_mut().insert(AstNodeData::UnaryOp {
                    op_id,
                    expr_id: moved,
                })
            }
            AstNodeData::BinaryOp { .. } => {
                // A chain is as deep as it is long: walk its left spine with a loop.
                let (bottom, spine) = self.binary_chain(id);
                let mut before = bottom;
                let mut acc = self.with_moved_references(bottom, own, shift);
                for (link, op_id, right) in spine {
                    let right_id = self.with_moved_references(right, own, shift);
                    acc = if acc == before && right_id == right {
                        link
                    } else {
                        self.asts_mut().insert(AstNodeData::BinaryOp {
                            op_id,
                            left_id: acc,
                            right_id,
                        })
                    };
                    before = link;
                }
                acc
            }
            AstNodeData::Function { name_id, .. } => {
                let args = self.get_args(id).unwrap_or_default().to_vec();
                let moved: Vec<AstNodeId> = args
                    .iter()
                    .map(|&arg| self.with_moved_references(arg, own, shift))
                    .collect();
                if moved == args {
                    return id;
                }
                self.asts_mut().insert_function_named(name_id, moved)
            }
        }
    }
}

/// The reference as the edit leaves it, when it names the same cells; `None` when it does not, or
/// is no plain cell or range.
fn shifted_reference(
    reference: &CompactRefType,
    own: SheetId,
    shift: &LineShift,
) -> Option<CompactRefType> {
    let on = |sheet: &Option<SheetKey>| match sheet {
        None => Some(own),
        Some(SheetKey::Id(id)) => Some(*id),
        // A sheet the workbook does not hold, or the mark of a reference that is gone.
        Some(SheetKey::Name(_)) => None,
    };
    let mut moved = *reference;
    match &mut moved {
        CompactRefType::Cell {
            sheet, row, col, ..
        } => {
            if on(sheet)? != shift.sheet {
                return Some(moved);
            }
            let line = if shift.rows { row } else { col };
            *line = shift.block(*line, *line)?.0;
        }
        CompactRefType::Range {
            sheet,
            start_row,
            start_col,
            end_row,
            end_col,
            ..
        } => {
            if on(sheet)? != shift.sheet {
                return Some(moved);
            }
            let (start, end) = if shift.rows {
                (start_row, end_row)
            } else {
                (start_col, end_col)
            };
            (*start, *end) = shift.block(*start, *end)?;
        }
        _ => return None,
    }
    Some(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::sheet_registry::SheetRegistry;
    use formualizer_parse::parser::parse;

    fn after(text: &str, shift: LineShift) -> Option<(String, bool)> {
        let mut sheets = SheetRegistry::new();
        let own = sheets.id_for("Sheet1");
        sheets.id_for("Other");
        let mut store = DataStore::new();
        let id = store.store_ast(&parse(text).unwrap(), &sheets);
        let moved = store.formula_with_the_same_cells(id, own, &shift)?;
        let ast = store.retrieve_ast(moved.id, &sheets).unwrap();
        Some((
            formualizer_parse::pretty::canonical_formula(&ast),
            moved.ranges_moved,
        ))
    }

    fn rows(at: u32, count: u32, insert: bool) -> LineShift {
        LineShift {
            sheet: 0,
            rows: true,
            at,
            count,
            insert,
        }
    }

    #[test]
    fn a_formula_on_the_same_cells_takes_its_new_text() {
        let two_before_5 = rows(4, 2, true);
        let text = |t: &str| after(t, two_before_5).map(|(text, _)| text);
        assert_eq!(text("=E5*F5").as_deref(), Some("=E7 * F7"));
        assert_eq!(text("=E4*F5").as_deref(), Some("=E4 * F7"));
        assert_eq!(text("=E4*2").as_deref(), Some("=E4 * 2"));
        assert_eq!(text("=$E$5+Other!E5").as_deref(), Some("=$E$7 + Other!E5"));
        assert_eq!(after("=SUM(B5:E5)", two_before_5).unwrap().1, true);
        assert_eq!(after("=SUM(B1:B4)", two_before_5).unwrap().1, false);
        assert_eq!(after("=SUM(Other!B1:B9)", two_before_5).unwrap().1, false);
    }

    #[test]
    fn a_formula_whose_cells_or_answer_may_change_is_left_to_the_general_way() {
        let two_before_5 = rows(4, 2, true);
        for text in [
            // The edit puts lines into what it reads.
            "=SUM(B1:B9)",
            "=SUM(B:B)",
            "=SUM(B2:B)",
            // By where something stands.
            "=ROW()",
            "=ROW(E5)",
            "=E5+COLUMN()",
            "=OFFSET(E5,1,0)",
            "=INDIRECT(\"E5\")",
            "=CELL(\"row\",E5)",
            // An array, whose place the edit may free or take.
            "=B5:B6*2",
            "=IF(B5:B6>1,1,2)",
            "=B5:B6",
            "=SUM(B5:B6*2)",
            "=SEQUENCE(3)",
            "={1,2}",
            "=@B5:B6",
            // By the time, or by a name.
            "=NOW()",
            "=RAND()",
            "=Rate*E5",
            "=SUBTOTAL(109,B5:B6)",
            "=Gone!E5",
            "=NOBODYKNOWS(E5)",
            "=E1048576",
        ] {
            assert_eq!(after(text, two_before_5), None, "{text}");
        }
        let gone = rows(4, 2, false);
        for text in ["=E5", "=E6", "=SUM(B5:B6)", "=SUM(B4:B5)", "=SUM(B6:B7)"] {
            assert_eq!(after(text, gone), None, "{text}");
        }
        let left = |t: &str| after(t, gone).map(|(text, _)| text);
        assert_eq!(left("=E4+E7").as_deref(), Some("=E4 + E5"));
        assert_eq!(left("=SUM(B7:B8)").as_deref(), Some("=SUM(B5:B6)"));
    }

    #[test]
    fn columns_shift_as_rows_do() {
        let one_before_c = LineShift {
            sheet: 0,
            rows: false,
            at: 2,
            count: 1,
            insert: true,
        };
        let text = |t: &str| after(t, one_before_c).map(|(text, _)| text);
        assert_eq!(text("=B1+C1").as_deref(), Some("=B1 + D1"));
        assert_eq!(text("=SUM(C1:D9)").as_deref(), Some("=SUM(D1:E9)"));
        assert_eq!(text("=SUM(B1:C1)"), None);
        assert_eq!(text("=SUM(3:3)"), None);
        assert_eq!(text("=XFD1"), None);
    }

    #[test]
    fn a_long_chain_is_walked_without_a_call_for_each_link() {
        let mut text = String::from("=E5");
        for _ in 0..20_000 {
            text.push_str("+E5");
        }
        let mut sheets = SheetRegistry::new();
        let own = sheets.id_for("Sheet1");
        let mut store = DataStore::new();
        let id = store.store_ast(&parse(&text).unwrap(), &sheets);
        let moved = store.formula_with_the_same_cells(id, own, &rows(4, 1, true));
        assert_ne!(moved.unwrap().id, id);
    }

    #[test]
    fn the_lists_are_in_order() {
        assert!(OF_VALUES_ALONE.is_sorted());
        assert!(OVER_A_RANGE.is_sorted());
        assert!(
            OVER_A_RANGE
                .iter()
                .all(|name| listed(OF_VALUES_ALONE, name))
        );
        assert!(listed(OF_VALUES_ALONE, "_xlfn.stdev.s"));
        assert!(!listed(OF_VALUES_ALONE, "ROW"));
    }
}
