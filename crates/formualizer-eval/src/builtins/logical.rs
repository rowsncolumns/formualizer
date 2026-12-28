// crates/formualizer-eval/src/builtins/logical.rs

use super::utils::ARG_ANY_ONE;
use crate::args::ArgSchema;
use crate::function::Function;
use crate::traits::{ArgumentHandle, FunctionContext};
use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_macros::func_caps;

/* ─────────────────────────── TRUE() ─────────────────────────────── */

#[derive(Debug)]
pub struct TrueFn;
/// Returns the logical constant TRUE.
///
/// Use `TRUE()` when you want an explicit boolean value in formulas.
///
/// # Remarks
/// - `TRUE` takes no arguments and always returns the boolean value `TRUE`.
/// - No coercion or evaluation side effects are involved.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Return TRUE directly"
/// formula: '=TRUE()'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Use TRUE in branching"
/// formula: '=IF(TRUE(), "yes", "no")'
/// expected: "yes"
/// ```
///
/// ```yaml,docs
/// related:
///   - FALSE
///   - IF
///   - AND
/// faq:
///   - q: "Can TRUE accept arguments?"
///     a: "No. TRUE takes zero arguments and always returns the boolean constant TRUE."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: TRUE
/// Type: TrueFn
/// Min args: 0
/// Max args: 0
/// Variadic: false
/// Signature: TRUE()
/// Arg schema: []
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for TrueFn {
    func_caps!(PURE);

    fn name(&self) -> &'static str {
        "TRUE"
    }
    fn min_args(&self) -> usize {
        0
    }

    fn eval<'a, 'b, 'c>(
        &self,
        _args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            true,
        )))
    }
}

/* ─────────────────────────── FALSE() ────────────────────────────── */

#[derive(Debug)]
pub struct FalseFn;
/// Returns the logical constant FALSE.
///
/// Use `FALSE()` when you want an explicit boolean false value in formulas.
///
/// # Remarks
/// - `FALSE` takes no arguments and always returns the boolean value `FALSE`.
/// - No coercion or evaluation side effects are involved.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Return FALSE directly"
/// formula: '=FALSE()'
/// expected: false
/// ```
///
/// ```yaml,sandbox
/// title: "Use FALSE in branching"
/// formula: '=IF(FALSE(), "yes", "no")'
/// expected: "no"
/// ```
///
/// ```yaml,docs
/// related:
///   - TRUE
///   - IF
///   - OR
/// faq:
///   - q: "Can FALSE accept arguments?"
///     a: "No. FALSE takes zero arguments and always returns the boolean constant FALSE."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: FALSE
/// Type: FalseFn
/// Min args: 0
/// Max args: 0
/// Variadic: false
/// Signature: FALSE()
/// Arg schema: []
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for FalseFn {
    func_caps!(PURE);

    fn name(&self) -> &'static str {
        "FALSE"
    }
    fn min_args(&self) -> usize {
        0
    }

    fn eval<'a, 'b, 'c>(
        &self,
        _args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            false,
        )))
    }
}

/* ─────────────────────────── AND() ──────────────────────────────── */

#[derive(Debug)]
pub struct AndFn;
/// Returns TRUE only when all supplied values evaluate to TRUE.
///
/// `AND` evaluates every argument left to right. A `FALSE` anywhere decides the result, but it
/// never hides an error or a non-boolean direct text argument elsewhere — Excel does not
/// short-circuit `AND`/`OR`: `=AND(FALSE, 1/0)` is `#DIV/0!` and `=AND("x", FALSE)` is `#VALUE!`.
///
/// # Remarks
/// - Booleans and numbers are accepted (`0` is FALSE, non-zero is TRUE).
/// - Blank cells inside a reference are ignored (an omitted direct argument is FALSE).
/// - Text inside a reference is ignored; a direct text argument must be `TRUE`/`FALSE` or it
///   yields `#VALUE!`, whatever the other arguments are.
/// - A reference that holds no logical or numeric value at all yields `#VALUE!`.
/// - The first error in argument order is returned, even when another argument is FALSE.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "All truthy inputs"
/// formula: '=AND(TRUE, 1, 5)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Text input causes VALUE error"
/// formula: '=AND(TRUE, "x")'
/// expected: "#VALUE!"
/// ```
///
/// ```yaml,sandbox
/// title: "A FALSE does not hide an invalid operand"
/// formula: '=AND("x", FALSE)'
/// expected: "#VALUE!"
/// ```
///
/// ```yaml,docs
/// related:
///   - OR
///   - NOT
///   - XOR
/// faq:
///   - q: "What happens with blanks and text in AND?"
///     a: "Blanks and text inside references are ignored; a direct non-boolean text yields #VALUE! even when another argument is FALSE, as does a reference with no logical values."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: AND
/// Type: AndFn
/// Min args: 1
/// Max args: variadic
/// Variadic: true
/// Signature: AND(arg1...: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION, BOOL_ONLY, SHORT_CIRCUIT
/// [formualizer-docgen:schema:end]
impl Function for AndFn {
    func_caps!(PURE, REDUCTION, BOOL_ONLY, SHORT_CIRCUIT);

