use crate::args::ArgSchema;
use crate::function::Function;
use crate::function_contract::{
    FunctionContextDependence, FunctionDependencyContract, FunctionSemanticContract,
};
use crate::traits::{
    ArgumentHandle, CalcValue, CellAlignment, CellAnswer, CellAsk, FunctionContext,
};
use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_macros::func_caps;

use super::utils::ARG_ANY_ONE;

/* Info and type-introspection builtins for spreadsheet formulas. */

fn scalar<'ctx>(value: LiteralValue) -> CalcValue<'ctx> {
    CalcValue::Scalar(value)
}

fn workbook_metadata_contract(
    precision: Option<FunctionDependencyContract>,
) -> FunctionSemanticContract {
    let mut contract = FunctionSemanticContract::trusted_builtin_default(precision);
    contract.context = FunctionContextDependence::WorkbookMetadata;
    contract
}

fn error_value<'ctx>(kind: ExcelErrorKind) -> CalcValue<'ctx> {
    scalar(LiteralValue::Error(ExcelError::new(kind)))
}

fn arity_error<'ctx>() -> Result<CalcValue<'ctx>, ExcelError> {
    Ok(error_value(ExcelErrorKind::Value))
}

fn na_result<'ctx>() -> Result<CalcValue<'ctx>, ExcelError> {
    Ok(error_value(ExcelErrorKind::Na))
}

#[derive(Debug)]
pub struct IsNumberFn;
/// Returns TRUE when the value is numeric.
///
/// This includes integer, floating-point, and temporal serial-compatible values.
///
/// # Remarks
/// - Returns TRUE for `Int`, `Number`, `Date`, `DateTime`, `Time`, and `Duration`.
/// - Text that looks numeric is still text and returns FALSE.
/// - Errors are treated as non-numeric and return FALSE.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Number is numeric"
/// formula: '=ISNUMBER(42)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Numeric text is not numeric"
/// formula: '=ISNUMBER("42")'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - VALUE
///   - N
///   - TYPE
/// faq:
///   - q: "Does numeric-looking text count as a number?"
///     a: "No. ISNUMBER checks the stored value type, so text like \"42\" returns FALSE."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISNUMBER
/// Type: IsNumberFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISNUMBER(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsNumberFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISNUMBER"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        super::utils::lift_elementwise(args, ctx, |elems| {
            LiteralValue::Boolean(matches!(
                elems[0],
                LiteralValue::Int(_)
                    | LiteralValue::Number(_)
                    | LiteralValue::Date(_)
                    | LiteralValue::DateTime(_)
                    | LiteralValue::Time(_)
                    | LiteralValue::Duration(_)
            ))
        })
    }
}

#[derive(Debug)]
pub struct IsTextFn;
/// Returns TRUE when the value is text.
///
/// # Remarks
/// - Only text literals return TRUE.
/// - Numbers, booleans, blanks, and errors return FALSE.
/// - No coercion from other types to text is performed for this check.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Detect text"
/// formula: '=ISTEXT("alpha")'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Number is not text"
/// formula: '=ISTEXT(100)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - T
///   - TYPE
///   - ISNUMBER
/// faq:
///   - q: "Is an empty string treated as text?"
///     a: "Yes. An empty string literal is still text, so ISTEXT(\"\") returns TRUE."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISTEXT
/// Type: IsTextFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISTEXT(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsTextFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISTEXT"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            matches!(v, LiteralValue::Text(_)),
        )))
    }
}

#[derive(Debug)]
pub struct IsLogicalFn;
/// Returns TRUE when the value is a boolean.
///
/// # Remarks
/// - Only logical TRUE/FALSE values return TRUE.
/// - Numeric truthy/falsy values are not considered logical by this predicate.
/// - Errors return FALSE.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Boolean input"
/// formula: '=ISLOGICAL(TRUE)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Numeric input"
/// formula: '=ISLOGICAL(1)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - TRUE
///   - FALSE
///   - TYPE
/// faq:
///   - q: "Do truthy numbers count as logical values?"
///     a: "No. ISLOGICAL returns TRUE only for actual boolean TRUE/FALSE values."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISLOGICAL
/// Type: IsLogicalFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISLOGICAL(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsLogicalFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISLOGICAL"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            matches!(v, LiteralValue::Boolean(_)),
        )))
    }
}

#[derive(Debug)]
pub struct IsBlankFn;
/// Returns TRUE only for a truly empty value.
///
/// # Remarks
/// - Empty string `""` is text, not blank, so it returns FALSE.
/// - Numeric zero and FALSE are not blank.
/// - Errors return FALSE.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Reference to an empty cell"
/// formula: '=ISBLANK(A1)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Empty string is not blank"
/// formula: '=ISBLANK("")'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - ISTEXT
///   - LEN
///   - T
/// faq:
///   - q: "Why does ISBLANK(\"\") return FALSE?"
///     a: "Because an empty string is text, not a truly empty cell value."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISBLANK
/// Type: IsBlankFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISBLANK(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsBlankFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISBLANK"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            matches!(v, LiteralValue::Empty),
        )))
    }
}

#[derive(Debug)]
pub struct IsErrorFn; // TRUE for any error (#N/A included)
/// Returns TRUE for any error value.
///
/// # Remarks
/// - Matches all error kinds, including `#N/A`.
/// - Non-error values always return FALSE.
/// - Arity mismatch returns `#VALUE!`.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Division error"
/// formula: '=ISERROR(1/0)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Normal value"
/// formula: '=ISERROR(123)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - ISERR
///   - ISNA
///   - IFERROR
/// faq:
///   - q: "Does ISERROR include #N/A?"
///     a: "Yes. ISERROR returns TRUE for all error kinds, including #N/A."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISERROR
/// Type: IsErrorFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISERROR(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsErrorFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISERROR"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            matches!(v, LiteralValue::Error(_)),
        )))
    }
}

#[derive(Debug)]
pub struct IsErrFn; // TRUE for any error except #N/A
/// Returns TRUE for any error except `#N/A`.
///
/// # Remarks
/// - `#N/A` specifically returns FALSE.
/// - Other errors such as `#DIV/0!` or `#VALUE!` return TRUE.
/// - Non-error values return FALSE.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "DIV/0 is an error excluding N/A"
/// formula: '=ISERR(1/0)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "N/A is excluded"
/// formula: '=ISERR(NA())'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - ISERROR
///   - ISNA
///   - IFERROR
/// faq:
///   - q: "What is the difference between ISERR and ISERROR?"
///     a: "ISERR excludes #N/A, while ISERROR treats #N/A as an error too."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISERR
/// Type: IsErrFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISERR(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsErrFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISERR"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        let is_err = match v {
            LiteralValue::Error(e) => e.kind != ExcelErrorKind::Na,
            _ => false,
        };
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            is_err,
        )))
    }
}

#[derive(Debug)]
pub struct IsNaFn; // TRUE only for #N/A
/// Returns TRUE only for the `#N/A` error.
///
/// # Remarks
/// - Other error kinds return FALSE.
/// - Non-error values return FALSE.
/// - Useful when `#N/A` has special business meaning.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Check for N/A"
/// formula: '=ISNA(NA())'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Other errors are not N/A"
/// formula: '=ISNA(1/0)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - NA
///   - IFNA
///   - ISERROR
/// faq:
///   - q: "Does ISNA return TRUE for errors other than #N/A?"
///     a: "No. It returns TRUE only when the value is exactly #N/A."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISNA
/// Type: IsNaFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISNA(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsNaFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISNA"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        let is_na = matches!(v, LiteralValue::Error(e) if e.kind==ExcelErrorKind::Na);
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            is_na,
        )))
    }
}

#[derive(Debug)]
pub struct IsFormulaFn;
/// Returns TRUE when the referenced cell contains a formula.
///
/// # Remarks
/// - A range reference checks its top-left cell.
/// - An argument that is not a reference (`ISFORMULA(10)`) returns `#VALUE!`, as in Excel.
/// - <https://support.microsoft.com/en-us/office/isformula-function-e4d1355f-7121-4ef2-801e-3839bfd6b1e5>
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Formula cell"
/// grid:
///   A1: "=1+1"
/// formula: '=ISFORMULA(A1)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Constant cell"
/// grid:
///   A1: 2
/// formula: '=ISFORMULA(A1)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - FORMULATEXT
///   - ISREF
/// faq:
///   - q: "What does ISFORMULA return for a value that is not a reference?"
///     a: "#VALUE!, as in Excel."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISFORMULA
/// Type: IsFormulaFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISFORMULA(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for IsFormulaFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "ISFORMULA"
    }

    fn semantic_contract(&self, arity: usize) -> Option<FunctionSemanticContract> {
        Some(workbook_metadata_contract(self.dependency_contract(arity)))
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn dispatch<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        self.eval(args, ctx)
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return arity_error();
        }
        let Ok(reference) = args[0].as_named_cells() else {
            return Ok(error_value(ExcelErrorKind::Value));
        };
        let Some(info) = ctx.inspect_reference(&reference)? else {
            return Ok(error_value(ExcelErrorKind::Value));
        };
        let Some(cell) = info.first_cell else {
            return Ok(error_value(ExcelErrorKind::Value));
        };
        Ok(scalar(LiteralValue::Boolean(
            ctx.formula_text_at_cell(cell)?.is_some(),
        )))
    }
}

