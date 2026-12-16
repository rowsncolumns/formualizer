//! The cells a range written with the range operator can cover, known from the formula alone.
//!
//! `A1:INDEX(B1:B3,n)` is a different rectangle for each `n`, but always inside `A1:B3`: the
//! rectangle spanning `A1` and everything `INDEX` can return. A formula over such a range reads
//! cells that are an operand of neither end (`A2`), so the dependency walkers register this
//! rectangle beside the operands' own precedents, and the formula follows every cell it can
//! read without being volatile (rowsncolumns/spreadsheet#2656).
//!
//! An end whose cells cannot be bounded this way (`OFFSET` and `INDIRECT`, both volatile, or
//! any call but `INDEX`) yields no rectangle, and the formula keeps only its operands'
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

fn of_reference(
    reference: &ReferenceType,
    name_definition: &dyn Fn(&str) -> Option<ReferenceType>,
) -> Option<Envelope> {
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
        ReferenceType::NamedRange(name) => match name_definition(name)? {
            defined @ (ReferenceType::Cell { .. } | ReferenceType::Range { .. }) => {
                of_reference(&defined, name_definition)
            }
            _ => None,
        },
        _ => None,
    }
}

fn of_node(
    node: &ASTNode,
    current_sheet: &str,
    name_definition: &dyn Fn(&str) -> Option<ReferenceType>,
) -> Option<Envelope> {
    match &node.node_type {
        ASTNodeType::Reference { reference, .. } => of_reference(reference, name_definition),
        ASTNodeType::BinaryOp { op, left, right } if op == ":" => span(
            of_node(left, current_sheet, name_definition)?,
            of_node(right, current_sheet, name_definition)?,
            current_sheet,
        ),
        // `INDEX` returns a part of the reference it is given.
        ASTNodeType::Function { name, args } if name.eq_ignore_ascii_case("INDEX") => {
            of_node(args.first()?, current_sheet, name_definition)
        }
        _ => None,
    }
}

/// For `node` a range-operator expression (`left:right`): the rectangle that spans every cell
/// its two ends can name, as a range reference. `None` for any other node and for an end that
/// cannot be bounded.
///
/// `name_definition` answers the cell or range a defined name stands for, and `None` for a name
/// that is a `LET` / `LAMBDA` local, a constant, a formula or undefined.
pub(crate) fn range_operator_envelope(
    node: &ASTNode,
    current_sheet: &str,
    name_definition: &dyn Fn(&str) -> Option<ReferenceType>,
) -> Option<ReferenceType> {
    let ASTNodeType::BinaryOp { op, .. } = &node.node_type else {
        return None;
    };
    if op != ":" {
        return None;
    }
    let (sheet, (start_row, start_col, end_row, end_col)) =
        of_node(node, current_sheet, name_definition)?;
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

/// Every range-operator expression on the left spine of `node` (the operands a chain walk does
/// not visit as nodes of their own), `node` included, outermost first.
pub(crate) fn range_operators_on_left_spine(node: &ASTNode) -> impl Iterator<Item = &ASTNode> {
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

/// Whether a range-operator expression occurs anywhere in `node`.
pub(crate) fn has_range_operator(node: &ASTNode) -> bool {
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
            ASTNodeType::Function { args, .. } => stack.extend(args),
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
