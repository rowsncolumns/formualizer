//! Whole columns read next to each other.
//!
//! `A:A` is read down to its last stored row. Where a formula goes through two of them row by row
//! (`(A:A="")*(B:B>0)`, `FILTER(A:A,B:B=1)`) and one is filled further than the other, the rows
//! below the shorter one are blank cells, as every row below a column's data is. So before such a
//! formula is computed, those references are given one end: the last stored row of the longest.
//! `(A:A="")*(B:B>0)` becomes `(A1:A900="")*(B1:B900>0)`. No array becomes longer by it, only the
//! rows that one operand lacked are now there. Whole rows (`1:1`) are treated the same.

use crate::engine::arena::{AstNodeData, AstNodeId, DataStore};
use crate::function::FnCaps;
use crate::interpreter::Interpreter;
use formualizer_common::LiteralValue;
use formualizer_parse::parser::{ASTNode, ASTNodeType, ReferenceType};

/// A formula of more parts than this is computed as it is written.
const MOST_PARTS: usize = 500;

/// Which arguments of a function are gone through row by row with what is around the call.
enum Rows {
    /// All of them, with each other too (`IF`).
    All,
    /// Those at these positions, each by itself: `COUNTIF(A:A,B:B)` counts for each cell of `B:B`.
    Of(fn(usize) -> bool),
    None,
}

fn rows_of(interp: &Interpreter<'_>, name: &str) -> Rows {
    listed(name).unwrap_or_else(|| {
        let Some(fun) = interp.context.get_function("", name) else {
            return Rows::None;
        };
        // `name` may be another name of it.
        listed(fun.name()).unwrap_or(if fun.caps().contains(FnCaps::ELEMENTWISE) {
            Rows::All
        } else {
            Rows::None
        })
    })
}

fn listed(name: &str) -> Option<Rows> {
    match name {
        "BASE" | "CHOOSE" | "CORREL" | "COVARIANCE.P" | "COVARIANCE.S" | "DECIMAL" | "FILTER"
        | "FORECAST.LINEAR" | "GROUPBY" | "GROWTH" | "HSTACK" | "IF" | "IFERROR" | "IFNA"
        | "IFS" | "INTERCEPT" | "LINEST" | "LOGEST" | "MAP" | "PEARSON" | "PIVOTBY" | "RSQ"
        | "SLOPE" | "SORTBY" | "STEYX" | "SUMPRODUCT" | "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2"
        | "SWITCH" | "T.TEST" | "TREND" => Some(Rows::All),
        "AVERAGEIF" | "COUNTIF" | "SUMIF" => Some(Rows::Of(|i| i == 1)),
        "COUNTIFS" => Some(Rows::Of(|i| i % 2 == 1)),
        "AVERAGEIFS" | "MAXIFS" | "MINIFS" | "SUMIFS" => Some(Rows::Of(|i| i > 0 && i % 2 == 0)),
        "HLOOKUP" | "LOOKUP" | "MATCH" | "SORT" | "VLOOKUP" | "XLOOKUP" | "XMATCH" => {
            Some(Rows::Of(|i| i == 0))
        }
        _ => None,
    }
}

fn is_row_by_row(op: &str) -> bool {
    !matches!(op, ":" | " " | "," | "@" | "#")
}

/// Asked of every formula: can it hold two whole columns read next to each other?
pub(crate) fn may_need_one_end(interp: &Interpreter<'_>, id: AstNodeId, data: &DataStore) -> bool {
    let mut seen = Seen::default();
    seen.look(id, data, &|_| false);
    if seen.parts > MOST_PARTS || !seen.open || seen.ranges < 2 {
        return false;
    }
    if !seen.together {
        seen.look(id, data, &|name| matches!(rows_of(interp, name), Rows::All));
    }
    seen.together
}

#[derive(Default)]
struct Seen {
    parts: usize,
    ranges: usize,
    open: bool,
    /// Something goes through its operands row by row.
    together: bool,
}