/// Returns TRUE when the argument resolves to a reference.
///
/// Checks reference metadata without materializing the referenced value or range.
///
/// ```yaml,sandbox
/// title: "Cell reference"
/// formula: "=ISREF(A1)"
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Expression is not a reference"
/// formula: "=ISREF(1+1)"
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - FORMULATEXT
///   - SHEET
///   - ISFORMULA
/// faq:
///   - q: "Does ISREF read cell values?"
///     a: "No. It inspects whether the argument can resolve as a reference."
/// ```
#[derive(Debug)]
pub struct IsRefFn;
/// Returns TRUE when the argument resolves to a reference.
///
/// [formualizer-docgen:schema:start]
/// Name: ISREF
/// Type: IsRefFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISREF(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for IsRefFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "ISREF"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn dispatch<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        self.eval(args, ctx)
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return arity_error();
        }
        if args[0].is_several_areas() {
            return Ok(scalar(LiteralValue::Boolean(true)));
        }
        let Ok(reference) = args[0].as_named_cells() else {
            return Ok(scalar(LiteralValue::Boolean(false)));
        };
        let is_ref = match ctx.inspect_reference(&reference) {
            Ok(Some(info)) => info.first_cell.is_some() || info.sheet_count.is_some(),
            Ok(None) => true,
            Err(_) => false,
        };
        Ok(scalar(LiteralValue::Boolean(is_ref)))
    }
}

/// Returns the formula text stored in the referenced cell.
///
/// Retrieves formula source text for a single referenced cell without evaluating
/// that cell's value.
///
/// # Remarks
/// - Returns `#N/A` if the reference does not point at a formula cell.
/// - Staged formula text is preferred when present; otherwise canonical formula text is returned.
///
/// ```yaml,sandbox
/// title: "Formula text"
/// grid:
///   A1: "=1+2"
/// formula: "=FORMULATEXT(A1)"
/// expected: "=1 + 2"
/// ```
///
/// ```yaml,docs
/// related:
///   - ISFORMULA
///   - ISREF
///   - SHEET
/// faq:
///   - q: "Does FORMULATEXT evaluate the referenced formula?"
///     a: "No. It retrieves formula provenance/source text only."
/// ```
#[derive(Debug)]
pub struct FormulaTextFn;
/// Returns the formula text stored in the referenced cell.
///
/// [formualizer-docgen:schema:start]
/// Name: FORMULATEXT
/// Type: FormulaTextFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: FORMULATEXT(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for FormulaTextFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "FORMULATEXT"
    }

    fn semantic_contract(&self, arity: usize) -> Option<FunctionSemanticContract> {
        Some(workbook_metadata_contract(self.dependency_contract(arity)))
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn dispatch<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        self.eval(args, ctx)
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return arity_error();
        }
        let reference = match args[0].as_named_cells() {
            Ok(reference) => reference,
            Err(_) => return na_result(),
        };
        let Some(info) = ctx.inspect_reference(&reference)? else {
            return na_result();
        };
        let Some(cell) = info.first_cell else {
            return na_result();
        };
        match ctx.formula_text_at_cell(cell)? {
            Some(text) => Ok(scalar(LiteralValue::Text(text))),
            None => na_result(),
        }
    }
}

/// Returns the 1-based sheet index for the current sheet or a reference.
///
/// With no argument, returns the index of the sheet containing the formula. With
/// a reference or sheet-name text argument, returns that sheet's index.
///
/// ```yaml,sandbox
/// title: "Current sheet index"
/// formula: "=SHEET()"
/// expected: 1
/// ```
///
/// ```yaml,sandbox
/// title: "Referenced sheet index"
/// formula: "=SHEET(A1)"
/// expected: 1
/// ```
///
/// ```yaml,docs
/// related:
///   - SHEETS
///   - ISREF
///   - FORMULATEXT
/// faq:
///   - q: "Are sheet indexes 0-based?"
///     a: "No. SHEET returns Excel-style 1-based sheet indexes."
/// ```
#[derive(Debug)]
pub struct SheetFn;
/// Returns the 1-based sheet index for the current sheet or a reference.
///
/// [formualizer-docgen:schema:start]
/// Name: SHEET
/// Type: SheetFn
/// Min args: 0
/// Max args: variadic
/// Variadic: true
/// Signature: SHEET(arg1...: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for SheetFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "SHEET"
    }

    fn semantic_contract(&self, arity: usize) -> Option<FunctionSemanticContract> {
        Some(workbook_metadata_contract(self.dependency_contract(arity)))
    }
    fn min_args(&self) -> usize {
        0
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn dispatch<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        self.eval(args, ctx)
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.len() > 1 {
            return arity_error();
        }
        if args.is_empty() {
            return ctx
                .current_sheet_index()
                .map(|idx| scalar(LiteralValue::Int(idx as i64)))
                .map(Ok)
                .unwrap_or_else(na_result);
        }

        if let Ok(reference) = args[0].as_named_cells() {
            let Some(info) = ctx.inspect_reference(&reference)? else {
                return na_result();
            };
            return info
                .first_sheet_index
                .map(|idx| scalar(LiteralValue::Int(idx as i64)))
                .map(Ok)
                .unwrap_or_else(na_result);
        }

        match args[0].value()?.into_literal() {
            LiteralValue::Text(name) => ctx
                .sheet_index_by_name(name.as_ref())
                .map(|idx| scalar(LiteralValue::Int(idx as i64)))
                .map(Ok)
                .unwrap_or_else(na_result),
            LiteralValue::Error(e) => Ok(scalar(LiteralValue::Error(e))),
            _ => arity_error(),
        }
    }
}

/// Returns the number of sheets in the workbook or reference span.
///
/// With no argument, returns the active workbook sheet count. With a reference,
/// returns the number of sheets covered by that reference.
///
/// ```yaml,sandbox
/// title: "Workbook sheet count"
/// formula: "=SHEETS()"
/// expected: 1
/// ```
///
/// ```yaml,sandbox
/// title: "Single-sheet reference count"
/// formula: "=SHEETS(A1)"
/// expected: 1
/// ```
///
/// ```yaml,docs
/// related:
///   - SHEET
///   - ISREF
///   - FORMULATEXT
/// faq:
///   - q: "What does SHEETS return for ordinary references?"
///     a: "Ordinary references cover one sheet, so the result is 1."
/// ```
#[derive(Debug)]
pub struct SheetsFn;
/// Returns the number of sheets in the workbook or covered by a 3D reference.
///
/// [formualizer-docgen:schema:start]
/// Name: SHEETS
/// Type: SheetsFn
/// Min args: 0
/// Max args: variadic
/// Variadic: true
/// Signature: SHEETS(arg1...: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for SheetsFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "SHEETS"
    }

    fn semantic_contract(&self, arity: usize) -> Option<FunctionSemanticContract> {
        Some(workbook_metadata_contract(self.dependency_contract(arity)))
    }
    fn min_args(&self) -> usize {
        0
    }
    fn variadic(&self) -> bool {
        true
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn dispatch<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        self.eval(args, ctx)
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.len() > 1 {
            return arity_error();
        }
        if args.is_empty() {
            return ctx
                .workbook_sheet_count()
                .map(|count| scalar(LiteralValue::Int(count as i64)))
                .map(Ok)
                .unwrap_or_else(na_result);
        }
        let reference = match args[0].as_named_cells() {
            Ok(reference) => reference,
            Err(_) => return arity_error(),
        };
        let Some(info) = ctx.inspect_reference(&reference)? else {
            return na_result();
        };
        info.sheet_count
            .map(|count| scalar(LiteralValue::Int(count as i64)))
            .map(Ok)
            .unwrap_or_else(na_result)
    }
}

