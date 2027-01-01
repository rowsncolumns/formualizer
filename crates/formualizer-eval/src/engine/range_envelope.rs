//! The cells a range written with the range operator can cover, known from the formula alone.
//!
//! `A1:INDEX(B1:B3,n)` is a different rectangle for each `n`, but always inside `A1:B3`: the
//! rectangle spanning `A1` and everything `INDEX` can return. A formula over such a range reads
//! cells that are an operand of neither end (`A2`), so the dependency walkers register this
//! rectangle beside the operands' own precedents, and the formula follows every cell it can
//! read without being volatile (rowsncolumns/spreadsheet#2656).
//!
//! A table at an end (`Table1[Amount]:E5`) counts as the whole table, whatever part of it the
//! reference names: the rectangle then covers every cell the range can read
//! (rowsncolumns/spreadsheet#2679).
//!
//! `SUMIF` and `AVERAGEIF` read past an operand too: a third argument smaller than the first is
//! taken from its top left cell at the first one's size, so `SUMIF(A1:A5,"x",B1)` adds `B1:B5`.
//! [`envelopes`] gives both kinds of rectangle.
//!
//! An end whose cells cannot be bounded this way (`OFFSET` and `INDIRECT`, both volatile, or
//! any call but `INDEX`, `CHOOSE`, `IF` and
//! `XLOOKUP`) yields no rectangle, and the formula keeps only its operands'
//! precedents.

use formualizer_parse::parser::{ASTNode, ASTNodeType, ReferenceType};

type Bounds = (Option<u32>, Option<u32>, Option<u32>, Option<u32>);

/// A rectangle and the sheet it names (`None`: the formula's own).
type Envelope = (Option<String>, Bounds);

fn span(a: Envelope, b: Envelope, current_sheet: &str) -> Option<Envelope> {
    let (sheet_a, (a_sr, a_sc, a_er, a_ec)) = a;
    let (sheet_b, (b_sr, b_sc, b_er, b_ec)) = b;
    let name_a = sheet_a.as_deref().unwrap_or(current_sheet);
    let name_b = sheet_b.as_deref().unwrap_or(current_sheet);
    if !name_a.eq_ignore_ascii_case(name_b) {
        return None;
    }
    // `None` is an open edge, and stays open.
    let low = |x: Option<u32>, y: Option<u32>| Some(x?.min(y?));
    let high = |x: Option<u32>, y: Option<u32>| Some(x?.max(y?));
    Some((
        sheet_a.or(sheet_b),
        (
            low(a_sr, b_sr),
            low(a_sc, b_sc),
            high(a_er, b_er),
            high(a_ec, b_ec),
        ),
    ))
}

/// What the walkers know of the workbook: the cell or range a defined name stands for (`None`
/// for a `LET` / `LAMBDA` local, a constant, a formula or an undefined name), and the range a
/// table covers, header and totals rows included (`None` for no such table).
pub(crate) struct Ends<'a> {
    pub(crate) name: &'a dyn Fn(&str) -> Option<ReferenceType>,
    pub(crate) table: &'a dyn Fn(&str) -> Option<ReferenceType>,
}

fn of_reference(reference: &ReferenceType, ends: &Ends) -> Option<Envelope> {
    match reference {
        ReferenceType::Cell {
            sheet, row, col, ..
        } => Some((
            sheet.clone(),
            (Some(*row), Some(*col), Some(*row), Some(*col)),
        )),
        ReferenceType::Range {
            sheet,
            start_row,
            start_col,
            end_row,
            end_col,
            ..
        } => Some((sheet.clone(), (*start_row, *start_col, *end_row, *end_col))),
        // A bare table name reads as the table (`Table1:E5`).
        ReferenceType::NamedRange(name) => {
            match (ends.name)(name).or_else(|| (ends.table)(name))? {
                defined @ (ReferenceType::Cell { .. } | ReferenceType::Range { .. }) => {
                    of_reference(&defined, ends)
                }
                _ => None,
            }
        }
        ReferenceType::Table(table) => match (ends.table)(&table.name)? {
            range @ ReferenceType::Range { .. } => of_reference(&range, ends),
            _ => None,
        },
        _ => None,
    }
}

fn of_node(node: &ASTNode, current_sheet: &str, ends: &Ends) -> Option<Envelope> {
    match &node.node_type {
        ASTNodeType::Reference { reference, .. } => of_reference(reference, ends),
        ASTNodeType::BinaryOp { op, left, right } if op == ":" => span(
            of_node(left, current_sheet, ends)?,
            of_node(right, current_sheet, ends)?,
            current_sheet,
        ),
        // `INDEX` returns a part of the reference it is given.
        ASTNodeType::Function { name, args } if name.eq_ignore_ascii_case("INDEX") => {
            of_node(args.first()?, current_sheet, ends)
        }
        // Each returns one of the references it is given, or a part of one; an argument that is
        // no reference makes the range an error, which reads no cells.
        ASTNodeType::Function { name, args }
            if ["CHOOSE", "IF", "XLOOKUP"]
                .iter()
                .any(|choosing| name.eq_ignore_ascii_case(choosing)) =>
        {
            let answers = if name.eq_ignore_ascii_case("XLOOKUP") {
                args.get(2..args.len().min(4))?
            } else {
                args.get(1..)?
            };
            answers
                .iter()
                .filter_map(|answer| of_node(answer, current_sheet, ends))
                .map(Some)
                .reduce(|a, b| span(a?, b?, current_sheet))?
        }
        _ => None,
    }
}