impl Seen {
    fn look(&mut self, id: AstNodeId, data: &DataStore, row_by_row: &dyn Fn(&str) -> bool) {
        self.parts += 1;
        if self.parts > 2 * MOST_PARTS {
            return;
        }
        match data.get_node(id) {
            Some(AstNodeData::Reference { .. }) => {
                self.open |= data.reference_is_open(id);
                self.ranges += 1;
            }
            Some(AstNodeData::UnaryOp { expr_id, .. }) => self.look(*expr_id, data, row_by_row),
            Some(AstNodeData::BinaryOp {
                left_id, right_id, ..
            }) => {
                self.together = true;
                self.look(*left_id, data, row_by_row);
                self.look(*right_id, data, row_by_row);
            }
            Some(AstNodeData::Function { name_id, .. }) => {
                let args = data.get_args(id).unwrap_or_default();
                self.together |= args.len() > 1 && row_by_row(data.resolve_ast_string(*name_id));
                for arg in args {
                    self.look(*arg, data, row_by_row);
                }
            }
            _ => {}
        }
    }
}

/// `formula` with one end for the references that are read next to each other, where they have
/// none and differ; `None` when there are no such references.
pub(crate) fn with_one_end(interp: &Interpreter<'_>, formula: &ASTNode) -> Option<ASTNode> {
    if !has_open_range(formula) {
        return None;
    }
    let mut formula = formula.clone();
    let mut pass = Pass {
        interp,
        names: Vec::new(),
        around: None,
        deep: false,
        changed: false,
    };
    pass.go(&mut formula, None);
    pass.changed.then_some(formula)
}

fn has_open_range(formula: &ASTNode) -> bool {
    let (mut open, mut parts, mut rest) = (false, 0, vec![formula]);
    while let Some(node) = rest.pop() {
        parts += 1;
        match &node.node_type {
            ASTNodeType::Reference { reference, .. } => {
                open |= matches!(reference, ReferenceType::Range { end_row, end_col, .. }
                    if end_row.is_none() || end_col.is_none());
            }
            ASTNodeType::UnaryOp { expr, .. } => rest.push(expr),
            ASTNodeType::BinaryOp { left, right, .. } => rest.extend([&**right, &**left]),
            ASTNodeType::Function { args, .. } | ASTNodeType::Call { args, .. } => {
                rest.extend(args);
            }
            _ => {}
        }
    }
    open && parts <= MOST_PARTS
}

/// The last row and column that references without one are read to.
type Ends = (Option<u32>, Option<u32>);

struct Pass<'i, 'a> {
    interp: &'i Interpreter<'a>,
    /// The names of the `LET`s around, with the reference each stands for, if it is one.
    names: Vec<(String, Option<ReferenceType>)>,
    /// The ends within a `LET`: what a name holds may be read anywhere in it.
    around: Option<Ends>,
    /// Measure what is inside of a function's arguments too.
    deep: bool,
    changed: bool,
}

impl Pass<'_, '_> {
    /// `ends`: of the row-by-row computation `node` is a part of.
    fn go(&mut self, node: &mut ASTNode, ends: Option<Ends>) {
        match &mut node.node_type {
            ASTNodeType::Reference { reference, .. } => {
                if let Some(ends) = ends
                    && let Some(ended) = self.ended(reference, ends)
                {
                    *reference = ended;
                    self.changed = true;
                }
            }
            ASTNodeType::UnaryOp { op, expr } => {
                self.go(expr, ends.filter(|_| is_row_by_row(op)));
            }
            ASTNodeType::BinaryOp { op, left, right } if is_row_by_row(op) => {
                let ends = ends.or(self.around);
                let ends = Some(ends.unwrap_or_else(|| self.ends_of([&**left, &**right])));
                self.go(left, ends);
                self.go(right, ends);
            }
            ASTNodeType::Function { name, args } if name.eq_ignore_ascii_case("LET") => {
                let outer = self.names.len();
                let around = self.around;
                self.around = around.or_else(|| self.ends_of_let(args));
                let ends = ends.or(self.around);
                let last = args.len().saturating_sub(1);
                for i in (0..=last).filter(|i| i % 2 == 1 || *i == last) {
                    if i < last {
                        let (names, values) = args.split_at_mut(i);
                        self.go_bound(&names[i - 1], &mut values[0], ends);
                    } else {
                        self.go(&mut args[i], ends);
                    }
                }
                self.names.truncate(outer);
                self.around = around;
            }
            ASTNodeType::Function { name, args } if name.eq_ignore_ascii_case("LAMBDA") => {
                let outer = self.names.len();
                if let Some((body, names)) = args.split_last_mut() {
                    self.names
                        .extend(names.iter().map(|name| (name_of(name), None)));
                    self.go(body, None);
                }
                self.names.truncate(outer);
            }
            ASTNodeType::Function { name, args } => match rows_of(self.interp, name) {
                Rows::All => {
                    let ends = ends.or(self.around);
                    let ends = Some(ends.unwrap_or_else(|| self.ends_of(args.iter())));
                    args.iter_mut().for_each(|arg| self.go(arg, ends));
                }
                Rows::Of(positions) => {
                    // Ranges searched together stay as long as each other where they are computed.
                    let computed = |i: usize, arg: &ASTNode| {
                        !positions(i) && !matches!(arg.node_type, ASTNodeType::Reference { .. })
                    };
                    let ranges = (args.iter().enumerate())
                        .filter(|(i, arg)| computed(*i, arg))
                        .map(|(_, arg)| arg);
                    let within = self.around.unwrap_or_else(|| self.ends_of(ranges));
                    for (i, arg) in args.iter_mut().enumerate() {
                        let ends = if positions(i) { ends } else { Some(within) };
                        self.go(arg, ends.filter(|_| positions(i) || computed(i, arg)));
                    }
                }
                Rows::None => args.iter_mut().for_each(|arg| self.go(arg, None)),
            },
            ASTNodeType::Call { callee, args } => {
                self.go(callee, None);
                args.iter_mut().for_each(|arg| self.go(arg, None));
            }
            _ => {}
        }
    }