#[derive(Debug)]
pub struct TypeFn;
/// Returns an Excel TYPE code describing the value category.
///
/// # Remarks
/// - Codes: `1` number, `2` text, `4` logical, `64` array.
/// - Errors are propagated unchanged instead of returning `16`.
/// - Blank values map to numeric code `1` in this implementation.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Text type code"
/// formula: '=TYPE("abc")'
/// expected: 2
/// ```
///
/// ```yaml,sandbox
/// title: "Boolean type code"
/// formula: '=TYPE(TRUE)'
/// expected: 4
/// ```
///
/// ```yaml,docs
/// related:
///   - ISNUMBER
///   - ISTEXT
///   - ISLOGICAL
/// faq:
///   - q: "How are errors handled by TYPE?"
///     a: "Errors are propagated unchanged instead of returning Excel's error type code 16."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: TYPE
/// Type: TypeFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: TYPE(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for TypeFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "TYPE"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal(); // Propagate errors directly
        if let LiteralValue::Error(e) = v {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e)));
        }
        let code = match v {
            LiteralValue::Int(_)
            | LiteralValue::Number(_)
            | LiteralValue::Empty
            | LiteralValue::Date(_)
            | LiteralValue::DateTime(_)
            | LiteralValue::Time(_)
            | LiteralValue::Duration(_) => 1,
            LiteralValue::Text(_) => 2,
            LiteralValue::Boolean(_) => 4,
            LiteralValue::Array(_) => 64,
            LiteralValue::Error(_) => unreachable!(),
            LiteralValue::Pending => 1, // treat as blank/zero numeric; may change
        };
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(code)))
    }
}

#[derive(Debug)]
pub struct NaFn; // NA() -> #N/A error
/// Returns the `#N/A` error value.
///
/// # Remarks
/// - `NA()` is commonly used to mark missing lookup results.
/// - The function takes no arguments.
/// - The returned value is an error and propagates through dependent formulas.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Direct N/A"
/// formula: '=NA()'
/// expected: "#N/A"
/// ```
///
/// ```yaml,sandbox
/// title: "Detect N/A"
/// formula: '=ISNA(NA())'
/// expected: true
/// ```
///
/// ```yaml,docs
/// related:
///   - ISNA
///   - IFNA
///   - IFERROR
/// faq:
///   - q: "When should I use NA() intentionally?"
///     a: "Use it to mark missing data so lookups and downstream checks can distinguish absent values from blanks."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: NA
/// Type: NaFn
/// Min args: 0
/// Max args: 0
/// Variadic: false
/// Signature: NA()
/// Arg schema: []
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for NaFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "NA"
    }
    fn min_args(&self) -> usize {
        0
    }
    fn eval<'a, 'b, 'c>(
        &self,
        _args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
            ExcelError::new(ExcelErrorKind::Na),
        )))
    }
}

#[derive(Debug)]
pub struct NFn; // N(value)
/// Converts a value to its numeric representation.
///
/// # Remarks
/// - Numbers pass through unchanged; booleans convert to `1`/`0`.
/// - Text and blank values convert to `0`.
/// - Errors propagate unchanged.
/// - Temporal values are converted using serial number representation.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Boolean to number"
/// formula: '=N(TRUE)'
/// expected: 1
/// ```
///
/// ```yaml,sandbox
/// title: "Text to zero"
/// formula: '=N("hello")'
/// expected: 0
/// ```
///
/// ```yaml,docs
/// related:
///   - VALUE
///   - T
///   - TYPE
/// faq:
///   - q: "What does N do with text and blanks?"
///     a: "Text and blank values convert to 0, while existing errors are passed through."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: N
/// Type: NFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: N(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for NFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "N"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = match args[0].value()? {
            // N takes one scalar: a multi-cell range intersects with the formula's own row /
            // column, exactly as the `@` operator does (`=N(A1:A3)` in row 2 reads A2).
            crate::traits::CalcValue::Range(rv) if rv.as_1x1().is_none() => {
                implicit_intersect(&rv, ctx.current_cell())
            }
            other => other.into_literal(),
        };
        match v {
            LiteralValue::Int(i) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(i))),
            LiteralValue::Number(n) => {
                Ok(crate::traits::CalcValue::Scalar(LiteralValue::Number(n)))
            }
            LiteralValue::Date(_)
            | LiteralValue::DateTime(_)
            | LiteralValue::Time(_)
            | LiteralValue::Duration(_) => {
                // Convert via serial number helper
                if let Some(serial) = v.as_serial_number() {
                    Ok(crate::traits::CalcValue::Scalar(LiteralValue::Number(
                        serial,
                    )))
                } else {
                    Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(0)))
                }
            }
            LiteralValue::Boolean(b) => {
                Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(if b {
                    1
                } else {
                    0
                })))
            }
            LiteralValue::Text(_) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(0))),
            LiteralValue::Empty => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(0))),
            LiteralValue::Array(rows) => {
                // N does not lift over arrays: like Excel, an array constant (or a multi-cell
                // range that survived implicit intersection) reduces to its top-left element.
                let first = rows
                    .into_iter()
                    .next()
                    .and_then(|row| row.into_iter().next())
                    .unwrap_or(LiteralValue::Empty);
                Ok(crate::traits::CalcValue::Scalar(n_of_scalar(first)))
            }
            LiteralValue::Error(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
            LiteralValue::Pending => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(0))),
        }
    }
}

/// Implicit intersection of a multi-cell range with the formula cell: an Nx1 range picks by
/// row, a 1xM range by column, a block by both; no intersection is `#VALUE!`. A materialised
/// array (the `__tmp` backing sheet) is anchored at the formula cell, so its top-left wins.
pub(crate) fn implicit_intersect(
    rv: &crate::engine::range_view::RangeView<'_>,
    current: Option<crate::reference::CellRef>,
) -> LiteralValue {
    if rv.is_empty() {
        return LiteralValue::Error(ExcelError::new_value());
    }
    if rv.sheet_name() == "__tmp" {
        return rv.get_cell(0, 0);
    }
    let Some(cell) = current else {
        return rv.get_cell(0, 0);
    };
    let (row, col) = (cell.coord.row() as usize, cell.coord.col() as usize);
    let (rows, cols) = rv.dims();
    let (sr, sc) = (rv.start_row(), rv.start_col());
    let in_rows = (sr..sr + rows).contains(&row);
    let in_cols = (sc..sc + cols).contains(&col);
    match (cols == 1, rows == 1) {
        (true, _) if in_rows => rv.get_cell(row - sr, 0),
        (_, true) if in_cols => rv.get_cell(0, col - sc),
        (false, false) if in_rows && in_cols => rv.get_cell(row - sr, col - sc),
        _ => LiteralValue::Error(ExcelError::new_value()),
    }
}

/// `N` of one already-scalar value (the top-left element of an array argument).
fn n_of_scalar(v: LiteralValue) -> LiteralValue {
    match v {
        LiteralValue::Int(_) | LiteralValue::Number(_) | LiteralValue::Error(_) => v,
        LiteralValue::Boolean(b) => LiteralValue::Int(if b { 1 } else { 0 }),
        LiteralValue::Date(_)
        | LiteralValue::DateTime(_)
        | LiteralValue::Time(_)
        | LiteralValue::Duration(_) => v
            .as_serial_number()
            .map(LiteralValue::Number)
            .unwrap_or(LiteralValue::Int(0)),
        _ => LiteralValue::Int(0),
    }
}

#[derive(Debug)]
pub struct TFn; // T(value)
/// Returns text when input is text, otherwise returns empty text.
///
/// # Remarks
/// - Text values pass through unchanged.
/// - Errors propagate unchanged.
/// - Numbers, booleans, and blanks return an empty string.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Text passthrough"
/// formula: '=T("report")'
/// expected: "report"
/// ```
///
/// ```yaml,sandbox
/// title: "Number becomes empty text"
/// formula: '=T(99)'
/// expected: ""
/// ```
///
/// ```yaml,docs
/// related:
///   - N
///   - ISTEXT
///   - TYPE
/// faq:
///   - q: "Does T hide non-text values?"
///     a: "Yes. Non-text inputs become an empty string, but errors are still propagated."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: T
/// Type: TFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: T(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for TFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "T"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        match v {
            LiteralValue::Text(s) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Text(s))),
            LiteralValue::Error(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
            _ => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Text(
                String::new(),
            ))),
        }
    }
}

/// The whole number `ISEVEN` and `ISODD` look at: cut toward zero, and 1e-10 short of the next one
/// is the next one, in Excel.
pub fn whole_for_parity(n: f64) -> i64 {
    (n.abs() + 1e-10).trunc() as i64
}