/// For `node` a range-operator expression (`left:right`): the rectangle that spans every cell
/// its two ends can name, as a range reference. `None` for any other node and for an end that
/// cannot be bounded.
fn range_operator_envelope(
    node: &ASTNode,
    current_sheet: &str,
    ends: &Ends,
) -> Option<ReferenceType> {
    let ASTNodeType::BinaryOp { op, .. } = &node.node_type else {
        return None;
    };
    if op != ":" {
        return None;
    }
    let (sheet, (start_row, start_col, end_row, end_col)) = of_node(node, current_sheet, ends)?;
    Some(ReferenceType::Range {
        sheet,
        start_row,
        start_col,
        end_row,
        end_col,
        start_row_abs: true,
        start_col_abs: true,
        end_row_abs: true,
        end_col_abs: true,
    })
}

/// The rectangle a written reference, or a name that stands for one, covers. `None` for a table:
/// its envelope holds the header and totals rows, so it says more than the reference reads.
fn exactly(node: &ASTNode, ends: &Ends) -> Option<Envelope> {
    let ASTNodeType::Reference { reference, .. } = &node.node_type else {
        return None;
    };
    match reference {
        ReferenceType::Cell { .. } | ReferenceType::Range { .. } => of_reference(reference, ends),
        ReferenceType::NamedRange(name) => of_reference(&(ends.name)(name)?, ends),
        _ => None,
    }
}

/// For a call of `SUMIF` or `AVERAGEIF` whose third argument is smaller than its first: the cells
/// the function reads for it. `None` for every other call, where the written range already
/// covers them, and where either size is not known exactly from the formula: a rectangle larger
/// than what is read could make a formula beside it circular.
pub(crate) fn resized_value_range(
    name: &str,
    args: &[ASTNode],
    ends: &Ends,
) -> Option<ReferenceType> {
    let [criteria, _, values] = args else {
        return None;
    };
    if !resizes_its_values(name) {
        return None;
    }
    let (_, (top, left, bottom, right)) = exactly(criteria, ends)?;
    let (sheet, (start_row, start_col, end_row, end_col)) = exactly(values, ends)?;
    // The last line the function reads, `None` where that is the sheet's own last.
    let last = |from: Option<u32>, to: Option<u32>, start: Option<u32>, lines: u32| {
        let read = start
            .unwrap_or(1)
            .saturating_add(to?.checked_sub(from.unwrap_or(1))?);
        (read < lines).then_some(read)
    };
    let last_row = last(top, bottom, start_row, 1_048_576);
    let last_col = last(left, right, start_col, 16_384);
    let covers = |written: Option<u32>, read: Option<u32>| match (written, read) {
        (None, _) => true,
        (Some(written), Some(read)) => read <= written,
        (Some(_), None) => false,
    };
    if covers(end_row, last_row) && covers(end_col, last_col) {
        return None;
    }
    Some(ReferenceType::Range {
        sheet,
        start_row,
        start_col,
        end_row: last_row,
        end_col: last_col,
        start_row_abs: true,
        start_col_abs: true,
        end_row_abs: true,
        end_col_abs: true,
    })
}

pub(crate) fn resizes_its_values(name: &str) -> bool {
    name.eq_ignore_ascii_case("SUMIF") || name.eq_ignore_ascii_case("AVERAGEIF")
}

/// The rectangles `node` reads beyond its operands: one for each range-operator expression on
/// its left spine, or the one a call resizes its third argument to.
pub(crate) fn envelopes(node: &ASTNode, current_sheet: &str, ends: &Ends) -> Vec<ReferenceType> {
    match &node.node_type {
        ASTNodeType::BinaryOp { .. } => range_operators_on_left_spine(node)
            .filter_map(|node| range_operator_envelope(node, current_sheet, ends))
            .collect(),
        ASTNodeType::Function { name, args } => {
            resized_value_range(name, args, ends).into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// Every range-operator expression on the left spine of `node` (the operands a chain walk does
/// not visit as nodes of their own), `node` included, outermost first.
fn range_operators_on_left_spine(node: &ASTNode) -> impl Iterator<Item = &ASTNode> {
    let mut cur = Some(node);
    std::iter::from_fn(move || {
        while let Some(node) = cur {
            let ASTNodeType::BinaryOp { op, left, .. } = &node.node_type else {
                cur = None;
                break;
            };
            cur = Some(left);
            if op == ":" {
                return Some(node);
            }
        }
        None
    })
}

/// Whether `node` may read beyond its operands: a range-operator expression, or a call that
/// resizes its third argument, occurs anywhere in it.
pub(crate) fn has_envelope(node: &ASTNode) -> bool {
    let mut found = false;
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match &node.node_type {
            ASTNodeType::BinaryOp { op, left, right } => {
                if op == ":" {
                    found = true;
                    break;
                }
                stack.push(left);
                stack.push(right);
            }
            ASTNodeType::UnaryOp { expr, .. } => stack.push(expr),
            ASTNodeType::Function { name, args } => {
                if args.len() == 3 && resizes_its_values(name) {
                    found = true;
                    break;
                }
                stack.extend(args);
            }
            ASTNodeType::Call { callee, args } => {
                stack.push(callee);
                stack.extend(args);
            }
            ASTNodeType::Array(rows) => stack.extend(rows.iter().flatten()),
            ASTNodeType::Literal(_) | ASTNodeType::Reference { .. } => {}
        }
    }
    found
}