    /// The value of a `LET` name. A whole column stays one: `ROWS` may be asked of the name.
    fn go_bound(&mut self, name: &ASTNode, value: &mut ASTNode, ends: Option<Ends>) {
        let ends = ends.filter(|_| !matches!(value.node_type, ASTNodeType::Reference { .. }));
        self.go(value, ends);
        self.bind(name, value);
    }

    fn bind(&mut self, name: &ASTNode, value: &ASTNode) {
        let reference = match &value.node_type {
            ASTNodeType::Reference { reference, .. } => {
                Some(self.behind(reference).unwrap_or(reference).clone())
            }
            _ => None,
        };
        self.names.push((name_of(name), reference));
    }

    /// The values and the result of a `LET` are read next to each other through its names.
    fn ends_of_let(&mut self, args: &[ASTNode]) -> Option<Ends> {
        let mut lines = [Lines::default(); 2];
        self.deep = true;
        self.measure_let(args, &mut lines);
        self.deep = false;
        let ends = (lines[0].end(), lines[1].end());
        (ends != (None, None)).then_some(ends)
    }

    fn measure_let(&mut self, args: &[ASTNode], lines: &mut [Lines; 2]) {
        let outer = self.names.len();
        let (bound, result) = args.as_chunks::<2>();
        for result in result {
            for [name, value] in bound {
                if !matches!(value.node_type, ASTNodeType::Reference { .. }) {
                    self.measure(value, lines);
                }
                self.bind(name, value);
            }
            self.measure(result, lines);
        }
        self.names.truncate(outer);
    }