    fn name(&self) -> &'static str {
        "AND"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        // Excel evaluates every argument: a FALSE decides the value, but an error or a
        // non-coercible direct operand in ANY position is the result instead. The first such
        // operand (in argument order) returns as soon as it is seen; a decisive FALSE only wins
        // once every remaining argument has been checked.
        let mut saw_logical = false;
        let mut all_true = true;
        for h in args {
            let from_range = h.range_view().is_ok();
            let it = h.lazy_values_owned()?;
            for v in it {
                let (elems, from_range) = logical_operand_elements(v, from_range);
                for v in elems {
                    let v = match v {
                        LiteralValue::Text(_) => match logical_text_arg(&v, from_range) {
                            None => continue,
                            Some(Ok(b)) => LiteralValue::Boolean(b),
                            Some(Err(_)) => return Ok(not_logical("AND")),
                        },
                        // Blank cells inside a reference are ignored, like text.
                        LiteralValue::Empty if from_range => continue,
                        v => v,
                    };
                    match v {
                        LiteralValue::Error(_) => return Ok(crate::traits::CalcValue::Scalar(v)),
                        // An omitted direct argument counts as FALSE.
                        LiteralValue::Empty => {
                            saw_logical = true;
                            all_true = false;
                        }
                        LiteralValue::Boolean(b) => {
                            saw_logical = true;
                            all_true &= b;
                        }
                        LiteralValue::Number(n) => {
                            saw_logical = true;
                            all_true &= n != 0.0;
                        }
                        LiteralValue::Int(i) => {
                            saw_logical = true;
                            all_true &= i != 0;
                        }
                        // Non-coercible → #VALUE!
                        _ => return Ok(not_logical("AND")),
                    }
                }
            }
        }
        // Excel: a reference holding only text/blanks leaves nothing to test → #VALUE!.
        if !saw_logical {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value().with_message("AND found no logical values"),
            )));
        }
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            all_true,
        )))
    }
}

/* ─────────────────────────── OR() ───────────────────────────────── */

#[derive(Debug)]
pub struct OrFn;
/// Returns TRUE when any supplied value evaluates to TRUE.
///
/// `OR` evaluates every argument left to right. A `TRUE` anywhere decides the result, but it
/// never hides an error or a non-boolean direct text argument elsewhere — Excel does not
/// short-circuit `AND`/`OR`: `=OR(TRUE, 1/0)` is `#DIV/0!` and `=OR("x", TRUE)` is `#VALUE!`.
///
/// # Remarks
/// - Booleans and numbers are accepted (`0` is FALSE, non-zero is TRUE).
/// - Blank cells inside a reference are ignored (an omitted direct argument is FALSE).
/// - Text inside a reference is ignored; a direct text argument must be `TRUE`/`FALSE` or it
///   yields `#VALUE!`, whatever the other arguments are.
/// - A reference that holds no logical or numeric value at all yields `#VALUE!`.
/// - The first error in argument order is returned, even when another argument is TRUE.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "One truthy value makes OR true"
/// formula: '=OR(FALSE, 0, 2)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "No true values and text input"
/// formula: '=OR(FALSE, "x")'
/// expected: "#VALUE!"
/// ```
///
/// ```yaml,sandbox
/// title: "A TRUE does not hide an invalid operand"
/// formula: '=OR("x", TRUE)'
/// expected: "#VALUE!"
/// ```
///
/// ```yaml,docs
/// related:
///   - AND
///   - NOT
///   - XOR
/// faq:
///   - q: "How does OR treat blanks and text?"
///     a: "Blanks and text inside references are ignored; a direct non-boolean text yields #VALUE! even when another argument is TRUE, as does a reference with no logical values."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: OR
/// Type: OrFn
/// Min args: 1
/// Max args: variadic
/// Variadic: true
/// Signature: OR(arg1...: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, REDUCTION, BOOL_ONLY, SHORT_CIRCUIT
/// [formualizer-docgen:schema:end]
impl Function for OrFn {
    func_caps!(PURE, REDUCTION, BOOL_ONLY, SHORT_CIRCUIT);