/// ISEVEN(number) - Returns TRUE if number is even
#[derive(Debug)]
pub struct IsEvenFn;
/// Returns TRUE when a number is even.
///
/// # Remarks
/// - Numeric input is truncated toward zero before parity is checked.
/// - Booleans are coerced (`TRUE` -> 1, `FALSE` -> 0).
/// - Non-numeric text returns `#VALUE!`.
/// - Errors propagate unchanged.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Even integer"
/// formula: '=ISEVEN(6)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Decimal truncation before parity"
/// formula: '=ISEVEN(3.9)'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - ISODD
///   - ISNUMBER
///   - N
/// faq:
///   - q: "How are decimals handled by ISEVEN?"
///     a: "The number is truncated toward zero before checking even/odd parity."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISEVEN
/// Type: IsEvenFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISEVEN(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsEvenFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISEVEN"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        let n = match v {
            LiteralValue::Error(e) => {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e)));
            }
            LiteralValue::Int(i) => i as f64,
            LiteralValue::Number(n) => n,
            LiteralValue::Boolean(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
            _ => {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                    ExcelError::new_value(),
                )));
            }
        };
        let n = whole_for_parity(n);
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            n % 2 == 0,
        )))
    }
}

/// ISODD(number) - Returns TRUE if number is odd
#[derive(Debug)]
pub struct IsOddFn;
/// Returns TRUE when a number is odd.
///
/// # Remarks
/// - Numeric input is truncated toward zero before parity is checked.
/// - Booleans are coerced (`TRUE` -> 1, `FALSE` -> 0).
/// - Non-numeric text returns `#VALUE!`.
/// - Errors propagate unchanged.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Odd integer"
/// formula: '=ISODD(7)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Boolean coercion"
/// formula: '=ISODD(TRUE)'
/// expected: true
/// ```
///
/// ```yaml,docs
/// related:
///   - ISEVEN
///   - ISNUMBER
///   - N
/// faq:
///   - q: "Are booleans valid inputs for ISODD?"
///     a: "Yes. TRUE is treated as 1 and FALSE as 0 before the odd check."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISODD
/// Type: IsOddFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISODD(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for IsOddFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISODD"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        let n = match v {
            LiteralValue::Error(e) => {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e)));
            }
            LiteralValue::Int(i) => i as f64,
            LiteralValue::Number(n) => n,
            LiteralValue::Boolean(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
            _ => {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                    ExcelError::new_value(),
                )));
            }
        };
        let n = whole_for_parity(n);
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            n % 2 != 0,
        )))
    }
}

/// The number Excel's `ERROR.TYPE` gives an error, which is also the order `XLOOKUP` and `XMATCH`
/// have errors in. `None` for one that is not in Excel's table.
pub(crate) fn error_type_number(kind: ExcelErrorKind) -> Option<i64> {
    Some(match kind {
        ExcelErrorKind::Null => 1,
        ExcelErrorKind::Div => 2,
        ExcelErrorKind::Value => 3,
        ExcelErrorKind::Ref => 4,
        ExcelErrorKind::Name => 5,
        ExcelErrorKind::Num => 6,
        ExcelErrorKind::Na => 7,
        // Excel: #GETTING_DATA 8, #SPILL! 9, #CONNECT! 10, #BLOCKED! 11, #UNKNOWN! 12,
        // #FIELD! 13, #CALC! 14.
        ExcelErrorKind::Error => 8,
        ExcelErrorKind::Spill => 9,
        ExcelErrorKind::Connect => 10,
        ExcelErrorKind::Blocked => 11,
        ExcelErrorKind::Unknown => 12,
        ExcelErrorKind::Field => 13,
        ExcelErrorKind::Calc => 14,
        ExcelErrorKind::Busy | ExcelErrorKind::Python => return None,
        // Non-Excel kinds map onto #UNKNOWN! and codes past Excel's table.
        ExcelErrorKind::NImpl => 12,
        ExcelErrorKind::Circ => 15,
        ExcelErrorKind::Cancelled => 16,
    })
}

/// ERROR.TYPE(error_val) - Returns a number corresponding to an error type
/// Returns:
///   1 = #NULL!
///   2 = #DIV/0!
///   3 = #VALUE!
///   4 = #REF!
///   5 = #NAME?
///   6 = #NUM!
///   7 = #N/A
///   8 = #GETTING_DATA (not commonly used)
///   #N/A if the value is not an error
///
/// NOTE: Error codes 9-13 are non-standard extensions for internal error types.
#[derive(Debug)]
pub struct ErrorTypeFn;
/// Returns the numeric code for a specific error value.
///
/// # Remarks
/// - Standard mappings include: `#NULL!`=1, `#DIV/0!`=2, `#VALUE!`=3, `#REF!`=4, `#NAME?`=5, `#NUM!`=6, `#N/A`=7.
/// - Non-error inputs return `#N/A`.
/// - Additional internal error kinds may map to extended non-standard codes.
///
/// # Examples
///
/// ```yaml,sandbox
/// title: "Map DIV/0 to code"
/// formula: '=ERROR.TYPE(1/0)'
/// expected: 2
/// ```
///
/// ```yaml,sandbox
/// title: "Non-error input returns N/A"
/// formula: '=ERROR.TYPE(10)'
/// expected: "#N/A"
/// ```
///
/// ```yaml,docs
/// related:
///   - ISERROR
///   - ISNA
///   - IFERROR
/// faq:
///   - q: "What if the input is not an error value?"
///     a: "ERROR.TYPE returns #N/A when the input is not an error."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ERROR.TYPE
/// Type: ErrorTypeFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ERROR.TYPE(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
impl Function for ErrorTypeFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ERROR.TYPE"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        match v {
            LiteralValue::Error(e) => {
                let Some(code) = error_type_number(e.kind) else {
                    return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                        ExcelError::new_na(),
                    )));
                };
                Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(code)))
            }
            _ => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_na(),
            ))),
        }
    }
}

/// Returns TRUE when the value is anything other than text.
///
/// # Remarks
/// - Text literals return FALSE.
/// - Numbers, booleans, blanks, and errors return TRUE.
/// - This is the logical complement of `ISTEXT` in the current engine semantics.
///
/// # Examples
///
/// ```excel
/// =ISNONTEXT(42)
/// ```
///
/// ```yaml,sandbox
/// title: "Number is non-text"
/// formula: '=ISNONTEXT(42)'
/// expected: true
/// ```
///
/// ```yaml,sandbox
/// title: "Text is not non-text"
/// formula: '=ISNONTEXT("alpha")'
/// expected: false
/// ```
///
/// ```yaml,docs
/// related:
///   - ISTEXT
///   - TYPE
/// faq:
///   - q: "Do errors count as non-text values?"
///     a: "Yes. This implementation treats any non-text value, including errors, as TRUE for ISNONTEXT."
/// ```
/// [formualizer-docgen:schema:start]
/// Name: ISNONTEXT
/// Type: IsNonTextFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISNONTEXT(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE, ELEMENTWISE
/// [formualizer-docgen:schema:end]
#[derive(Debug)]
pub struct IsNonTextFn;
/// [formualizer-docgen:schema:start]
/// Name: ISNONTEXT
/// Type: IsNonTextFn
/// Min args: 1
/// Max args: 1
/// Variadic: false
/// Signature: ISNONTEXT(arg1: any@scalar)
/// Arg schema: arg1{kinds=any,required=true,shape=scalar,by_ref=false,coercion=None,max=None,repeating=None,default=false}
/// Caps: PURE
/// [formualizer-docgen:schema:end]
impl Function for IsNonTextFn {
    func_caps!(PURE, ELEMENTWISE);
    fn name(&self) -> &'static str {
        "ISNONTEXT"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn dependency_contract(&self, arity: usize) -> Option<FunctionDependencyContract> {
        FunctionDependencyContract::static_scalar_all_args(arity)
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new_value(),
            )));
        }
        let v = args[0].value()?.into_literal();
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Boolean(
            !matches!(v, LiteralValue::Text(_)),
        )))
    }
}

/* ───────────────────────────── CELL / INFO / AREAS ───────────────────────────── */

fn cell_info_text(arg: &ArgumentHandle<'_, '_>) -> Result<String, ExcelError> {
    let v = match arg.value()? {
        CalcValue::Scalar(v) => v,
        CalcValue::Range(rv) => rv.get_cell(0, 0),
        CalcValue::Callable(_) => return Err(ExcelError::new(ExcelErrorKind::Value)),
    };
    match v {
        LiteralValue::Text(s) => Ok(s),
        LiteralValue::Error(e) => Err(e),
        _ => Err(ExcelError::new(ExcelErrorKind::Value)),
    }
}

/// Quote a sheet name the way `ADDRESS(..., sheet_text)` does when it needs quoting.
fn sheet_prefix(sheet: &str) -> String {
    let needs_quotes = sheet
        .chars()
        .any(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
        || sheet.chars().next().is_some_and(|c| c.is_ascii_digit());
    if needs_quotes {
        format!("'{}'!", sheet.replace('\'', "''"))
    } else {
        format!("{sheet}!")
    }
}

/// What `CELL("format" | "color" | "parentheses")` report for a number format code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellFormatInfo {
    /// Excel's format code: `G`, `F0`, `,2`, `C2`, `P0`, `S2`, `D1`…`D9`, with `-` appended when
    /// negative numbers are coloured and `()` when positive numbers are in parentheses.
    pub code: String,
    /// Negative numbers are drawn in a colour (`CELL("color")` is 1).
    pub color: bool,
    /// Positive (or all) numbers are in parentheses (`CELL("parentheses")` is 1).
    pub parentheses: bool,
}