    fn ends_of<'n>(&mut self, nodes: impl IntoIterator<Item = &'n ASTNode>) -> Ends {
        let mut lines = [Lines::default(); 2];
        for node in nodes {
            self.measure(node, &mut lines);
        }
        (lines[0].end(), lines[1].end())
    }

    fn measure(&mut self, node: &ASTNode, lines: &mut [Lines; 2]) {
        match &node.node_type {
            ASTNodeType::Reference { reference, .. } => self.measure_reference(reference, lines),
            ASTNodeType::Array(rows) => {
                lines[0].add_array(rows.len());
                lines[1].add_array(rows.first().map_or(0, Vec::len));
            }
            ASTNodeType::Literal(LiteralValue::Array(rows)) => {
                lines[0].add_array(rows.len());
                lines[1].add_array(rows.first().map_or(0, Vec::len));
            }
            ASTNodeType::UnaryOp { op, expr } if is_row_by_row(op) => self.measure(expr, lines),
            ASTNodeType::BinaryOp { op, left, right } if is_row_by_row(op) => {
                self.measure(left, lines);
                self.measure(right, lines);
            }
            ASTNodeType::Function { name, args } if name.eq_ignore_ascii_case("LET") => {
                self.measure_let(args, lines);
            }
            ASTNodeType::Function { name, args } => {
                let rows = rows_of(self.interp, name);
                for (i, arg) in args.iter().enumerate() {
                    if matches!(rows, Rows::All)
                        || matches!(rows, Rows::Of(positions) if positions(i))
                        || self.deep && !matches!(arg.node_type, ASTNodeType::Reference { .. })
                    {
                        self.measure(arg, lines);
                    }
                }
            }
            _ => {}
        }
    }

    fn measure_reference(&self, reference: &ReferenceType, lines: &mut [Lines; 2]) {
        let sheet = self.interp.current_sheet();
        let reference = match self.bound(reference) {
            Some(Some(bound)) => bound,
            Some(None) => return,
            None => reference,
        };
        let named = match reference {
            ReferenceType::NamedRange(name) => self.interp.context.named_reference(name, sheet),
            _ => self.interp.reference_for_current_offset(reference).ok(),
        };
        let Some(ReferenceType::Range {
            sheet: on,
            start_row,
            start_col,
            end_row,
            end_col,
            ..
        }) = &named
        else {
            return;
        };
        let on = on.as_deref().unwrap_or(sheet);
        let context = self.interp.context;
        let Some((all_rows, all_cols)) = context.sheet_bounds(on) else {
            return;
        };
        let (row, col) = (start_row.unwrap_or(1), start_col.unwrap_or(1));
        let stored = |used: Option<(u32, u32)>| used.map(|(_, last)| last);
        lines[0].add(row, *end_row, all_rows, || {
            stored(context.used_rows_for_columns(on, col, end_col.unwrap_or(col)))
        });
        lines[1].add(col, *end_col, all_cols, || {
            stored(context.used_cols_for_rows(on, row, end_row.unwrap_or(row)))
        });
    }

    /// `Some` for a `LET` or `LAMBDA` name, with the reference it stands for, if it is one.
    fn bound(&self, reference: &ReferenceType) -> Option<Option<&ReferenceType>> {
        let ReferenceType::NamedRange(name) = reference else {
            return None;
        };
        let name = name.to_uppercase();
        let (_, bound) = self.names.iter().rev().find(|(bound, _)| *bound == name)?;
        Some(bound.as_ref())
    }

    fn behind(&self, reference: &ReferenceType) -> Option<&ReferenceType> {
        self.bound(reference).flatten()
    }

    fn ended(&self, reference: &ReferenceType, (row, col): Ends) -> Option<ReferenceType> {
        let mut ended = self.behind(reference).unwrap_or(reference).clone();
        let ReferenceType::Range {
            start_row,
            start_col,
            end_row,
            end_col,
            start_row_abs,
            start_col_abs,
            end_row_abs,
            end_col_abs,
            ..
        } = &mut ended
        else {
            return None;
        };
        // These rows stay these rows where the formula is one that was filled down.
        let mut changed = false;
        for (start, start_abs, end, end_abs, at) in [
            (start_row, start_row_abs, end_row, end_row_abs, row),
            (start_col, start_col_abs, end_col, end_col_abs, col),
        ] {
            if end.is_none() && at.is_some() {
                if start.is_none() {
                    (*start, *start_abs) = (Some(1), true);
                }
                (*end, *end_abs) = (at, true);
                changed = true;
            }
        }
        changed.then_some(ended)
    }
}

fn name_of(node: &ASTNode) -> String {
    match &node.node_type {
        ASTNodeType::Reference {
            reference: ReferenceType::NamedRange(name),
            ..
        } => name.to_uppercase(),
        _ => String::new(),
    }
}

/// The rows (or the columns) of the references that are read next to each other.
#[derive(Clone, Copy, Default)]
struct Lines {
    start: Option<u32>,
    last: Option<u32>,
    /// One of them has no end.
    open: bool,
    differ: bool,
    /// They do not cover the same rows: `A:A*B2:B`, `A:A*B1:B9`. Excel answers `#N/A` where one
    /// has none.
    apart: bool,
}

impl Lines {
    fn add(&mut self, start: u32, end: Option<u32>, all: u32, stored: impl Fn() -> Option<u32>) {
        if end == Some(start) {
            // One row goes with every row.
            return;
        }
        self.apart |= end.is_some_and(|end| end != all) || self.start.is_some_and(|s| s != start);
        self.open |= end.is_none();
        // With nothing stored it goes as far as the others do; alone it is the whole sheet.
        let last = end.or_else(stored).filter(|last| *last >= start);
        self.differ |= self.start.is_some() && self.last != last;
        self.start = Some(start);
        self.last = self.last.max(last);
    }

    fn add_array(&mut self, lines: usize) {
        self.apart |= lines > 1;
    }

    fn end(self) -> Option<u32> {
        self.last
            .filter(|_| self.open && self.differ && !self.apart)
    }
}