    fn name(&self) -> &'static str {
        "OR"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        // Mirror of `AND`: every argument is evaluated; the first error / non-coercible direct
        // operand returns immediately, a decisive TRUE only wins after the last argument.
        let mut saw_logical = false;
        let mut any_true = false;
        for h in args {
            let from_range = h.range_view().is_ok();
            let it = h.lazy_values_owned()?;
            for v in it {
                let (elems, from_range) = logical_operand_elements(v, from_range);
                for v in elems {
                    let v = match v {
                        LiteralValue::Text(_) => match logical_text_arg(&v, from_range) {
                            None => continue,
                            Some(Ok(b)) => LiteralValue::Boolean(b),
                            Some(Err(_)) => return Ok(not_logical("OR")),
                        },
                        v => v,
                    };
                    match v {
                        LiteralValue::Error(_) => return Ok(crate::traits::CalcValue::Scalar(v)),
                        LiteralValue::Empty => {
                            // Blank cells inside a reference are ignored; an omitted direct
                            // argument counts as FALSE.
                            if !from_range {
                                saw_logical = true;
                            }
                        }
                        LiteralValue::Boolean(b) => {
                            saw_logical = true;
                            any_true |= b;
                        }
                        LiteralValue::Number(n) => {
                            saw_logical = true;
                            any_true |= n != 0.0;
                        }
                        LiteralValue::Int(i) => {
                            saw_logical = true;
                            any_true |= i != 0;
                        }
                        // Non-coercible → #VALUE!
                        _ => return Ok(not_logical("OR")),
                    }
                }
            }
        }
        // Excel: a reference holding only text/blanks leaves nothing to test → #VALUE!.
        if !saw_logical {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value().with_message("OR found no logical values"),
            )));
        }
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            any_true,
        )))
    }
}

/* ─────────────────────────── IF() ───────────────────────────────── */

#[derive(Debug)]
pub struct IfFn;
/// Returns one value when a condition is TRUE and another when FALSE.
///
/// `IF(condition, value_if_true, [value_if_false])` supports two or three arguments.
///
/// # Remarks
/// - Condition coercion: booleans are used directly, numbers use `0` as FALSE and non-zero as TRUE.
/// - A blank condition is treated as FALSE.
/// - Text or other non-numeric/non-boolean conditions return `#VALUE!`; an error condition propagates unchanged.
/// - With only two arguments, the FALSE branch defaults to logical `FALSE`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Numeric condition"
/// formula: '=IF(2, "yes", "no")'
/// expected: "yes"
/// ```
///
/// ```yaml,sandbox
/// title: "Two-argument IF defaults false branch"
/// formula: '=IF(0, 10)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - IFS
///   - IFERROR
///   - IFNA
/// faq:
///   - q: "What is returned when IF has only two arguments and condition is FALSE?"
///     a: "The false branch defaults to logical FALSE when value_if_false is omitted."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: IF
/// Type: IfFn
/// Min args: 2
/// Max args: variadic
/// Variadic: true
/// Signature: IF(arg1...: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, SHORT_CIRCUIT
/// [formualizer-docgen:schema:end]
impl Function for IfFn {
    func_caps!(PURE, SHORT_CIRCUIT, MAY_SPILL);