/// One format section with quoted text, `\x` / `_x` / `*x` escapes and `[...]` brackets taken
/// out, lower-cased: what is left are the format's own tokens.
fn format_section_tokens(section: &str) -> String {
    let mut out = String::new();
    let mut chars = section.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                // `[$€-407]` / `[$USD]` is a currency; keep a `$` marker for it. Colours,
                // conditions and elapsed-time brackets (`[h]`) keep their letter for the date test.
                let mut inner = String::new();
                for b in chars.by_ref() {
                    if b == ']' {
                        break;
                    }
                    inner.push(b);
                }
                let lower = inner.to_ascii_lowercase();
                if let Some(rest) = lower.strip_prefix('$') {
                    if !rest.is_empty() && !rest.starts_with('-') {
                        out.push('$');
                    }
                } else if matches!(lower.as_str(), "h" | "hh" | "m" | "mm" | "s" | "ss") {
                    out.push_str(&lower);
                }
            }
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Split a format code on its `;` section separators (outside quotes and brackets).
fn format_sections(code: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let (mut start, mut in_quotes, mut in_brackets, mut escaped) = (0, false, false, false);
    for (i, c) in code.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if !in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '[' if !in_quotes => in_brackets = true,
            ']' if !in_quotes => in_brackets = false,
            ';' if !in_quotes && !in_brackets => {
                sections.push(&code[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    sections.push(&code[start..]);
    sections
}

/// Does a section name a colour (`[Red]`, `[Color10]`)?
fn section_has_color(section: &str) -> bool {
    const COLORS: [&str; 8] = [
        "black", "blue", "cyan", "green", "magenta", "red", "white", "yellow",
    ];
    let lower = section.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find(']') else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        if COLORS.contains(&inner) || inner.starts_with("color") {
            return true;
        }
        rest = &rest[open + close + 1..];
    }
    false
}

/// Excel's `CELL("format")` code for a number format, with its `color` / `parentheses` flags
/// (support.microsoft.com "CELL function": `G`, `F0`, `,2`, `C2-`, `P0`, `S2`, `D1`…`D9`).
/// `None` (no format) is General.
pub(crate) fn cell_format_info(number_format: Option<&str>) -> CellFormatInfo {
    let code = number_format.map(str::trim).unwrap_or("");
    let sections = format_sections(code);
    let first = sections.first().copied().unwrap_or("");
    let tokens = format_section_tokens(first);
    // A colour on the negative section (or, with one section, on that one) is the `-` suffix.
    let color = match sections.len() {
        0 => false,
        1 => section_has_color(first),
        _ => section_has_color(sections[1]),
    };
    let parentheses = tokens.contains('(') && tokens.contains(')');
    let decimals = |tokens: &str| -> usize {
        tokens
            .split_once('.')
            .map(|(_, after)| {
                after
                    .chars()
                    .take_while(|c| matches!(c, '0' | '#' | '?' | ','))
                    .filter(|c| matches!(c, '0' | '#' | '?'))
                    .count()
            })
            .unwrap_or(0)
            .min(15)
    };
    let has = |c: char| tokens.contains(c);
    let base = if tokens.is_empty() || tokens == "general" || tokens.contains("general") {
        "G".to_string()
    } else if tokens.contains('@') && !has('0') && !has('#') {
        // Text format: Excel for Mac answers `G` (asked directly, 2026-11-17).
        "G".to_string()
    } else if has('s') && !has('h') && !has('d') && !has('y') {
        // Minutes and seconds without hours (`mm:ss`, `[mm]:ss`, `mm:ss.0`): not one of Excel's
        // date / time families; Excel for Mac answers `G`.
        "G".to_string()
    } else if has('y') || has('d') || has('h') || has('s') || (has('m') && !has('0') && !has('#')) {
        date_format_code(&tokens)
    } else if has('%') {
        format!("P{}", decimals(&tokens))
    } else if tokens.contains("e+") || tokens.contains("e-") {
        format!("S{}", decimals(&tokens))
    } else if tokens.contains('/') && tokens.contains('?') {
        // Fractions report General.
        "G".to_string()
    } else if has('$')
        || tokens
            .chars()
            .any(|c| matches!(c, '€' | '£' | '¥' | '₩' | '₹'))
        || accounting_symbol(first)
    {
        format!("C{}", decimals(&tokens))
    } else if has(',') {
        format!(",{}", decimals(&tokens))
    } else {
        format!("F{}", decimals(&tokens))
    };
    let mut out = base;
    if color {
        out.push('-');
    }
    if parentheses {
        out.push_str("()");
    }
    CellFormatInfo {
        code: out,
        color,
        parentheses,
    }
}

/// An Accounting format: a currency symbol written as quoted text and a repeat fill (`*`) that
/// pushes it to the cell's edge (`_("$"* #,##0.00_)…`, Excel's built-in 44). Excel answers `C` for
/// it, while a quoted symbol with no fill (`#,##0.00 "€"`) stays a number (`,2`).
fn accounting_symbol(section: &str) -> bool {
    let mut quoted_symbol = false;
    let mut fill = false;
    let mut chars = section.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                    if matches!(q, '$' | '€' | '£' | '¥' | '₩' | '₹') {
                        quoted_symbol = true;
                    }
                }
            }
            '\\' | '_' => {
                chars.next();
            }
            '*' => {
                fill = true;
                chars.next();
            }
            _ => {}
        }
    }
    quoted_symbol && fill
}

/// `D1`…`D9` for a date / time section's tokens (lower-cased, literals removed).
fn date_format_code(tokens: &str) -> String {
    let has_year = tokens.contains('y');
    let has_day = tokens.contains('d');
    let has_month_name = tokens.contains("mmm");
    let has_hour = tokens.contains('h');
    let has_seconds = tokens.contains('s');
    let am_pm = tokens.contains("am/pm") || tokens.contains("a/p");
    let date = has_year || has_day || has_month_name || (tokens.contains('m') && !has_hour);
    let code = if date && has_month_name {
        match (has_day, has_year) {
            (true, true) => 1,
            (true, false) => 2,
            (false, _) => 3,
        }
    } else if date {
        // Numeric dates: m/d/yy (with or without a time) is D4, a month and day alone D5.
        if has_year || has_hour { 4 } else { 5 }
    } else {
        match (has_seconds, am_pm) {
            (true, true) => 6,
            (false, true) => 7,
            (true, false) => 8,
            (false, false) => 9,
        }
    };
    format!("D{code}")
}

/// `CELL(info_type, [reference])` — Excel's cell-metadata function for the info types the engine can
/// answer without host layout data: address, col, row, contents, type, prefix, protect, width,
/// format, filename, color, parentheses. With no reference it reports on the formula's own cell
/// (Excel uses the last-changed cell; the engine has no such notion).
///
/// `format`, `color`, `parentheses`, `prefix`, `protect` and `width` read how the cell looks from
/// the host ([`EvaluationContext::about_cell`](crate::traits::EvaluationContext::about_cell); one
/// that keeps none answers as for a cell nobody formatted). `width` is two values side by side: the
/// width in whole characters, and whether it is the sheet's default. `prefix` is that of a text
/// somebody typed: a formula's text has none. `filename` is empty for an unsaved workbook. Unknown
/// info types are `#VALUE!` like Excel.
#[derive(Debug)]
pub struct CellFn;

/// How wide a column of a new workbook is, in whole characters, in Excel for Windows.
const EXCEL_DEFAULT_WIDTH: f64 = 8.0;

static ARG_CELL: std::sync::LazyLock<Vec<ArgSchema>> = std::sync::LazyLock::new(|| {
    vec![
        ArgSchema::any(),
        ArgSchema {
            kinds: smallvec::smallvec![formualizer_common::ArgKind::Any],
            required: false,
            by_ref: true,
            shape: crate::args::ShapeKind::Range,
            coercion: formualizer_common::CoercionPolicy::None,
            max: None,
            repeating: None,
            default: None,
        },
    ]
});