    fn name(&self) -> &'static str {
        "IF"
    }
    fn min_args(&self) -> usize {
        2
    }
    fn variadic(&self) -> bool {
        true
    }

    fn arg_schema(&self) -> &'static [ArgSchema] {
        use std::sync::LazyLock;
        // Single variadic any schema so we can enforce precise 2 or 3 arity inside eval()
        static ONE: LazyLock<Vec<ArgSchema>> = LazyLock::new(|| vec![ArgSchema::any()]);
        &ONE[..]
    }

    fn eval_range_end<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Option<Result<formualizer_parse::parser::ReferenceType, ExcelError>> {
        let condition = match args.first()?.value() {
            Ok(value) => value.into_literal(),
            Err(e) => return Some(Err(e)),
        };
        if matches!(condition, LiteralValue::Array(_)) {
            return None;
        }
        match if_truthy(&condition, args[0].as_reference().is_ok()) {
            Ok(true) => args.get(1),
            Ok(false) => args.get(2),
            Err(e) => return Some(Err(e)),
        }
        .map(ArgumentHandle::as_range_end)
    }

    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() < 2 || args.len() > 3 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value()
                    .with_message(format!("IF expects 2 or 3 arguments, got {}", args.len())),
            )));
        }

        let condition = args[0].value()?.into_literal();
        // An array condition (`IF(A1:A5>25,A1:A5)`, the classic array-formula idiom) picks
        // per element: both branches are evaluated once and broadcast against the
        // condition's shape, as Excel does.
        if let LiteralValue::Array(conds) = condition {
            return if_elementwise(conds, args);
        }
        let b = match if_truthy(&condition, args[0].as_reference().is_ok()) {
            Ok(b) => b,
            Err(e) => return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
        };

        if b {
            args[1].value()
        } else if let Some(arg) = args.get(2) {
            arg.value()
        } else {
            Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
                false,
            )))
        }
    }
}

fn if_truthy(v: &LiteralValue, from_reference: bool) -> Result<bool, ExcelError> {
    match v {
        LiteralValue::Boolean(b) => Ok(*b),
        LiteralValue::Number(n) => Ok(*n != 0.0),
        LiteralValue::Int(i) => Ok(*i != 0),
        LiteralValue::Empty => Ok(false),
        // Excel coerces the text booleans ("TRUE"/"FALSE", any case) in a
        // direct condition only; text read through a reference (a cell that
        // says "TRUE") and any other text is #VALUE!.
        LiteralValue::Text(_) if from_reference => {
            Err(ExcelError::new_value().with_message("IF condition must be boolean or number"))
        }
        LiteralValue::Text(_) => crate::coercion::to_logical(v).map_err(|_| {
            ExcelError::new_value().with_message("IF condition must be boolean or number")
        }),
        // An error condition propagates as itself (`IF(NA(),1,2)` is #N/A), as in Excel.
        LiteralValue::Error(e) => Err(e.clone()),
        _ => Err(ExcelError::new_value().with_message("IF condition must be boolean or number")),
    }
}

/// `#VALUE!` for an AND/OR operand that cannot be read as a logical: a direct text argument that
/// is not `TRUE`/`FALSE`, or a nested array. Excel reports it regardless of the other arguments.
fn not_logical<'b>(function: &str) -> crate::traits::CalcValue<'b> {
    crate::traits::CalcValue::Scalar(LiteralValue::Error(ExcelError::new_value().with_message(
        format!("{function} expects logical/numeric inputs; text is not coercible"),
    )))
}

/// One evaluated AND/OR operand, flattened to the values it contributes. An array — the
/// result of a comparison or operator over a range (`AND(C1:C5>0)`, `OR(E1:E5="x")`,
/// `AND(--(A1:A5>5))`, `AND(RANDARRAY(2,2,5,5)=5)`), a lifted function (`AND(ISNUMBER(C1:C5))`)
/// or an array constant — is tested element by element with reference semantics: Excel ignores
/// the text and blank elements of an array exactly as it ignores them inside a range, and an
/// error element propagates. Anything else is a single direct operand.
fn logical_operand_elements(v: LiteralValue, from_range: bool) -> (Vec<LiteralValue>, bool) {
    match v {
        LiteralValue::Array(rows) => (rows.into_iter().flatten().collect(), true),
        v => (vec![v], from_range),
    }
}

/// Text handed to AND/OR/XOR: Excel ignores text inside references and arrays
/// but coerces a direct text argument (`AND("TRUE")` is TRUE, `AND("a")` is
/// #VALUE!). `None` means "skip this value".
pub(crate) fn logical_text_arg(
    text_value: &LiteralValue,
    from_range: bool,
) -> Option<Result<bool, ExcelError>> {
    if from_range {
        return None;
    }
    Some(crate::coercion::to_logical(text_value))
}

/// What a branch of an array `IF` gives: a range is read where it stands.
enum Branch<'b> {
    One(LiteralValue),
    Values(Vec<Vec<LiteralValue>>),
    Cells(crate::engine::range_view::RangeView<'b>),
}

impl<'b> Branch<'b> {
    fn of(arg: &ArgumentHandle<'_, 'b>) -> Result<Self, ExcelError> {
        Ok(match arg.value()? {
            crate::traits::CalcValue::Range(view) if view.dims() != (1, 1) => Self::Cells(view),
            value => match value.into_literal() {
                LiteralValue::Array(rows) => Self::Values(rows),
                v => Self::One(v),
            },
        })
    }

    fn dims(&self) -> (usize, usize) {
        match self {
            Self::One(_) => (1, 1),
            Self::Values(rows) => (rows.len(), rows.first().map_or(0, Vec::len)),
            Self::Cells(view) => view.dims(),
        }
    }

    /// The size of the array it holds, beside the condition and the result.
    fn held(&self) -> (usize, usize) {
        match self {
            Self::Cells(_) => (0, 0),
            _ => self.dims(),
        }
    }

    fn at(&self, i: usize, j: usize) -> LiteralValue {
        let (rows, cols) = self.dims();
        let (r, c) = (if rows == 1 { 0 } else { i }, if cols == 1 { 0 } else { j });
        let value = match self {
            _ if r >= rows || c >= cols => None,
            Self::One(v) => Some(v.clone()),
            Self::Values(values) => values[r].get(c).cloned(),
            Self::Cells(view) => Some(view.get_cell(r, c)),
        };
        value.unwrap_or_else(|| LiteralValue::Error(ExcelError::new(ExcelErrorKind::Na)))
    }
}

/// `IF` over an array condition. The result has the most rows and the most columns of the
/// three arguments, so a column condition against a row of values makes a grid, as in Excel.
/// Element `(i, j)` takes the matching element of the chosen branch: scalars broadcast,
/// vectors stretch along their unit dimension, and cells a shorter argument does not reach
/// are `#N/A`. An omitted false branch contributes `FALSE`, so `SUM(IF(rng>25,rng))`
/// ignores the untaken cells.
fn if_elementwise<'a, 'b, 'c>(
    conds: Vec<Vec<LiteralValue>>,
    args: &'c [ArgumentHandle<'a, 'b>],
) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
    let cond_shape = (conds.len(), conds.first().map(|r| r.len()).unwrap_or(0));
    let when_true = args.get(1).map(Branch::of).transpose()?;
    let when_false = args.get(2).map(Branch::of).transpose()?;
    let dims = |branch: &Option<Branch<'b>>| branch.as_ref().map_or((1, 1), Branch::dims);
    let (true_shape, false_shape) = (dims(&when_true), dims(&when_false));
    // A condition without values makes an array without values, whatever the branches hold.
    let shape = if cond_shape.0 == 0 || cond_shape.1 == 0 {
        cond_shape
    } else {
        (
            cond_shape.0.max(true_shape.0).max(false_shape.0),
            cond_shape.1.max(true_shape.1).max(false_shape.1),
        )
    };
    let held = |branch: &Option<Branch<'b>>| branch.as_ref().map_or((0, 0), Branch::held);
    // A condition of the result's own shape is given up row by row as the result is made.
    let cond_held = if cond_shape == shape {
        (0, 0)
    } else {
        cond_shape
    };
    crate::array_size::check_held(&[cond_held, held(&when_true), held(&when_false)], shape)?;
    // The caller has seen to it that there are two arguments or three.
    let pick = |branch: &Option<Branch<'b>>, i: usize, j: usize| match branch {
        Some(branch) => branch.at(i, j),
        None => LiteralValue::Boolean(false),
    };
    let choose = |cond: &LiteralValue, i: usize, j: usize| match if_truthy(cond, true) {
        Err(e) => LiteralValue::Error(e),
        Ok(true) => pick(&when_true, i, j),
        Ok(false) => pick(&when_false, i, j),
    };
    let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(shape.0);
    if cond_shape == shape {
        for (i, row) in conds.into_iter().enumerate() {
            out.push(
                row.iter()
                    .enumerate()
                    .map(|(j, cond)| choose(cond, i, j))
                    .collect(),
            );
        }
    } else {
        for i in 0..shape.0 {
            let row = conds.get(if cond_shape.0 == 1 { 0 } else { i });
            out.push(
                (0..shape.1)
                    .map(
                        |j| match row.and_then(|r| r.get(if cond_shape.1 == 1 { 0 } else { j })) {
                            Some(cond) => choose(cond, i, j),
                            None => LiteralValue::Error(ExcelError::new(ExcelErrorKind::Na)),
                        },
                    )
                    .collect(),
            );
        }
    }
    Ok(crate::traits::CalcValue::Scalar(LiteralValue::Array(out)))
}