// Volatile like Excel's CELL / INFO ("volatile … depending on the arguments"), so a host's
// workbook-identity change (a rename) or a sheet change reaches them on the next recalc:
// https://learn.microsoft.com/en-us/office/client-developer/excel/excel-recalculation
impl Function for CellFn {
    func_caps!(VOLATILE);
    fn name(&self) -> &'static str {
        "CELL"
    }
    fn semantic_contract(&self, arity: usize) -> Option<FunctionSemanticContract> {
        Some(workbook_metadata_contract(self.dependency_contract(arity)))
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_CELL[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.is_empty() || args.len() > 2 {
            return arity_error();
        }
        let info_type = cell_info_text(&args[0])?.to_ascii_lowercase();

        // Resolve the reported cell: (sheet name if not the current sheet, row, col, value).
        let mut about_reference = None;
        let (sheet, row, col, value): (Option<String>, u32, u32, LiteralValue) = match args.get(1) {
            Some(arg) if !arg.is_skipped() => {
                let reference = arg
                    .as_named_cells()
                    .map_err(|_| ExcelError::new(ExcelErrorKind::Value))?;
                let (sheet, row, col) = match &reference {
                    formualizer_parse::parser::ReferenceType::Cell {
                        sheet, row, col, ..
                    } => (sheet.clone(), *row, *col),
                    formualizer_parse::parser::ReferenceType::Range {
                        sheet,
                        start_row,
                        start_col,
                        ..
                    } => (
                        sheet.clone(),
                        start_row.unwrap_or(1),
                        start_col.unwrap_or(1),
                    ),
                    formualizer_parse::parser::ReferenceType::Cell3D {
                        sheet_first,
                        row,
                        col,
                        ..
                    } => (Some(sheet_first.clone()), *row, *col),
                    _ => return Ok(error_value(ExcelErrorKind::Value)),
                };
                let value = match arg.value()? {
                    CalcValue::Scalar(v) => v,
                    CalcValue::Range(rv) => rv.get_cell(0, 0),
                    CalcValue::Callable(_) => LiteralValue::Empty,
                };
                about_reference = ctx.inspect_reference(&reference)?;
                let sheet = sheet.filter(|s| !s.eq_ignore_ascii_case(ctx.current_sheet()));
                (sheet, row, col, value)
            }
            _ => {
                let Some(cell) = ctx.current_cell() else {
                    return Ok(error_value(ExcelErrorKind::Value));
                };
                // The formula's own value is not knowable mid-evaluation; Excel reports the last
                // edited cell here, so treat "contents" of the anchor as blank.
                // Engine `Coord`s are 0-based; report Excel's 1-based row/column.
                (
                    None,
                    cell.coord.row() + 1,
                    cell.coord.col() + 1,
                    LiteralValue::Empty,
                )
            }
        };

        let about = |ask: CellAsk| ctx.about_cell(sheet.as_deref(), row, col, ask);
        let look = || {
            let format = match about(CellAsk::NumberFormat) {
                Some(CellAnswer::NumberFormat(format)) => Some(format),
                _ => None,
            };
            cell_format_info(format.as_deref())
        };

        let result = match info_type.as_str() {
            "address" => {
                let prefix = sheet.as_deref().map(sheet_prefix).unwrap_or_default();
                // `ReferenceType` columns are 1-based; `col_to_letters` takes a 0-based index.
                LiteralValue::Text(format!(
                    "{prefix}${}${row}",
                    crate::reference::Coord::col_to_letters(col.saturating_sub(1))
                ))
            }
            "row" => LiteralValue::Int(row as i64),
            "col" => LiteralValue::Int(col as i64),
            "contents" => match value {
                LiteralValue::Empty => LiteralValue::Int(0),
                other => other,
            },
            "type" => LiteralValue::Text(
                match value {
                    LiteralValue::Empty => "b",
                    LiteralValue::Text(_) => "l",
                    _ => "v",
                }
                .to_string(),
            ),
            "prefix" => {
                let is_formula = match about_reference.and_then(|info| info.first_cell) {
                    Some(cell) => ctx.formula_text_at_cell(cell)?.is_some(),
                    None => false,
                };
                let prefix = if is_formula || !matches!(value, LiteralValue::Text(_)) {
                    ""
                } else {
                    match about(CellAsk::Alignment) {
                        Some(CellAnswer::Alignment(CellAlignment::Center)) => "^",
                        Some(CellAnswer::Alignment(CellAlignment::Right)) => "\"",
                        Some(CellAnswer::Alignment(CellAlignment::Fill)) => "\\",
                        _ => "'",
                    }
                };
                LiteralValue::Text(prefix.to_string())
            }
            // Not in Excel's documentation, but Excel answers it.
            "sheet" => match about_reference.and_then(|info| info.first_sheet_index) {
                Some(index) => LiteralValue::Int(index as i64),
                None => return Ok(error_value(ExcelErrorKind::Value)),
            },
            "protect" => {
                let unlocked = matches!(about(CellAsk::Locked), Some(CellAnswer::Locked(false)));
                LiteralValue::Int(i64::from(!unlocked))
            }
            "width" => {
                let (characters, is_default) = match about(CellAsk::Width) {
                    Some(CellAnswer::Width {
                        characters,
                        is_default,
                    }) => (characters.round(), is_default),
                    _ => (EXCEL_DEFAULT_WIDTH, true),
                };
                return Ok(CalcValue::Range(
                    crate::engine::range_view::RangeView::from_owned_rows(
                        vec![vec![
                            LiteralValue::Number(characters),
                            LiteralValue::Boolean(is_default),
                        ]],
                        ctx.date_system(),
                    ),
                ));
            }
            "format" => LiteralValue::Text(look().code),
            // `{directory}[{file}]{sheet}`, so `MID(CELL("filename"),FIND("]",…)+1,…)` yields the
            // sheet name; an unsaved workbook (no identity) is "" as in Excel.
            "filename" => match ctx.workbook_identity() {
                Some(id) if !id.file_name.is_empty() => LiteralValue::Text(format!(
                    "{}[{}]{}",
                    id.directory,
                    id.file_name,
                    sheet.as_deref().unwrap_or(ctx.current_sheet())
                )),
                _ => LiteralValue::Text(String::new()),
            },
            "color" => LiteralValue::Int(look().color as i64),
            "parentheses" => LiteralValue::Int(look().parentheses as i64),
            _ => return Ok(error_value(ExcelErrorKind::Value)),
        };
        Ok(scalar(result))
    }
}

/// `INFO(type_text)` — environment facts: `directory`, `osversion` and `system` come from the host's
/// [`crate::engine::WorkbookIdentity`] (else the values Excel reports on a default Windows
/// install); `numfile` is the sheet count; `memavail` / `memused` / `totmem` are `#N/A` as in
/// Excel 2007+.
/// <https://support.microsoft.com/en-us/office/info-function-725f259a-0e4b-49b3-8b52-58815c69acae>
#[derive(Debug)]
pub struct InfoFn;

impl Function for InfoFn {
    // Volatile, as Excel lists it (learn.microsoft.com "Excel Recalculation"): `INFO("recalc")`
    // follows a calculation-mode change on the next recalc.
    func_caps!(VOLATILE);
    fn name(&self) -> &'static str {
        "INFO"
    }
    fn semantic_contract(&self, arity: usize) -> Option<FunctionSemanticContract> {
        Some(workbook_metadata_contract(self.dependency_contract(arity)))
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_ANY_ONE[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return arity_error();
        }
        let type_text = cell_info_text(&args[0])?.trim().to_ascii_lowercase();
        let identity = ctx.workbook_identity().unwrap_or_default();
        let result = match type_text.as_str() {
            "directory" => LiteralValue::Text(identity.directory),
            "numfile" => LiteralValue::Int(ctx.workbook_sheet_count().unwrap_or(1) as i64),
            "origin" => LiteralValue::Text("$A:$A$1".to_string()),
            "osversion" => LiteralValue::Text(
                identity
                    .os_version
                    .unwrap_or_else(|| "Windows (64-bit) NT 10.00".to_string()),
            ),
            // "Automatic" or "Manual" (Automatic Except for Data Tables reports "Automatic").
            "recalc" => LiteralValue::Text(
                if ctx.manual_calculation() {
                    "Manual"
                } else {
                    "Automatic"
                }
                .to_string(),
            ),
            "release" => LiteralValue::Text("16.0".to_string()),
            "system" => LiteralValue::Text(identity.system.unwrap_or_else(|| "pcdos".to_string())),
            // Removed in Excel 2007: "these values are no longer supported" and return #N/A.
            "memavail" | "memused" | "totmem" => return Ok(error_value(ExcelErrorKind::Na)),
            _ => return Ok(error_value(ExcelErrorKind::Value)),
        };
        Ok(scalar(result))
    }
}

/// `AREAS(reference)` — the number of areas in a reference: one per operand of a parenthesised
/// union `(A1:B2,D4)`, else 1. A non-reference argument is `#VALUE!`.
#[derive(Debug)]
pub struct AreasFn;

static ARG_AREAS: std::sync::LazyLock<Vec<ArgSchema>> = std::sync::LazyLock::new(|| {
    vec![ArgSchema {
        kinds: smallvec::smallvec![formualizer_common::ArgKind::Any],
        required: true,
        by_ref: true,
        shape: crate::args::ShapeKind::Range,
        coercion: formualizer_common::CoercionPolicy::None,
        max: None,
        repeating: None,
        default: None,
    }]
});

impl Function for AreasFn {
    func_caps!(PURE);
    fn name(&self) -> &'static str {
        "AREAS"
    }
    fn min_args(&self) -> usize {
        1
    }
    fn arg_schema(&self) -> &'static [ArgSchema] {
        &ARG_AREAS[..]
    }
    fn eval<'a, 'b, 'c>(
        &self,
        args: &'c [ArgumentHandle<'a, 'b>],
        _ctx: &dyn FunctionContext<'b>,
    ) -> Result<CalcValue<'b>, ExcelError> {
        if args.len() != 1 {
            return arity_error();
        }
        match args[0].as_reference_areas().as_deref() {
            // A defined name is a reference syntactically; it still has to resolve
            // (`=AREAS(FOO)` with FOO undefined is `#NAME?`, not 1).
            Ok([formualizer_parse::parser::ReferenceType::NamedRange(_)]) => {
                match args[0].range_view() {
                    Ok(_) => Ok(scalar(LiteralValue::Int(1))),
                    Err(e) => Ok(scalar(LiteralValue::Error(e))),
                }
            }
            // A parenthesised union `(A1,B2)` is one area per operand.
            Ok(areas) => Ok(scalar(LiteralValue::Int(areas.len() as i64))),
            Err(_) if args[0].as_named_cells().is_ok() => Ok(scalar(LiteralValue::Int(1))),
            Err(_) => match args[0].value()?.into_literal() {
                LiteralValue::Error(e) => Err(e),
                _ => Ok(error_value(ExcelErrorKind::Value)),
            },
        }
    }
}