pub fn register_builtins() {
    crate::function_registry::register_builtin(std::sync::Arc::new(TrueFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(FalseFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(AndFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(OrFn));
    crate::function_registry::register_builtin(std::sync::Arc::new(IfFn));
}

/* ─────────────────────────── tests ─────────────────────────────── */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::ArgumentHandle;
    use crate::{interpreter::Interpreter, test_workbook::TestWorkbook};
    use formualizer_parse::LiteralValue;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Debug)]
    struct CountFn(Arc<AtomicUsize>);
    impl Function for CountFn {
        func_caps!(PURE);
        fn name(&self) -> &'static str {
            "COUNTING"
        }
        fn min_args(&self) -> usize {
            0
        }
        fn eval<'a, 'b, 'c>(
            &self,
            _args: &'c [ArgumentHandle<'a, 'b>],
            _ctx: &dyn FunctionContext<'b>,
        ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
                true,
            )))
        }
    }

    #[derive(Debug)]
    struct ErrorFn(Arc<AtomicUsize>);
    impl Function for ErrorFn {
        func_caps!(PURE);
        fn name(&self) -> &'static str {
            "ERRORFN"
        }
        fn min_args(&self) -> usize {
            0
        }
        fn eval<'a, 'b, 'c>(
            &self,
            _args: &'c [ArgumentHandle<'a, 'b>],
            _ctx: &dyn FunctionContext<'b>,
        ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )))
        }
    }

    fn interp(wb: &TestWorkbook) -> Interpreter<'_> {
        wb.interpreter()
    }

    #[test]
    fn test_true_false() {
        let wb = TestWorkbook::new()
            .with_function(std::sync::Arc::new(TrueFn))
            .with_function(std::sync::Arc::new(FalseFn));

        let ctx = interp(&wb);
        let t = ctx.context.get_function("", "TRUE").unwrap();
        let fctx = ctx.function_context(None);
        assert_eq!(
            t.eval(&[], &fctx).unwrap().into_literal(),
            LiteralValue::Boolean(true)
        );

        let f = ctx.context.get_function("", "FALSE").unwrap();
        assert_eq!(
            f.eval(&[], &fctx).unwrap().into_literal(),
            LiteralValue::Boolean(false)
        );
    }

    #[test]
    fn test_and_or() {
        let wb = TestWorkbook::new()
            .with_function(std::sync::Arc::new(AndFn))
            .with_function(std::sync::Arc::new(OrFn));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);

        let and = ctx.context.get_function("", "AND").unwrap();
        let or = ctx.context.get_function("", "OR").unwrap();
        // Build ArgumentHandles manually: TRUE, 1, FALSE
        let dummy_ast = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(true)),
            None,
        );
        let dummy_ast_false = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(false)),
            None,
        );
        let dummy_ast_one = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Int(1)),
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&dummy_ast, &ctx),
            ArgumentHandle::new(&dummy_ast_one, &ctx),
        ];
        assert_eq!(
            and.eval(&hs, &fctx).unwrap().into_literal(),
            LiteralValue::Boolean(true)
        );

        let hs2 = vec![
            ArgumentHandle::new(&dummy_ast_false, &ctx),
            ArgumentHandle::new(&dummy_ast_one, &ctx),
        ];
        assert_eq!(
            and.eval(&hs2, &fctx).unwrap().into_literal(),
            LiteralValue::Boolean(false)
        );
        assert_eq!(
            or.eval(&hs2, &fctx).unwrap().into_literal(),
            LiteralValue::Boolean(true)
        );
    }

    /// rowsncolumns/spreadsheet#642 B-08 — Excel evaluates every AND argument: a decisive FALSE
    /// never skips the rest (which is how `=AND(FALSE, 1/0)` comes out `#DIV/0!`).
    #[test]
    fn and_evaluates_every_argument_after_a_decisive_false() {
        let counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(AndFn))
            .with_function(Arc::new(CountFn(counter.clone())));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let and = ctx.context.get_function("", "AND").unwrap();

        // Build args: FALSE, COUNTING()
        let a_false = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(false)),
            None,
        );
        let counting_call = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Function {
                name: "COUNTING".into(),
                args: vec![],
            },
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&a_false, &ctx),
            ArgumentHandle::new(&counting_call, &ctx),
        ];
        let out = and.eval(&hs, &fctx).unwrap().into_literal();
        assert_eq!(out, LiteralValue::Boolean(false));
        assert_eq!(
            counter.load(Ordering::SeqCst),
            1,
            "COUNTING is evaluated even after a decisive FALSE"
        );
    }

    /// rowsncolumns/spreadsheet#642 B-08 — the OR mirror: a decisive TRUE never skips the rest.
    #[test]
    fn or_evaluates_every_argument_after_a_decisive_true() {
        let counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(OrFn))
            .with_function(Arc::new(CountFn(counter.clone())));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let or = ctx.context.get_function("", "OR").unwrap();

        // Build args: TRUE, COUNTING()
        let a_true = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(true)),
            None,
        );
        let counting_call = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Function {
                name: "COUNTING".into(),
                args: vec![],
            },
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&a_true, &ctx),
            ArgumentHandle::new(&counting_call, &ctx),
        ];
        let out = or.eval(&hs, &fctx).unwrap().into_literal();
        assert_eq!(out, LiteralValue::Boolean(true));
        assert_eq!(
            counter.load(Ordering::SeqCst),
            1,
            "COUNTING is evaluated even after a decisive TRUE"
        );
    }

    /// A TRUE inside an array argument does not stop OR from evaluating the next argument either.
    #[test]
    fn or_array_arg_with_a_true_still_evaluates_the_next_argument() {
        let counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(OrFn))
            .with_function(Arc::new(CountFn(counter.clone())));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let or = ctx.context.get_function("", "OR").unwrap();

        // First arg is an array literal with first element 1 (truey), then zeros.
        let arr = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Array(vec![
                vec![formualizer_parse::parser::ASTNode::new(
                    formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Int(1)),
                    None,
                )],
                vec![formualizer_parse::parser::ASTNode::new(
                    formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Int(0)),
                    None,
                )],
            ]),
            None,
        );
        let counting_call = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Function {
                name: "COUNTING".into(),
                args: vec![],
            },
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&arr, &ctx),
            ArgumentHandle::new(&counting_call, &ctx),
        ];
        let out = or.eval(&hs, &fctx).unwrap().into_literal();
        assert_eq!(out, LiteralValue::Boolean(true));
        assert_eq!(
            counter.load(Ordering::SeqCst),
            1,
            "COUNTING is evaluated even after a TRUE in the array"
        );
    }

    #[test]
    fn and_returns_the_first_error() {
        let err_counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(AndFn))
            .with_function(Arc::new(ErrorFn(err_counter.clone())));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let and = ctx.context.get_function("", "AND").unwrap();

        // AND(1, ERRORFN(), 1) => #VALUE!
        let one = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Int(1)),
            None,
        );
        let errcall = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Function {
                name: "ERRORFN".into(),
                args: vec![],
            },
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&one, &ctx),
            ArgumentHandle::new(&errcall, &ctx),
            ArgumentHandle::new(&one, &ctx),
        ];
        let out = and.eval(&hs, &fctx).unwrap().into_literal();
        match out {
            LiteralValue::Error(e) => assert_eq!(e.to_string(), "#VALUE!"),
            _ => panic!("Expected error"),
        }
        assert_eq!(
            err_counter.load(Ordering::SeqCst),
            1,
            "ERRORFN should be evaluated once"
        );
    }

    /// rowsncolumns/spreadsheet#642 B-08 — `=OR(TRUE, NA())` is `#N/A` in Excel: an error operand
    /// is never short-circuited away by a decisive TRUE.
    #[test]
    fn or_propagates_an_error_after_a_decisive_true() {
        let err_counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(OrFn))
            .with_function(Arc::new(ErrorFn(err_counter.clone())));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let or = ctx.context.get_function("", "OR").unwrap();

        // OR(TRUE, ERRORFN()) => #VALUE! — ERRORFN is evaluated and its error wins.
        let a_true = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(true)),
            None,
        );
        let errcall = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Function {
                name: "ERRORFN".into(),
                args: vec![],
            },
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&a_true, &ctx),
            ArgumentHandle::new(&errcall, &ctx),
        ];
        let out = or.eval(&hs, &fctx).unwrap().into_literal();
        match out {
            LiteralValue::Error(e) => assert_eq!(e.to_string(), "#VALUE!"),
            other => panic!("expected the error operand to win, got {other:?}"),
        }
        assert_eq!(
            err_counter.load(Ordering::SeqCst),
            1,
            "ERRORFN is evaluated once"
        );
    }

    /// rowsncolumns/spreadsheet#642 B-08 — `=AND(FALSE, NA())` is `#N/A` in Excel: the decisive
    /// FALSE does not mask an error operand that follows it.
    #[test]
    fn and_decisive_false_does_not_mask_a_later_error() {
        let err_counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(AndFn))
            .with_function(Arc::new(ErrorFn(err_counter.clone())));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let and = ctx.context.get_function("", "AND").unwrap();

        let a_false = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(false)),
            None,
        );
        let errcall = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Function {
                name: "ERRORFN".into(),
                args: vec![],
            },
            None,
        );
        let hs = vec![
            ArgumentHandle::new(&a_false, &ctx),
            ArgumentHandle::new(&errcall, &ctx),
        ];
        let out = and.eval(&hs, &fctx).unwrap().into_literal();
        match out {
            LiteralValue::Error(e) => assert_eq!(e.to_string(), "#VALUE!"),
            other => panic!("expected the error operand to win, got {other:?}"),
        }
        assert_eq!(err_counter.load(Ordering::SeqCst), 1);
    }

    /// rowsncolumns/spreadsheet#642 B-08 — a direct text operand that is not TRUE/FALSE is
    /// `#VALUE!` whatever the other arguments are: `=AND("Test", FALSE)`, `=OR("Test", TRUE)`.
    #[test]
    fn invalid_direct_text_is_value_error_even_beside_a_decisive_operand() {
        let wb = TestWorkbook::new()
            .with_function(Arc::new(AndFn))
            .with_function(Arc::new(OrFn));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let and = ctx.context.get_function("", "AND").unwrap();
        let or = ctx.context.get_function("", "OR").unwrap();

        let text = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Text("Test".into())),
            None,
        );
        let a_false = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(false)),
            None,
        );
        let a_true = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Boolean(true)),
            None,
        );
        for (f, hs) in [
            (
                &and,
                vec![
                    ArgumentHandle::new(&text, &ctx),
                    ArgumentHandle::new(&a_false, &ctx),
                ],
            ),
            (
                &and,
                vec![
                    ArgumentHandle::new(&a_false, &ctx),
                    ArgumentHandle::new(&text, &ctx),
                ],
            ),
            (
                &or,
                vec![
                    ArgumentHandle::new(&text, &ctx),
                    ArgumentHandle::new(&a_true, &ctx),
                ],
            ),
            (
                &or,
                vec![
                    ArgumentHandle::new(&a_true, &ctx),
                    ArgumentHandle::new(&text, &ctx),
                ],
            ),
        ] {
            match f.eval(&hs, &fctx).unwrap().into_literal() {
                LiteralValue::Error(e) => {
                    assert_eq!(e.kind, formualizer_common::ExcelErrorKind::Value)
                }
                other => panic!("expected #VALUE!, got {other:?}"),
            }
        }
    }

    #[test]
    fn if_treats_empty_condition_as_false() {
        let wb = TestWorkbook::new().with_function(Arc::new(IfFn));
        let ctx = interp(&wb);
        let fctx = ctx.function_context(None);
        let iff = ctx.context.get_function("", "IF").unwrap();

        let cond_empty = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Empty),
            None,
        );
        let when_true = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Int(10)),
            None,
        );
        let when_false = formualizer_parse::parser::ASTNode::new(
            formualizer_parse::parser::ASTNodeType::Literal(LiteralValue::Int(20)),
            None,
        );

        let args = vec![
            ArgumentHandle::new(&cond_empty, &ctx),
            ArgumentHandle::new(&when_true, &ctx),
            ArgumentHandle::new(&when_false, &ctx),
        ];

        assert_eq!(
            iff.eval(&args, &fctx).unwrap().into_literal(),
            LiteralValue::Int(20)
        );
    }
}