pub fn register_builtins() {
    use std::sync::Arc;
    crate::function_registry::register_builtin(Arc::new(CellFn));
    crate::function_registry::register_builtin(Arc::new(InfoFn));
    crate::function_registry::register_builtin(Arc::new(AreasFn));
    crate::function_registry::register_builtin(Arc::new(IsNumberFn));
    crate::function_registry::register_builtin(Arc::new(IsTextFn));
    crate::function_registry::register_builtin(Arc::new(IsNonTextFn));
    crate::function_registry::register_builtin(Arc::new(IsLogicalFn));
    crate::function_registry::register_builtin(Arc::new(IsBlankFn));
    crate::function_registry::register_builtin(Arc::new(IsErrorFn));
    crate::function_registry::register_builtin(Arc::new(IsErrFn));
    crate::function_registry::register_builtin(Arc::new(IsNaFn));
    crate::function_registry::register_builtin(Arc::new(IsFormulaFn));
    crate::function_registry::register_builtin(Arc::new(IsRefFn));
    crate::function_registry::register_builtin(Arc::new(FormulaTextFn));
    crate::function_registry::register_builtin(Arc::new(SheetFn));
    crate::function_registry::register_builtin(Arc::new(SheetsFn));
    crate::function_registry::register_builtin(Arc::new(IsEvenFn));
    crate::function_registry::register_builtin(Arc::new(IsOddFn));
    crate::function_registry::register_builtin(Arc::new(ErrorTypeFn));
    crate::function_registry::register_builtin(Arc::new(TypeFn));
    crate::function_registry::register_builtin(Arc::new(NaFn));
    crate::function_registry::register_builtin(Arc::new(NFn));
    crate::function_registry::register_builtin(Arc::new(TFn));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_workbook::TestWorkbook;
    use formualizer_parse::parser::{ASTNode, ASTNodeType};
    fn interp(wb: &TestWorkbook) -> crate::interpreter::Interpreter<'_> {
        wb.interpreter()
    }

    #[test]
    fn isnumber_numeric_and_date() {
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IsNumberFn));
        let ctx = interp(&wb);
        let f = ctx.context.get_function("", "ISNUMBER").unwrap();
        let num = ASTNode::new(
            ASTNodeType::Literal(LiteralValue::Number(std::f64::consts::PI)),
            None,
        );
        let date = ASTNode::new(
            ASTNodeType::Literal(LiteralValue::Date(
                chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            )),
            None,
        );
        let txt = ASTNode::new(ASTNodeType::Literal(LiteralValue::Text("x".into())), None);
        let args_num = vec![crate::traits::ArgumentHandle::new(&num, &ctx)];
        let args_date = vec![crate::traits::ArgumentHandle::new(&date, &ctx)];
        let args_txt = vec![crate::traits::ArgumentHandle::new(&txt, &ctx)];
        assert_eq!(
            f.dispatch(&args_num, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(true)
        );
        assert_eq!(
            f.dispatch(&args_date, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(true)
        );
        assert_eq!(
            f.dispatch(&args_txt, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(false)
        );
    }

    #[test]
    fn istest_and_isblank() {
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IsTextFn));
        let ctx = interp(&wb);
        let f = ctx.context.get_function("", "ISTEXT").unwrap();
        let t = ASTNode::new(ASTNodeType::Literal(LiteralValue::Text("abc".into())), None);
        let n = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(5)), None);
        let args_t = vec![crate::traits::ArgumentHandle::new(&t, &ctx)];
        let args_n = vec![crate::traits::ArgumentHandle::new(&n, &ctx)];
        assert_eq!(
            f.dispatch(&args_t, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(true)
        );
        assert_eq!(
            f.dispatch(&args_n, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(false)
        );

        // ISBLANK
        let wb2 = TestWorkbook::new().with_function(std::sync::Arc::new(IsBlankFn));
        let ctx2 = interp(&wb2);
        let f2 = ctx2.context.get_function("", "ISBLANK").unwrap();
        let blank = ASTNode::new(ASTNodeType::Literal(LiteralValue::Empty), None);
        let blank_args = vec![crate::traits::ArgumentHandle::new(&blank, &ctx2)];
        assert_eq!(
            f2.dispatch(&blank_args, &ctx2.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(true)
        );
    }

    #[test]
    fn iserror_variants() {
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(IsErrorFn));
        let ctx = interp(&wb);
        let f = ctx.context.get_function("", "ISERROR").unwrap();
        let err = ASTNode::new(
            ASTNodeType::Literal(LiteralValue::Error(ExcelError::new(ExcelErrorKind::Div))),
            None,
        );
        let ok = ASTNode::new(ASTNodeType::Literal(LiteralValue::Int(1)), None);
        let a_err = vec![crate::traits::ArgumentHandle::new(&err, &ctx)];
        let a_ok = vec![crate::traits::ArgumentHandle::new(&ok, &ctx)];
        assert_eq!(
            f.dispatch(&a_err, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(true)
        );
        assert_eq!(
            f.dispatch(&a_ok, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Boolean(false)
        );
    }

    #[test]
    fn type_codes_basic() {
        let wb = TestWorkbook::new().with_function(std::sync::Arc::new(TypeFn));
        let ctx = interp(&wb);
        let f = ctx.context.get_function("", "TYPE").unwrap();
        let v_num = ASTNode::new(ASTNodeType::Literal(LiteralValue::Number(2.0)), None);
        let v_txt = ASTNode::new(ASTNodeType::Literal(LiteralValue::Text("hi".into())), None);
        let v_bool = ASTNode::new(ASTNodeType::Literal(LiteralValue::Boolean(true)), None);
        let v_err = ASTNode::new(
            ASTNodeType::Literal(LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value))),
            None,
        );
        let v_arr = ASTNode::new(
            ASTNodeType::Literal(LiteralValue::Array(vec![vec![LiteralValue::Int(1)]])),
            None,
        );
        let a_num = vec![crate::traits::ArgumentHandle::new(&v_num, &ctx)];
        let a_txt = vec![crate::traits::ArgumentHandle::new(&v_txt, &ctx)];
        let a_bool = vec![crate::traits::ArgumentHandle::new(&v_bool, &ctx)];
        let a_err = vec![crate::traits::ArgumentHandle::new(&v_err, &ctx)];
        let a_arr = vec![crate::traits::ArgumentHandle::new(&v_arr, &ctx)];
        assert_eq!(
            f.dispatch(&a_num, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Int(1)
        );
        assert_eq!(
            f.dispatch(&a_txt, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Int(2)
        );
        assert_eq!(
            f.dispatch(&a_bool, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Int(4)
        );
        match f
            .dispatch(&a_err, &ctx.function_context(None))
            .unwrap()
            .into_literal()
        {
            LiteralValue::Error(e) => assert_eq!(e, "#VALUE!"),
            _ => panic!(),
        }
        assert_eq!(
            f.dispatch(&a_arr, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Int(64)
        );
    }

    #[test]
    fn na_and_n_and_t() {
        let wb = TestWorkbook::new()
            .with_function(std::sync::Arc::new(NaFn))
            .with_function(std::sync::Arc::new(NFn))
            .with_function(std::sync::Arc::new(TFn));
        let ctx = wb.interpreter();
        // NA()
        let na_fn = ctx.context.get_function("", "NA").unwrap();
        match na_fn
            .eval(&[], &ctx.function_context(None))
            .unwrap()
            .into_literal()
        {
            LiteralValue::Error(e) => assert_eq!(e, "#N/A"),
            _ => panic!(),
        }
        // N()
        let n_fn = ctx.context.get_function("", "N").unwrap();
        let val = ASTNode::new(ASTNodeType::Literal(LiteralValue::Boolean(true)), None);
        let args = vec![crate::traits::ArgumentHandle::new(&val, &ctx)];
        assert_eq!(
            n_fn.dispatch(&args, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Int(1)
        );
        // T()
        let t_fn = ctx.context.get_function("", "T").unwrap();
        let txt = ASTNode::new(ASTNodeType::Literal(LiteralValue::Text("abc".into())), None);
        let args_t = vec![crate::traits::ArgumentHandle::new(&txt, &ctx)];
        assert_eq!(
            t_fn.dispatch(&args_t, &ctx.function_context(None))
                .unwrap()
                .into_literal(),
            LiteralValue::Text("abc".into())
        );
    }

    /// rowsncolumns/spreadsheet (demo-app-monorepo#57258 E-9): `CELL("format")` answers Excel's code
    /// for the cell's number format (support.microsoft.com "CELL function").
    #[test]
    fn cell_format_codes_follow_excels_table() {
        for (format, code) in [
            (None, "G"),
            (Some("General"), "G"),
            (Some("0"), "F0"),
            (Some("0.00"), "F2"),
            (Some("#,##0"), ",0"),
            (Some("#,##0.00"), ",2"),
            (Some("$#,##0_);($#,##0)"), "C0"),
            (Some("$#,##0_);[Red]($#,##0)"), "C0-"),
            (Some("$#,##0.00_);($#,##0.00)"), "C2"),
            (Some("$#,##0.00_);[Red]($#,##0.00)"), "C2-"),
            (
                Some("_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)"),
                "C2",
            ),
            (Some("[$€-407] #,##0.00"), "C2"),
            (Some("0%"), "P0"),
            (Some("0.00%"), "P2"),
            (Some("0.00E+00"), "S2"),
            (Some("# ?/?"), "G"),
            (Some("# ??/??"), "G"),
            (Some("m/d/yy"), "D4"),
            (Some("m/d/yyyy"), "D4"),
            (Some("m/d/yy h:mm"), "D4"),
            (Some("mm/dd/yy"), "D4"),
            (Some("d-mmm-yy"), "D1"),
            (Some("dd-mmm-yy"), "D1"),
            (Some("d-mmm"), "D2"),
            (Some("dd-mmm"), "D2"),
            (Some("mmm-yy"), "D3"),
            (Some("mm/dd"), "D5"),
            (Some("h:mm:ss AM/PM"), "D6"),
            (Some("h:mm AM/PM"), "D7"),
            (Some("h:mm:ss"), "D8"),
            (Some("h:mm"), "D9"),
            (Some("[h]:mm:ss"), "D8"),
            (Some("0;[Red]0"), "F0-"),
            (Some("0.00_);(0.00)"), "F2"),
            (Some("(0.00)"), "F2()"),
            // Excel for Mac (asked directly): text and minutes:seconds formats are `G`, the
            // Accounting format is `C2` whether its symbol is quoted or not.
            (Some("@"), "G"),
            (Some("mm:ss"), "G"),
            (Some("[mm]:ss"), "G"),
            (Some("mm:ss.0"), "G"),
            (
                Some("_(\"$\"* #,##0.00_);_(\"$\"* (#,##0.00);_(\"$\"* \"-\"??_);_(@_)"),
                "C2",
            ),
            (Some("#,##0.00 \"€\""), ",2"),
            (Some("0.0%"), "P1"),
        ] {
            assert_eq!(cell_format_info(format).code, code, "{format:?}");
        }
        let red = cell_format_info(Some("$#,##0_);[Red]($#,##0)"));
        assert!(red.color && !red.parentheses);
        let paren = cell_format_info(Some("(#,##0)"));
        assert!(paren.parentheses && !paren.color);
    }

    #[test]
    fn cell_reads_the_reported_cells_number_format_from_the_host() {
        let wb = TestWorkbook::new()
            .with_function(std::sync::Arc::new(CellFn))
            .with_cell("Sheet1", 1, 1, LiteralValue::Number(0.25))
            .with_answer_about(
                "Sheet1",
                (1, 1),
                CellAsk::NumberFormat,
                CellAnswer::NumberFormat("0%".into()),
            )
            .with_cell("Sheet1", 2, 1, LiteralValue::Number(-5.0))
            .with_answer_about(
                "Sheet1",
                (2, 1),
                CellAsk::NumberFormat,
                CellAnswer::NumberFormat("$#,##0.00_);[Red]($#,##0.00)".into()),
            )
            .with_cell("Sheet1", 3, 1, LiteralValue::Number(1.0));
        let eval = |formula: &str| {
            let mut parser = formualizer_parse::parser::Parser::new(formula).unwrap();
            let ast = parser.parse().unwrap();
            interp(&wb).evaluate_ast(&ast).unwrap().into_literal()
        };
        assert_eq!(
            eval("=CELL(\"format\",A1)"),
            LiteralValue::Text("P0".into())
        );
        assert_eq!(
            eval("=CELL(\"format\",A2)"),
            LiteralValue::Text("C2-".into())
        );
        assert_eq!(eval("=CELL(\"color\",A2)"), LiteralValue::Int(1));
        assert_eq!(eval("=CELL(\"parentheses\",A2)"), LiteralValue::Int(0));
        // A cell the host keeps no format for is General.
        assert_eq!(eval("=CELL(\"format\",A3)"), LiteralValue::Text("G".into()));
        assert_eq!(eval("=CELL(\"color\",A3)"), LiteralValue::Int(0));
    }

    #[test]
    fn cell_answers_how_the_cell_looks_as_excel_does() {
        let text = |text: &str| LiteralValue::Text(text.into());
        let width = CellAnswer::Width {
            characters: 12.6,
            is_default: false,
        };
        let mut wb = TestWorkbook::new()
            .with_function(std::sync::Arc::new(CellFn))
            .with_cell("Sheet1", 1, 1, text("plain"))
            .with_cell("Sheet1", 5, 1, LiteralValue::Number(5.0))
            .with_answer_about("Sheet1", (1, 1), CellAsk::Locked, CellAnswer::Locked(false))
            .with_answer_about("Sheet1", (1, 1), CellAsk::Width, width);
        for (row, alignment) in [
            (2, CellAlignment::Center),
            (3, CellAlignment::Right),
            (4, CellAlignment::Fill),
            (5, CellAlignment::Right),
        ] {
            if row < 5 {
                wb = wb.with_cell("Sheet1", row, 1, text("aligned"));
            }
            let answer = CellAnswer::Alignment(alignment);
            wb = wb.with_answer_about("Sheet1", (row, 1), CellAsk::Alignment, answer);
        }
        let eval = |formula: &str| {
            let mut parser = formualizer_parse::parser::Parser::new(formula).unwrap();
            let ast = parser.parse().unwrap();
            interp(&wb).evaluate_ast(&ast).unwrap().into_literal()
        };
        // A number has no prefix, however it is aligned.
        for (cell, prefix) in [
            ("A1", "'"),
            ("A2", "^"),
            ("A3", "\""),
            ("A4", "\\"),
            ("A5", ""),
        ] {
            assert_eq!(eval(&format!("=CELL(\"prefix\",{cell})")), text(prefix));
        }
        assert_eq!(eval("=CELL(\"protect\",A1)"), LiteralValue::Int(0));
        assert_eq!(eval("=CELL(\"protect\",A2)"), LiteralValue::Int(1));
        let pair = |width: f64, is_default: bool| {
            let pair = vec![
                LiteralValue::Number(width),
                LiteralValue::Boolean(is_default),
            ];
            LiteralValue::Array(vec![pair])
        };
        assert_eq!(eval("=CELL(\"width\",A1)"), pair(13.0, false));
        assert_eq!(eval("=CELL(\"width\",A2)"), pair(EXCEL_DEFAULT_WIDTH, true));
        assert!(matches!(
            eval("=CELL(\" width\",A1)"),
            LiteralValue::Error(_)
        ));
    }
}
