use crate::engine::lookup_index_cache::{LookupAxis, LookupIndex};
use crate::engine::range_view::RangeView;
use crate::engine::row_visibility::VisibilityMaskMode;
pub use crate::function::Function;
use crate::interpreter::Interpreter;
use crate::reference::CellRef;
use formualizer_common::{
    LiteralValue,
    error::{ExcelError, ExcelErrorKind},
};
use std::any::Any;
use std::borrow::Cow;
use std::fmt::Debug;
use std::rc::Rc;
use std::sync::Arc;

use formualizer_parse::parser::{ASTNode, ASTNodeType, ReferenceType, TableSpecifier};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReferenceInfo {
    /// Excel-style 1-based index of the first sheet covered by the reference.
    pub first_sheet_index: Option<usize>,
    /// Number of sheets covered by the reference (`1` for ordinary references, `N` for 3D refs).
    pub sheet_count: Option<usize>,
    /// Top-left / first cell addressed by the reference, when it resolves to a concrete cell.
    pub first_cell: Option<CellRef>,
}

/* ───────────────────────────── Range ───────────────────────────── */

pub trait Range: Debug + Send + Sync {
    fn get(&self, row: usize, col: usize) -> Result<LiteralValue, ExcelError>;
    fn dimensions(&self) -> (usize, usize);

    fn is_sparse(&self) -> bool {
        false
    }

    // Handle infinite ranges (A:A, 1:1)
    fn is_infinite(&self) -> bool {
        false
    }

    fn materialise(&self) -> Cow<'_, [Vec<LiteralValue>]> {
        Cow::Owned(
            (0..self.dimensions().0)
                .map(|r| {
                    (0..self.dimensions().1)
                        .map(|c| self.get(r, c).unwrap_or(LiteralValue::Empty))
                        .collect()
                })
                .collect(),
        )
    }

    fn iter_cells<'a>(&'a self) -> Box<dyn Iterator<Item = LiteralValue> + 'a> {
        let (rows, cols) = self.dimensions();
        Box::new((0..rows).flat_map(move |r| (0..cols).map(move |c| self.get(r, c).unwrap())))
    }
    fn iter_rows<'a>(&'a self) -> Box<dyn Iterator<Item = Vec<LiteralValue>> + 'a> {
        let (rows, cols) = self.dimensions();
        Box::new((0..rows).map(move |r| (0..cols).map(|c| self.get(r, c).unwrap()).collect()))
    }

    /* down-cast hook for SIMD back-ends */
    fn as_any(&self) -> &dyn Any;
}

/* blanket dyn passthrough */
impl Range for Box<dyn Range> {
    fn get(&self, r: usize, c: usize) -> Result<LiteralValue, ExcelError> {
        (**self).get(r, c)
    }
    fn dimensions(&self) -> (usize, usize) {
        (**self).dimensions()
    }
    fn is_sparse(&self) -> bool {
        (**self).is_sparse()
    }
    fn materialise(&self) -> Cow<'_, [Vec<LiteralValue>]> {
        (**self).materialise()
    }
    fn iter_cells<'a>(&'a self) -> Box<dyn Iterator<Item = LiteralValue> + 'a> {
        (**self).iter_cells()
    }
    fn iter_rows<'a>(&'a self) -> Box<dyn Iterator<Item = Vec<LiteralValue>> + 'a> {
        (**self).iter_rows()
    }
    fn as_any(&self) -> &dyn Any {
        (**self).as_any()
    }
}

/* ────────────────────── ArgumentHandle helpers ───────────────────── */

pub type CowValue<'a> = Cow<'a, LiteralValue>;

pub trait CustomCallable: Send + Sync {
    /// Declared parameter count — the most arguments a call may supply.
    fn arity(&self) -> usize;

    /// Parameters a helper (`MAP`, `BYROW`, …) must supply an argument for: the
    /// declared count minus the ones written as optional (`[name]`).
    fn min_arity(&self) -> usize {
        self.arity()
    }

    fn invoke<'ctx>(
        &self,
        interp: &Interpreter<'ctx>,
        args: &[LiteralValue],
    ) -> Result<CalcValue<'ctx>, ExcelError>;

    /// [`Self::invoke`] with arguments that may themselves be lambdas
    /// (`LAMBDA(f,f(2))(LAMBDA(y,y*10))`). A callable that takes values only reads one as the
    /// error an uncalled `LAMBDA` is.
    fn invoke_with<'ctx>(
        &self,
        interp: &Interpreter<'ctx>,
        args: Vec<CalcValue<'ctx>>,
    ) -> Result<CalcValue<'ctx>, ExcelError> {
        let values: Vec<LiteralValue> = args.into_iter().map(CalcValue::into_literal).collect();
        self.invoke(interp, &values)
    }
}

#[derive(Clone)]
pub enum CalcValue<'a> {
    Scalar(LiteralValue),
    Range(RangeView<'a>),
    Callable(Arc<dyn CustomCallable>),
}

impl<'a> std::fmt::Debug for CalcValue<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalcValue::Scalar(v) => f.debug_tuple("Scalar").field(v).finish(),
            CalcValue::Range(rv) => {
                let (r, c) = rv.dims();
                f.debug_tuple("Range").field(&(r, c)).finish()
            }
            CalcValue::Callable(_) => f.write_str("Callable(<opaque>)"),
        }
    }
}

impl<'a> CalcValue<'a> {
    pub fn into_literal(self) -> LiteralValue {
        match self {
            CalcValue::Scalar(s) => s,
            CalcValue::Range(rv) => {
                let (rows, cols) = rv.dims();
                if rows == 1 && cols == 1 {
                    rv.get_cell(0, 0)
                } else {
                    match rv.owned_rows() {
                        Ok(data) => LiteralValue::Array(data),
                        Err(e) => LiteralValue::Error(e),
                    }
                }
            }
            CalcValue::Callable(_) => LiteralValue::Error(
                ExcelError::new(ExcelErrorKind::Calc).with_message("LAMBDA value must be invoked"),
            ),
        }
    }

    pub fn as_scalar(&self) -> Option<&LiteralValue> {
        match self {
            CalcValue::Scalar(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_range(&self) -> Option<&RangeView<'a>> {
        match self {
            CalcValue::Range(r) => Some(r),
            _ => None,
        }
    }

    pub fn as_callable(&self) -> Option<&Arc<dyn CustomCallable>> {
        match self {
            CalcValue::Callable(c) => Some(c),
            _ => None,
        }
    }

    pub fn into_owned(self) -> LiteralValue {
        self.into_literal()
    }
}

impl From<CalcValue<'_>> for LiteralValue {
    fn from(val: CalcValue<'_>) -> Self {
        val.into_literal()
    }
}

impl<'a> PartialEq<LiteralValue> for CalcValue<'a> {
    fn eq(&self, other: &LiteralValue) -> bool {
        match self {
            CalcValue::Scalar(s) => s == other,
            CalcValue::Range(rv) => match other {
                LiteralValue::Array(arr) => {
                    let (rows, cols) = rv.dims();
                    if arr.len() != rows {
                        return false;
                    }
                    for (r, row) in arr.iter().enumerate() {
                        if row.len() != cols {
                            return false;
                        }
                        for (c, cell) in row.iter().enumerate() {
                            if &rv.get_cell(r, c) != cell {
                                return false;
                            }
                        }
                    }
                    true
                }
                _ => {
                    let (rows, cols) = rv.dims();
                    rows == 1 && cols == 1 && &rv.get_cell(0, 0) == other
                }
            },
            CalcValue::Callable(_) => false,
        }
    }
}

impl<'a> PartialEq<CalcValue<'a>> for LiteralValue {
    fn eq(&self, other: &CalcValue<'a>) -> bool {
        other == self
    }
}

pub enum EvaluatedArg<'a> {
    LiteralValue(CowValue<'a>),
    Range(Box<dyn Range>),
}

enum ArgumentExpr<'a> {
    Ast(&'a ASTNode),
    Arena {
        id: crate::engine::arena::AstNodeId,
        data_store: &'a crate::engine::arena::DataStore,
        sheet_registry: &'a crate::engine::sheet_registry::SheetRegistry,
    },
}

/// What [`ArgumentHandle::list_argument`] finds in one argument of a function over a list.
pub(crate) enum ListArgument<'b> {
    /// The cells of a reference.
    Cells(RangeView<'b>),
    /// The items of an array, typed or worked out.
    Array(RangeView<'b>),
    /// One value of the formula's own.
    Value(LiteralValue),
}

/// Whether a function over a list reads this value differently in a cell than as a value of the
/// formula's own.
pub(crate) fn differs_in_a_cell(value: &CalcValue<'_>) -> bool {
    matches!(value, CalcValue::Scalar(v) if literal_differs_in_a_cell(v))
}

fn literal_differs_in_a_cell(value: &LiteralValue) -> bool {
    matches!(
        value,
        LiteralValue::Text(_) | LiteralValue::Boolean(_) | LiteralValue::Empty
    )
}

enum ArgumentKind {
    Cells,
    Array,
    Computed,
    Value,
}

/// The interpreter an argument is worked out with: the call's own, or one of its own that holds
/// the names a `LET` gives.
pub(crate) enum InterpRef<'a, 'b> {
    Borrowed(&'a Interpreter<'b>),
    Scoped(Rc<Interpreter<'b>>),
}

impl<'b> std::ops::Deref for InterpRef<'_, 'b> {
    type Target = Interpreter<'b>;
    fn deref(&self) -> &Interpreter<'b> {
        match self {
            InterpRef::Borrowed(interp) => interp,
            InterpRef::Scoped(interp) => interp,
        }
    }
}

impl Clone for InterpRef<'_, '_> {
    fn clone(&self) -> Self {
        match self {
            InterpRef::Borrowed(interp) => InterpRef::Borrowed(interp),
            InterpRef::Scoped(interp) => InterpRef::Scoped(interp.clone()),
        }
    }
}

impl<'a, 'b> From<&'a Interpreter<'b>> for InterpRef<'a, 'b> {
    fn from(interp: &'a Interpreter<'b>) -> Self {
        InterpRef::Borrowed(interp)
    }
}

/// The call an argument is, with its own arguments as they have been worked out so far.
struct ArgumentCall<'a, 'b> {
    function: Arc<dyn Function>,
    args: Vec<ArgumentHandle<'a, 'b>>,
}

/// Whether the function `name` can answer with cells: called for its value and then for the cells
/// it hands on, it is to work its arguments out once.
fn hands_cells_on(name: &str) -> bool {
    const NAMES: [&str; 12] = [
        "IF",
        "IFS",
        "SWITCH",
        "CHOOSE",
        "LET",
        "XLOOKUP",
        "TAKE",
        "DROP",
        "TRIMRANGE",
        "INDEX",
        "OFFSET",
        "INDIRECT",
    ];
    let name = match name.get(..6) {
        Some(prefix) if prefix.eq_ignore_ascii_case("_xlfn.") => &name[6..],
        _ => name,
    };
    NAMES.iter().any(|known| known.eq_ignore_ascii_case(name))
}

pub struct ArgumentHandle<'a, 'b> {
    expr: ArgumentExpr<'a>,
    interp: InterpRef<'a, 'b>,
    cached_ast: std::cell::OnceCell<ASTNode>,
    cached_ref: std::cell::OnceCell<ReferenceType>,
    /// Memoized result of [`Self::value`]. `Function::dispatch` evaluates
    /// every argument once during schema validation and the function's `eval`
    /// evaluates it again — without this cache that re-entry compounds to
    /// 2^depth evaluations of the innermost node for nested non-short-circuit
    /// calls (measured: depth 12 ⇒ 4096 evaluations). The handle is created
    /// per call site and per evaluation, so the memo can never go stale
    /// across recalcs. `value_with_env` is intentionally NOT memoized (the
    /// local env changes the result).
    cached_value: std::cell::OnceCell<Result<crate::traits::CalcValue<'b>, ExcelError>>,
    /// The call this argument is, for a function that [`hands_cells_on`]: its value and the cells
    /// it hands on are asked of the same arguments, which keep what they were worked out to. Two
    /// calls with arguments of their own would work a nest of depth d out 2^d times.
    call: std::cell::RefCell<Option<Rc<ArgumentCall<'a, 'b>>>>,
    /// This argument under the names a `LET` gives it, see [`Self::in_scope`].
    scoped: std::cell::OnceCell<Box<ArgumentHandle<'a, 'b>>>,
}

impl<'a, 'b> ArgumentHandle<'a, 'b> {
    /// The workbook's date system (1900 or 1904) the argument's serials belong to.
    pub fn date_system(&self) -> crate::engine::DateSystem {
        self.interp.context.date_system()
    }

    pub(crate) fn new(node: &'a ASTNode, interp: impl Into<InterpRef<'a, 'b>>) -> Self {
        Self::of(ArgumentExpr::Ast(node), interp.into())
    }

    fn of(expr: ArgumentExpr<'a>, interp: InterpRef<'a, 'b>) -> Self {
        Self {
            expr,
            interp,
            cached_ast: std::cell::OnceCell::new(),
            cached_ref: std::cell::OnceCell::new(),
            cached_value: std::cell::OnceCell::new(),
            call: std::cell::RefCell::new(None),
            scoped: std::cell::OnceCell::new(),
        }
    }

    pub(crate) fn new_arena(
        id: crate::engine::arena::AstNodeId,
        interp: impl Into<InterpRef<'a, 'b>>,
        data_store: &'a crate::engine::arena::DataStore,
        sheet_registry: &'a crate::engine::sheet_registry::SheetRegistry,
    ) -> Self {
        let expr = ArgumentExpr::Arena {
            id,
            data_store,
            sheet_registry,
        };
        Self::of(expr, interp.into())
    }

    /// The interpreter this argument is evaluated against (used to build synthetic
    /// per-element handles when an `ELEMENTWISE` function lifts over an array argument).
    pub(crate) fn interp(&self) -> InterpRef<'a, 'b> {
        self.interp.clone()
    }

    /// A fresh handle over the same argument expression (empty memo caches). Lets a function
    /// re-invoke itself with some arguments substituted while the others stay lazy references
    /// (`lift::lift_array_arguments`); the handle itself is deliberately not `Clone`.
    pub(crate) fn rebound<'c>(&self) -> ArgumentHandle<'c, 'b>
    where
        'a: 'c,
    {
        self.bound_to(self.interp.clone())
    }

    fn bound_to<'c>(&self, interp: InterpRef<'c, 'b>) -> ArgumentHandle<'c, 'b>
    where
        'a: 'c,
    {
        let expr = match &self.expr {
            ArgumentExpr::Ast(node) => ArgumentExpr::Ast(node),
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => ArgumentExpr::Arena {
                id: *id,
                data_store,
                sheet_registry,
            },
        };
        ArgumentHandle::of(expr, interp)
    }

    /// This argument under the names `env` gives, for `LET`: the first call says which, and every
    /// later one gets the same argument back, worked out as far as it was.
    pub(crate) fn in_scope(&self, env: crate::interpreter::LocalEnv) -> &ArgumentHandle<'a, 'b> {
        self.scoped.get_or_init(|| {
            let interp = InterpRef::Scoped(Rc::new(self.interp.with_local_env(env)));
            Box::new(self.bound_to(interp))
        })
    }

    /// This argument as [`Self::in_scope`] left it.
    pub(crate) fn scoped(&self) -> Option<&ArgumentHandle<'a, 'b>> {
        self.scoped.get().map(|scoped| scoped.as_ref())
    }

    /// The call this argument is, when its function [`hands_cells_on`].
    fn call_of_cells(&self) -> Option<Rc<ArgumentCall<'a, 'b>>> {
        // Looked at from outside a formula, whole columns side by side are still to be told apart.
        if !self.interp.has_one_end() {
            return None;
        }
        if let Some(call) = self.call.borrow().as_ref() {
            return Some(call.clone());
        }
        let context = self.interp.context;
        let call = match &self.expr {
            ArgumentExpr::Ast(node) => {
                let ASTNodeType::Function { name, args } = &node.node_type else {
                    return None;
                };
                if !hands_cells_on(name) {
                    return None;
                }
                ArgumentCall {
                    function: context.get_function("", name)?,
                    args: args
                        .iter()
                        .map(|arg| ArgumentHandle::new(arg, self.interp.clone()))
                        .collect(),
                }
            }
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let Some(crate::engine::arena::AstNodeData::Function { name_id, .. }) =
                    data_store.get_node(*id)
                else {
                    return None;
                };
                let name = data_store.resolve_ast_string(*name_id);
                if !hands_cells_on(name) {
                    return None;
                }
                ArgumentCall {
                    function: context.get_function("", name)?,
                    args: data_store
                        .get_args(*id)?
                        .iter()
                        .map(|arg| {
                            ArgumentHandle::new_arena(
                                *arg,
                                self.interp.clone(),
                                data_store,
                                sheet_registry,
                            )
                        })
                        .collect(),
                }
            }
        };
        let call = Rc::new(call);
        *self.call.borrow_mut() = Some(call.clone());
        Some(call)
    }

    /// [`Self::rebound`] that keeps what this argument was worked out to, so a call made again
    /// for each item of another argument does not work it out again.
    pub(crate) fn rebound_with_its_value<'c>(&self) -> ArgumentHandle<'c, 'b>
    where
        'a: 'c,
    {
        let again = self.rebound();
        if let Some(value) = self.cached_value.get() {
            let _ = again.cached_value.set(value.clone());
        }
        again
    }

    /// Whether this argument is a reference to cells, written or worked out (`OFFSET(…)`).
    pub(crate) fn holds_cells(&self) -> bool {
        let bound_to_a_value = self
            .local_binding_value()
            .is_some_and(|local| !matches!(local, crate::interpreter::LocalBinding::Reference(_)));
        !bound_to_a_value
            && match self.ast_kind() {
                Ok(ArgumentKind::Cells) => true,
                Ok(ArgumentKind::Computed) => self.reference_for_eval().is_ok(),
                _ => false,
            }
    }

    /// Whether this argument is written as a whole column or a whole row (`A:A`, `3:3`).
    pub(crate) fn is_open_ended(&self) -> bool {
        match &self.expr {
            ArgumentExpr::Ast(node) => matches!(
                &node.node_type,
                ASTNodeType::Reference {
                    reference: ReferenceType::Range { start_row, start_col, end_row, end_col, .. },
                    ..
                } if start_row.is_none()
                    || start_col.is_none()
                    || end_row.is_none()
                    || end_col.is_none()
            ),
            ArgumentExpr::Arena { id, data_store, .. } => data_store.reference_is_open(*id),
        }
    }

    /// Excel's lenient text→number coercion for a value read from this argument, with the
    /// evaluating interpreter's locale and clock: numbers / booleans / blanks as `to_number_strict`,
    /// numeric text (`"1,000"`, `"$5"`, `"50%"`), date/time text (`"1/2/2024"`, `"6:00 PM"`) and
    /// year-less date text (`"1/2"`, `"Jan 2"`) resolved in the clock's year — the same coercion
    /// the operators and `VALUE()` apply. Host-registered functions use this so their text
    /// arguments cannot drift from the builtins'.
    pub fn lenient_number(&self, value: &LiteralValue) -> Result<f64, ExcelError> {
        self.interp.lenient_number(value)
    }

    pub fn value(&self) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        self.cached_value
            .get_or_init(|| self.compute_value())
            .clone()
    }

    fn compute_value(&self) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        if let Some(call) = self.call_of_cells() {
            let value = self
                .interp
                .value_of_call(call.function.as_ref(), &call.args);
            // Only a value that reads differently in a cell has anyone ask for the cell: the
            // arguments of any other, which can be large arrays, are let go.
            if !value.as_ref().is_ok_and(differs_in_a_cell) {
                self.call.borrow_mut().take();
            }
            return value;
        }
        match &self.expr {
            ArgumentExpr::Ast(node) => {
                if let ASTNodeType::Literal(ref v) = node.node_type {
                    return Ok(crate::traits::CalcValue::Scalar(v.clone()));
                }
                self.interp.evaluate_union_argument(node)
            }
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => self
                .interp
                .evaluate_union_argument_arena(*id, data_store, sheet_registry),
        }
    }

    pub fn current_env(&self) -> crate::interpreter::LocalEnv {
        self.interp.local_env().clone()
    }

    /// The reference this argument denotes, for `LET` to bind a name to a reference rather than to
    /// the cells' current values: a reference node (relocated for the evaluation offset, or an
    /// earlier local already bound to a reference), a reference-returning call (`OFFSET`, `INDEX`,
    /// `INDIRECT`), a range / intersection operator or a spill reference. A workbook name is bound
    /// to the range it defines; a name that is a constant, a formula or a lambda, and any
    /// value-shaped expression, is `Err` so the caller binds the value instead. Materializes no
    /// cells.
    pub(crate) fn reference_to_bind(&self) -> Result<ReferenceType, ExcelError> {
        match self.reference_for_eval()? {
            ReferenceType::NamedRange(name) => self
                .interp
                .context
                .named_range_reference_definition(&name)
                .ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Ref)
                        .with_message(format!("{name} is not a range-valued name"))
                }),
            other => Ok(other),
        }
    }

    pub fn inline_array_literal(&self) -> Result<Option<Vec<Vec<LiteralValue>>>, ExcelError> {
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Literal(LiteralValue::Array(arr)) => Ok(Some(arr.clone())),
                _ => Ok(None),
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;
                match node {
                    crate::engine::arena::AstNodeData::Literal(vref) => {
                        match data_store.retrieve_value(*vref) {
                            LiteralValue::Array(arr) => Ok(Some(arr)),
                            _ => Ok(None),
                        }
                    }
                    _ => {
                        // preserve existing behavior: only a literal array (not a computed array)
                        // is treated as "inline array literal".
                        let _ = sheet_registry;
                        Ok(None)
                    }
                }
            }
        }
    }

    fn reference_for_eval(&self) -> Result<ReferenceType, ExcelError> {
        if let Some(call) = self.call_of_cells() {
            return self
                .interp
                .reference_of_call(call.function.as_ref(), &call.args);
        }
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { reference, .. } => {
                    self.interp.reference_for_current_offset(reference)
                }
                ASTNodeType::Function { .. }
                | ASTNodeType::BinaryOp { .. }
                | ASTNodeType::UnaryOp { .. } => self.interp.evaluate_ast_as_reference(node),
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Expected a reference (by-ref argument)")),
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;
                match node {
                    crate::engine::arena::AstNodeData::Reference { ref_type, .. } => {
                        let reference = data_store
                            .reconstruct_reference_type_for_eval(ref_type, sheet_registry);
                        self.interp.reference_for_current_offset(&reference)
                    }
                    crate::engine::arena::AstNodeData::Function { .. }
                    | crate::engine::arena::AstNodeData::BinaryOp { .. }
                    | crate::engine::arena::AstNodeData::UnaryOp { .. } => self
                        .interp
                        .evaluate_arena_ast_as_reference(*id, data_store, sheet_registry),
                    _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                        .with_message("Expected a reference (by-ref argument)")),
                }
            }
        }
    }

    pub fn range(&self) -> Result<Box<dyn Range>, ExcelError> {
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { reference, .. } => {
                    // Prefer RangeView since it has explicit current-sheet context.
                    let reference = self.interp.reference_for_current_offset(reference)?;
                    let view = self
                        .interp
                        .context
                        .resolve_range_view(&reference, self.interp.current_sheet())?;
                    Ok(Box::new(InMemoryRange::new(view.owned_rows()?)))
                }
                ASTNodeType::Function { .. } | ASTNodeType::BinaryOp { .. } => {
                    let reference = self.reference_for_eval()?;
                    let view = self
                        .interp
                        .context
                        .resolve_range_view(&reference, self.interp.current_sheet())?;
                    Ok(Box::new(InMemoryRange::new(view.owned_rows()?)))
                }
                ASTNodeType::Array(rows) => {
                    let mut materialized = Vec::new();
                    for row in rows {
                        let mut materialized_row = Vec::new();
                        for cell in row {
                            materialized_row.push(self.interp.evaluate_ast(cell)?.into_literal());
                        }
                        materialized.push(materialized_row);
                    }
                    Ok(Box::new(InMemoryRange::new(materialized)))
                }
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message(format!("Expected a range, got {:?}", node.node_type))),
            },
            ArgumentExpr::Arena { id, data_store, .. } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;

                match node {
                    crate::engine::arena::AstNodeData::Reference { .. }
                    | crate::engine::arena::AstNodeData::Function { .. }
                    | crate::engine::arena::AstNodeData::BinaryOp { .. } => {
                        let reference = self.reference_for_eval()?;
                        let view = self
                            .interp
                            .context
                            .resolve_range_view(&reference, self.interp.current_sheet())?;
                        Ok(Box::new(InMemoryRange::new(view.owned_rows()?)))
                    }
                    crate::engine::arena::AstNodeData::Array { .. } => {
                        let (rows, cols, elements) =
                            data_store.get_array_elems(*id).ok_or_else(|| {
                                ExcelError::new(ExcelErrorKind::Value).with_message("Invalid array")
                            })?;
                        let rows_usize = rows as usize;
                        let cols_usize = cols as usize;
                        let mut materialized: Vec<Vec<LiteralValue>> =
                            Vec::with_capacity(rows_usize);
                        for r in 0..rows_usize {
                            let mut row = Vec::with_capacity(cols_usize);
                            for c in 0..cols_usize {
                                let idx = r * cols_usize + c;
                                let elem_id = elements.get(idx).copied().ok_or_else(|| {
                                    ExcelError::new(ExcelErrorKind::Value)
                                        .with_message("Invalid array")
                                })?;
                                let v = self.interp.evaluate_arena_ast(
                                    elem_id,
                                    data_store,
                                    self.sheet_registry(),
                                )?;
                                row.push(v.into_literal());
                            }
                            materialized.push(row);
                        }
                        Ok(Box::new(InMemoryRange::new(materialized)))
                    }
                    _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                        .with_message("Argument cannot be interpreted as a range.")),
                }
            }
        }
    }

    fn sheet_registry(&self) -> &crate::engine::sheet_registry::SheetRegistry {
        match &self.expr {
            ArgumentExpr::Ast(_) => {
                // Not needed; used only in arena flows.
                unreachable!("sheet_registry only used for arena ArgumentHandle")
            }
            ArgumentExpr::Arena { sheet_registry, .. } => sheet_registry,
        }
    }

    /// Whether this is a plain reference while reads are being recorded: nothing should read it
    /// before the function that takes what it needs from it.
    pub(crate) fn awaits_its_reader(&self) -> bool {
        self.interp.context.records_reads() && self.is_plain_reference()
    }

    /// Whether this argument is written as a reference or a name.
    pub(crate) fn is_plain_reference(&self) -> bool {
        match &self.expr {
            ArgumentExpr::Ast(node) => matches!(node.node_type, ASTNodeType::Reference { .. }),
            ArgumentExpr::Arena { id, data_store, .. } => matches!(
                data_store.get_node(*id),
                Some(crate::engine::arena::AstNodeData::Reference { .. })
            ),
        }
    }

    /// [`Self::range_view`] for a range only some of whose cells the function reads: while reads
    /// are recorded, a plain reference is resolved without counting as read, and the function
    /// reports what it takes with `record_read`. Anything else is read as a whole.
    pub fn range_view_unread(&self) -> Result<RangeView<'b>, ExcelError> {
        if !self.awaits_its_reader()
            || self.local_binding_value().is_some()
            || self.names_several_areas()
        {
            return self.range_view();
        }
        let reference = self.reference_for_eval()?;
        if let Some(view) = self.local_range_view(&reference)? {
            return Ok(view);
        }
        self.interp
            .context
            .resolve_range_view_unread(&reference, self.interp.current_sheet())
            .map(|v| v.with_cancel_token(self.interp.context.cancellation_token()))
    }

    /// Resolve as a RangeView (Phase 2 API). Only supports reference arguments.
    pub fn range_view(&self) -> Result<RangeView<'b>, ExcelError> {
        // A `LET`/`LAMBDA` local bound to an array or range (`LET(a,F1:F3,SUM(a))`) is a
        // NamedRange node with no workbook reference behind it: expose the bound value as an
        // owned view instead of failing reference resolution.
        if let Some(binding) = self.local_binding_value()
            && !matches!(binding, crate::interpreter::LocalBinding::Reference(_))
        {
            return self.value_as_range_view();
        }
        if self.names_several_areas() {
            return self.value_as_range_view();
        }
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { reference, .. } => {
                    let reference = self.interp.reference_for_current_offset(reference)?;
                    if let Some(view) = self.local_range_view(&reference)? {
                        return Ok(view);
                    }
                    self.interp
                        .context
                        .resolve_range_view(&reference, self.interp.current_sheet())
                        .map(|v| v.with_cancel_token(self.interp.context.cancellation_token()))
                }
                // Treat array literals (LiteralValue::Array) as ranges for RangeView APIs
                ASTNodeType::Literal(formualizer_common::LiteralValue::Array(arr)) => Ok(
                    RangeView::from_owned_rows(arr.clone(), self.interp.context.date_system())
                        .with_cancel_token(self.interp.context.cancellation_token()),
                ),
                ASTNodeType::Array(rows) => {
                    let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(rows.len());
                    for r in rows {
                        let mut row_vals = Vec::with_capacity(r.len());
                        for cell in r {
                            row_vals.push(self.interp.evaluate_ast(cell)?.into_literal());
                        }
                        out.push(row_vals);
                    }
                    Ok(
                        RangeView::from_owned_rows(out, self.interp.context.date_system())
                            .with_cancel_token(self.interp.context.cancellation_token()),
                    )
                }
                ASTNodeType::Function { .. }
                | ASTNodeType::BinaryOp { .. }
                | ASTNodeType::UnaryOp { .. } => {
                    match self.reference_for_eval() {
                        Ok(reference) => self
                            .interp
                            .context
                            .resolve_range_view(&reference, self.interp.current_sheet())
                            .map(|v| v.with_cancel_token(self.interp.context.cancellation_token())),
                        // Not a reference-producing expression (e.g. `B1:B4>0`, `FILTER(...)`,
                        // `--(A1:A3>1)`): materialize its value as an owned view instead of
                        // failing with #REF!.
                        Err(_) => self.value_as_range_view(),
                    }
                }
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Argument cannot be interpreted as a range.")),
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;

                match node {
                    crate::engine::arena::AstNodeData::Reference { .. } => {
                        let reference = self.reference_for_eval()?;
                        if let Some(view) = self.local_range_view(&reference)? {
                            return Ok(view);
                        }
                        self.interp
                            .context
                            .resolve_range_view(&reference, self.interp.current_sheet())
                            .map(|v| v.with_cancel_token(self.interp.context.cancellation_token()))
                    }
                    crate::engine::arena::AstNodeData::Function { .. }
                    | crate::engine::arena::AstNodeData::BinaryOp { .. }
                    | crate::engine::arena::AstNodeData::UnaryOp { .. } => {
                        match self.reference_for_eval() {
                            Ok(reference) => self
                                .interp
                                .context
                                .resolve_range_view(&reference, self.interp.current_sheet())
                                .map(|v| {
                                    v.with_cancel_token(self.interp.context.cancellation_token())
                                }),
                            Err(_) => self.value_as_range_view(),
                        }
                    }
                    crate::engine::arena::AstNodeData::Literal(vref) => {
                        match data_store.retrieve_value(*vref) {
                            LiteralValue::Array(arr) => Ok(RangeView::from_owned_rows(
                                arr,
                                self.interp.context.date_system(),
                            )
                            .with_cancel_token(self.interp.context.cancellation_token())),
                            _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                                .with_message("Argument cannot be interpreted as a range.")),
                        }
                    }
                    crate::engine::arena::AstNodeData::Array { .. } => {
                        let (rows, cols, elements) =
                            data_store.get_array_elems(*id).ok_or_else(|| {
                                ExcelError::new(ExcelErrorKind::Value).with_message("Invalid array")
                            })?;

                        let rows_usize = rows as usize;
                        let cols_usize = cols as usize;
                        let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(rows_usize);
                        for r in 0..rows_usize {
                            let mut row = Vec::with_capacity(cols_usize);
                            for c in 0..cols_usize {
                                let idx = r * cols_usize + c;
                                let elem_id = elements.get(idx).copied().ok_or_else(|| {
                                    ExcelError::new(ExcelErrorKind::Value)
                                        .with_message("Invalid array")
                                })?;
                                let v = self.interp.evaluate_arena_ast(
                                    elem_id,
                                    data_store,
                                    sheet_registry,
                                )?;
                                row.push(v.into_literal());
                            }
                            out.push(row);
                        }
                        Ok(
                            RangeView::from_owned_rows(out, self.interp.context.date_system())
                                .with_cancel_token(self.interp.context.cancellation_token()),
                        )
                    }
                }
            }
        }
    }

    /// The local (`LET`/`LAMBDA`) binding this argument names, if it is a bare local name.
    fn local_binding_value(&self) -> Option<crate::interpreter::LocalBinding> {
        let name = match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference {
                    reference: ReferenceType::NamedRange(name),
                    ..
                } => name.clone(),
                _ => return None,
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => match data_store.get_node(*id)? {
                crate::engine::arena::AstNodeData::Reference { ref_type, .. } => {
                    match data_store.reconstruct_reference_type_for_eval(ref_type, sheet_registry) {
                        ReferenceType::NamedRange(name) => name,
                        _ => return None,
                    }
                }
                _ => return None,
            },
        };
        self.interp.resolve_local_name(&name)
    }

    /// A `LET` / `LAMBDA` local bound to an array (`LET(a,F1:F3,SUM(a))`,
    /// `BYROW(rng,LAMBDA(r,SUM(r)))`) is not a workbook name: expose the bound
    /// value as an owned view instead of asking the workbook to resolve it.
    fn local_range_view(
        &self,
        reference: &ReferenceType,
    ) -> Result<Option<RangeView<'b>>, ExcelError> {
        let Some(local) = self.interp.resolve_local_reference(reference) else {
            return Ok(None);
        };
        let ds = self.interp.context.date_system();
        let token = self.interp.context.cancellation_token();
        Ok(Some(match local {
            crate::traits::CalcValue::Range(rv) => rv,
            crate::traits::CalcValue::Scalar(LiteralValue::Array(rows)) => {
                RangeView::from_owned_rows(rows, ds).with_cancel_token(token)
            }
            crate::traits::CalcValue::Scalar(LiteralValue::Error(e)) => return Err(e),
            crate::traits::CalcValue::Scalar(v) => {
                RangeView::from_owned_rows(vec![vec![v]], ds).with_cancel_token(token)
            }
            crate::traits::CalcValue::Callable(_) => {
                return Err(ExcelError::new(ExcelErrorKind::Calc)
                    .with_message("LAMBDA value must be invoked"));
            }
        }))
    }

    /// Invoke a `LAMBDA` value from inside a function body (`MAP`, `REDUCE`,
    /// immediate calls): the closure needs the interpreter this argument was
    /// created under so its captured environment and cell context line up.
    pub fn invoke_callable(
        &self,
        callable: &Arc<dyn CustomCallable>,
        args: &[LiteralValue],
    ) -> Result<crate::traits::CalcValue<'b>, ExcelError> {
        callable.invoke(&self.interp, args)
    }

    /// This argument as a function over a list of values takes it: the cells of a reference or the
    /// items of an array, whose text and logicals such a function passes over, or one value of the formula's
    /// own — typed (`SUM("5",1)`) or worked out (`SUM(1=1,1)`, `SUM(A1&"",1)`, `SUM(IFERROR(A1,""),1)`)
    /// — which it reads as a number, or is `#VALUE!` where it is none. A function that answers with
    /// a reference (`INDEX(A1:A9,3)`, `IF(x,A1)`) hands on the cells it names.
    pub(crate) fn list_argument(&self) -> Result<ListArgument<'b>, ExcelError> {
        let bound_to_a_value = self
            .local_binding_value()
            .is_some_and(|local| !matches!(local, crate::interpreter::LocalBinding::Reference(_)));
        if !bound_to_a_value {
            match self.ast_kind()? {
                ArgumentKind::Cells => {
                    // A defined name can stand for a value, which no view shows.
                    if let Ok(view) = self.range_view() {
                        return Ok(ListArgument::Cells(view));
                    }
                }
                ArgumentKind::Computed => {
                    if let Ok(reference) = self.reference_for_eval() {
                        return self
                            .interp
                            .context
                            .resolve_range_view(&reference, self.interp.current_sheet())
                            .map(|v| v.with_cancel_token(self.interp.context.cancellation_token()))
                            .map(ListArgument::Cells);
                    }
                }
                ArgumentKind::Array => return self.range_view().map(ListArgument::Array),
                ArgumentKind::Value => {}
            }
        }
        match self.value()? {
            crate::traits::CalcValue::Range(view) => Ok(ListArgument::Cells(view)),
            crate::traits::CalcValue::Scalar(LiteralValue::Array(_)) => {
                let view = self.value_as_range_view()?;
                Ok(if self.is_union() {
                    ListArgument::Cells(view)
                } else {
                    ListArgument::Array(view)
                })
            }
            crate::traits::CalcValue::Scalar(LiteralValue::Error(e)) => Err(e),
            crate::traits::CalcValue::Scalar(v) => {
                if literal_differs_in_a_cell(&v)
                    && !bound_to_a_value
                    && matches!(self.ast_kind()?, ArgumentKind::Computed)
                    && let Ok(reference) = self.as_range_end()
                    // A defined name that stands for a value has no cells to show.
                    && let Ok(view) = self
                        .interp
                        .context
                        .resolve_range_view(&reference, self.interp.current_sheet())
                {
                    return Ok(ListArgument::Cells(
                        view.with_cancel_token(self.interp.context.cancellation_token()),
                    ));
                }
                Ok(ListArgument::Value(v))
            }
            crate::traits::CalcValue::Callable(_) => {
                Err(ExcelError::new(ExcelErrorKind::Calc)
                    .with_message("LAMBDA value must be invoked"))
            }
        }
    }

    /// Whether this argument is several areas in one (`(A1:A3,C1)`).
    fn is_union(&self) -> bool {
        use crate::engine::arena::AstNodeData;
        match &self.expr {
            ArgumentExpr::Ast(node) => ast_is_several_areas(node),
            ArgumentExpr::Arena { id, data_store, .. } => matches!(
                data_store.get_node(*id),
                Some(AstNodeData::BinaryOp { op_id, .. })
                    if data_store.resolve_ast_string(*op_id) == ","
            ),
        }
    }

    /// Whether this argument is a reference to several areas, written out or by a defined name.
    pub(crate) fn is_several_areas(&self) -> bool {
        self.is_union() || self.names_several_areas()
    }

    /// Whether this argument is a defined name that stands for several areas.
    fn names_several_areas(&self) -> bool {
        let areas = match &self.expr {
            ArgumentExpr::Ast(node) => self.interp.areas_of_named(node),
            ArgumentExpr::Arena { id, data_store, .. } => {
                self.interp.areas_of_arena_named(*id, data_store)
            }
        };
        areas.is_some()
    }

    fn ast_kind(&self) -> Result<ArgumentKind, ExcelError> {
        use crate::engine::arena::AstNodeData;
        Ok(match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { .. } => ArgumentKind::Cells,
                ASTNodeType::Array(_) | ASTNodeType::Literal(LiteralValue::Array(_)) => {
                    ArgumentKind::Array
                }
                ASTNodeType::Function { .. }
                | ASTNodeType::BinaryOp { .. }
                | ASTNodeType::UnaryOp { .. } => ArgumentKind::Computed,
                _ => ArgumentKind::Value,
            },
            ArgumentExpr::Arena { id, data_store, .. } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;
                match node {
                    AstNodeData::Reference { .. } => ArgumentKind::Cells,
                    AstNodeData::Array { .. } => ArgumentKind::Array,
                    AstNodeData::Function { .. }
                    | AstNodeData::BinaryOp { .. }
                    | AstNodeData::UnaryOp { .. } => ArgumentKind::Computed,
                    AstNodeData::Literal(vref) => match data_store.retrieve_value(*vref) {
                        LiteralValue::Array(_) => ArgumentKind::Array,
                        _ => ArgumentKind::Value,
                    },
                }
            }
        })
    }

    /// Evaluate this argument and expose the result as a `RangeView`: computed arrays (`B1:B4>0`,
    /// `FILTER(...)`) become owned views and scalars become 1×1 views. Scalar errors propagate.
    fn value_as_range_view(&self) -> Result<RangeView<'b>, ExcelError> {
        let ds = self.interp.context.date_system();
        let token = self.interp.context.cancellation_token();
        Ok(match self.value()? {
            crate::traits::CalcValue::Range(rv) => rv,
            crate::traits::CalcValue::Scalar(LiteralValue::Array(rows)) => {
                RangeView::from_owned_rows(rows, ds).with_cancel_token(token)
            }
            crate::traits::CalcValue::Scalar(LiteralValue::Error(e)) => return Err(e),
            crate::traits::CalcValue::Scalar(v) => {
                RangeView::from_owned_rows(vec![vec![v]], ds).with_cancel_token(token)
            }
            crate::traits::CalcValue::Callable(_) => {
                return Err(ExcelError::new(ExcelErrorKind::Calc)
                    .with_message("LAMBDA value must be invoked"));
            }
        })
    }

    pub fn value_or_range(&self) -> Result<EvaluatedArg<'_>, ExcelError> {
        self.range().map(EvaluatedArg::Range).or_else(|_| {
            self.value()
                .map(|cv| EvaluatedArg::LiteralValue(Cow::Owned(cv.into_literal())))
        })
    }

    /// Lazily iterate values for this argument in row-major expansion order.
    /// - Reference: its cells but the blank ones, which every caller passes over (row-major)
    /// - Array literal: evaluate each element lazily per cell
    /// - Scalar/other expressions: a single value
    pub fn lazy_values_owned(
        &self,
    ) -> Result<Box<dyn Iterator<Item = LiteralValue> + '_>, ExcelError> {
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { .. } => {
                    let view = self.range_view()?;
                    let mut values: Vec<LiteralValue> = Vec::new();
                    view.for_each_filled_cell(&mut |v| {
                        values.push(v.clone());
                        Ok(())
                    })?;
                    Ok(Box::new(values.into_iter()))
                }
                ASTNodeType::Array(rows) => {
                    struct ArrayEvalIter<'a, 'b> {
                        rows: &'a [Vec<ASTNode>],
                        r: usize,
                        c: usize,
                        interp: &'a Interpreter<'b>,
                    }
                    impl<'a, 'b> Iterator for ArrayEvalIter<'a, 'b> {
                        type Item = LiteralValue;
                        fn next(&mut self) -> Option<Self::Item> {
                            if self.rows.is_empty() {
                                return None;
                            }
                            let rows = self.rows;
                            let mut r = self.r;
                            let mut c = self.c;
                            if r >= rows.len() {
                                return None;
                            }
                            let node = &rows[r][c];
                            // advance indices
                            c += 1;
                            if c >= rows[r].len() {
                                r += 1;
                                c = 0;
                            }
                            self.r = r;
                            self.c = c;
                            match self.interp.evaluate_ast(node) {
                                Ok(cv) => Some(cv.into_literal()),
                                Err(e) => Some(LiteralValue::Error(e)),
                            }
                        }
                    }
                    let it = ArrayEvalIter {
                        rows,
                        r: 0,
                        c: 0,
                        interp: &self.interp,
                    };
                    Ok(Box::new(it))
                }
                _ => {
                    // Single value expression
                    let v = self.value()?.into_literal();
                    Ok(Box::new(std::iter::once(v)))
                }
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;

                match node {
                    crate::engine::arena::AstNodeData::Reference { .. } => {
                        let view = self.range_view()?;
                        let mut values: Vec<LiteralValue> = Vec::new();
                        view.for_each_filled_cell(&mut |v| {
                            values.push(v.clone());
                            Ok(())
                        })?;
                        Ok(Box::new(values.into_iter()))
                    }
                    crate::engine::arena::AstNodeData::Array { .. } => {
                        let (rows, cols, elements) =
                            data_store.get_array_elems(*id).ok_or_else(|| {
                                ExcelError::new(ExcelErrorKind::Value).with_message("Invalid array")
                            })?;

                        struct ArenaArrayEvalIter<'a, 'b> {
                            elements: &'a [crate::engine::arena::AstNodeId],
                            idx: usize,
                            interp: &'a Interpreter<'b>,
                            data_store: &'a crate::engine::arena::DataStore,
                            sheet_registry: &'a crate::engine::sheet_registry::SheetRegistry,
                        }

                        impl<'a, 'b> Iterator for ArenaArrayEvalIter<'a, 'b> {
                            type Item = LiteralValue;

                            fn next(&mut self) -> Option<Self::Item> {
                                let id = self.elements.get(self.idx).copied()?;
                                self.idx += 1;
                                match self.interp.evaluate_arena_ast(
                                    id,
                                    self.data_store,
                                    self.sheet_registry,
                                ) {
                                    Ok(cv) => Some(cv.into_literal()),
                                    Err(e) => Some(LiteralValue::Error(e)),
                                }
                            }
                        }

                        let _ = (rows, cols);
                        let it = ArenaArrayEvalIter {
                            elements,
                            idx: 0,
                            interp: &self.interp,
                            data_store,
                            sheet_registry,
                        };
                        Ok(Box::new(it))
                    }
                    _ => {
                        let v = self.value()?.into_literal();
                        Ok(Box::new(std::iter::once(v)))
                    }
                }
            }
        }
    }

    /// True when this argument slot was skipped in the source (`INDEX(rng,,2)`): the parser
    /// represents each skipped slot as a bare `Empty` literal (distinct from a typed `""`, which
    /// Excel treats as text — `SUM(x,)` sums, `SUM(x,"")` is #VALUE!). Functions treat a skipped
    /// slot as an omitted argument and apply Excel's default for that slot.
    pub fn is_skipped(&self) -> bool {
        matches!(
            &self.ast().node_type,
            ASTNodeType::Literal(LiteralValue::Empty)
        )
    }

    pub fn ast(&self) -> &ASTNode {
        match &self.expr {
            ArgumentExpr::Ast(node) => node,
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => self.cached_ast.get_or_init(|| {
                data_store
                    .retrieve_ast(*id, sheet_registry)
                    .unwrap_or_else(|| ASTNode {
                        node_type: ASTNodeType::Literal(LiteralValue::Error(
                            ExcelError::new(ExcelErrorKind::Value)
                                .with_message("Missing formula AST"),
                        )),
                        source_token: None,
                        contains_volatile: false,
                    })
            }),
        }
    }

    /// Returns the raw reference from the AST when this argument is a reference.
    /// This does not evaluate the reference or materialize values.
    pub fn as_reference(&self) -> Result<&ReferenceType, ExcelError> {
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { reference, .. } => {
                    match self.interp.local_reference_binding(reference) {
                        Some(Ok(local)) => Ok(self.cached_ref.get_or_init(|| local)),
                        Some(Err(e)) => Err(e),
                        None => Ok(reference),
                    }
                }
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Expected a reference (by-ref argument)")),
            },
            ArgumentExpr::Arena { .. } => {
                let reference = self.reference_for_eval()?;
                Ok(self.cached_ref.get_or_init(|| reference))
            }
        }
    }

    /// This argument as one end of a range, for a function that hands its own argument on as
    /// one (`A1:IF(x,B1,B2)`).
    pub(crate) fn as_range_end(&self) -> Result<ReferenceType, ExcelError> {
        if let Some(call) = self.call_of_cells() {
            return self
                .interp
                .range_end_of_call(call.function.as_ref(), &call.args);
        }
        match &self.expr {
            ArgumentExpr::Ast(node) => self.interp.range_end_of_ast(node),
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => self
                .interp
                .range_end_of_arena_ast(*id, data_store, sheet_registry),
        }
    }

    /// The cells this argument names, whether it is a reference, a function that answers with one
    /// (`INDEX(A1:A9,3)`) or a function that hands one of its own arguments on (`IF(x,A1:A9)`,
    /// `XLOOKUP(x,A1:A9,B1:B9)`): for `ROW`, `CELL`, `ISFORMULA` and the others that ask where a
    /// cell stands rather than what it holds.
    pub fn as_named_cells(&self) -> Result<ReferenceType, ExcelError> {
        self.as_reference_or_eval()
            .or_else(|e| self.as_range_end().map_err(|_| e))
    }

    /// Returns a `ReferenceType` if this argument is a reference or a function that
    /// can yield a reference via `eval_reference`. Materializes no values.
    pub fn as_reference_or_eval(&self) -> Result<ReferenceType, ExcelError> {
        if let Some(call) = self.call_of_cells() {
            return self
                .interp
                .reference_of_call(call.function.as_ref(), &call.args);
        }
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { reference, .. } => {
                    self.interp.reference_for_current_offset(reference)
                }
                ASTNodeType::Function { .. }
                | ASTNodeType::BinaryOp { .. }
                | ASTNodeType::UnaryOp { .. } => self.interp.evaluate_ast_as_reference(node),
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Argument is not a reference")),
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;

                match node {
                    crate::engine::arena::AstNodeData::Reference { .. } => {
                        self.reference_for_eval()
                    }
                    crate::engine::arena::AstNodeData::Function { .. }
                    | crate::engine::arena::AstNodeData::BinaryOp { .. }
                    | crate::engine::arena::AstNodeData::UnaryOp { .. } => self
                        .interp
                        .evaluate_arena_ast_as_reference(*id, data_store, sheet_registry),
                    _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                        .with_message("Argument is not a reference")),
                }
            }
        }
    }

    /// The reference areas of this argument: one per operand of a parenthesised union
    /// (`(A1:A5,C1:C5)` → two), otherwise the single reference of
    /// [`Self::as_reference_or_eval`]. Materializes no values.
    pub fn as_reference_areas(&self) -> Result<Vec<ReferenceType>, ExcelError> {
        match &self.expr {
            ArgumentExpr::Ast(node) => match &node.node_type {
                ASTNodeType::Reference { .. }
                | ASTNodeType::Function { .. }
                | ASTNodeType::BinaryOp { .. }
                | ASTNodeType::UnaryOp { .. } => self.interp.evaluate_ast_as_reference_areas(node),
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Argument is not a reference")),
            },
            ArgumentExpr::Arena {
                id,
                data_store,
                sheet_registry,
            } => {
                let node = data_store.get_node(*id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
                })?;
                match node {
                    crate::engine::arena::AstNodeData::Reference { .. }
                    | crate::engine::arena::AstNodeData::Function { .. }
                    | crate::engine::arena::AstNodeData::BinaryOp { .. }
                    | crate::engine::arena::AstNodeData::UnaryOp { .. } => self
                        .interp
                        .evaluate_arena_ast_as_reference_areas(*id, data_store, sheet_registry),
                    _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                        .with_message("Argument is not a reference")),
                }
            }
        }
    }

    /* tiny validator helper for macro */
    pub fn matches_kind(&self, k: formualizer_common::ArgKind) -> Result<bool, ExcelError> {
        Ok(match k {
            formualizer_common::ArgKind::Any => true,
            formualizer_common::ArgKind::Range => self.range().is_ok(),
            formualizer_common::ArgKind::Number => matches!(
                self.value()?.into_literal(),
                LiteralValue::Number(_) | LiteralValue::Int(_)
            ),
            formualizer_common::ArgKind::Text => {
                matches!(self.value()?.into_literal(), LiteralValue::Text(_))
            }
            formualizer_common::ArgKind::Logical => {
                matches!(self.value()?.into_literal(), LiteralValue::Boolean(_))
            }
        })
    }
}

/* simple Vec-backed range */
#[derive(Debug, Clone)]
pub struct InMemoryRange {
    data: Vec<Vec<LiteralValue>>,
}
impl InMemoryRange {
    pub fn new(d: Vec<Vec<LiteralValue>>) -> Self {
        Self { data: d }
    }
}
impl Range for InMemoryRange {
    fn get(&self, r: usize, c: usize) -> Result<LiteralValue, ExcelError> {
        Ok(self
            .data
            .get(r)
            .and_then(|row| row.get(c))
            .cloned()
            .unwrap_or(LiteralValue::Empty))
    }
    fn dimensions(&self) -> (usize, usize) {
        (self.data.len(), self.data.first().map_or(0, |r| r.len()))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/* ───────────────────────── Table abstraction ───────────────────────── */

pub trait Table: Debug + Send + Sync {
    fn get_cell(&self, row: usize, column: &str) -> Result<LiteralValue, ExcelError>;
    fn get_column(&self, column: &str) -> Result<Box<dyn Range>, ExcelError>;
    /// Ordered list of column names
    fn columns(&self) -> Vec<String> {
        vec![]
    }
    /// Number of data rows (excluding headers/totals)
    fn data_height(&self) -> usize {
        0
    }
    /// Whether the table has a header row
    fn has_headers(&self) -> bool {
        false
    }
    /// Whether the table has a totals row
    fn has_totals(&self) -> bool {
        false
    }
    /// Headers row as a 1xW range
    fn headers_row(&self) -> Option<Box<dyn Range>> {
        None
    }
    /// Totals row as a 1xW range, if present
    fn totals_row(&self) -> Option<Box<dyn Range>> {
        None
    }
    /// Entire data body as HxW range
    fn data_body(&self) -> Option<Box<dyn Range>> {
        None
    }
    fn clone_box(&self) -> Box<dyn Table>;
}
impl Table for Box<dyn Table> {
    fn get_cell(&self, r: usize, c: &str) -> Result<LiteralValue, ExcelError> {
        (**self).get_cell(r, c)
    }
    fn get_column(&self, c: &str) -> Result<Box<dyn Range>, ExcelError> {
        (**self).get_column(c)
    }
    fn columns(&self) -> Vec<String> {
        (**self).columns()
    }
    fn data_height(&self) -> usize {
        (**self).data_height()
    }
    fn has_headers(&self) -> bool {
        (**self).has_headers()
    }
    fn has_totals(&self) -> bool {
        (**self).has_totals()
    }
    fn headers_row(&self) -> Option<Box<dyn Range>> {
        (**self).headers_row()
    }
    fn totals_row(&self) -> Option<Box<dyn Range>> {
        (**self).totals_row()
    }
    fn data_body(&self) -> Option<Box<dyn Range>> {
        (**self).data_body()
    }
    fn clone_box(&self) -> Box<dyn Table> {
        (**self).clone_box()
    }
}

/* ─────────────────────── Resolver super-trait ─────────────────────── */

pub trait ReferenceResolver: Send + Sync {
    fn resolve_cell_reference(
        &self,
        sheet: Option<&str>,
        row: u32,
        col: u32,
    ) -> Result<LiteralValue, ExcelError>;
}
pub trait RangeResolver: Send + Sync {
    fn resolve_range_reference(
        &self,
        sheet: Option<&str>,
        sr: Option<u32>,
        sc: Option<u32>,
        er: Option<u32>,
        ec: Option<u32>,
    ) -> Result<Box<dyn Range>, ExcelError>;
}
pub trait NamedRangeResolver: Send + Sync {
    fn resolve_named_range_reference(
        &self,
        name: &str,
    ) -> Result<Vec<Vec<LiteralValue>>, ExcelError>;

    /// The name's CONCRETE reference when it is defined as a plain cell/range — `None` for
    /// literal/formula-defined names, or for resolvers that don't track definitions. Lets
    /// by-reference functions (INDEX, OFFSET) resolve a NAMED base argument to real bounds
    /// instead of erroring `#REF!`; callers fall back to the values path on `None`.
    fn named_range_reference_definition(&self, _name: &str) -> Option<ReferenceType> {
        None
    }

    /// The reference a name stands for as a formula on `current_sheet` reads it (the sheet's own
    /// name before the workbook's): its cell or range, or the range or table column its formula
    /// is. `None` for a name that is a value, and for resolvers that do not track definitions.
    fn named_reference(&self, _name: &str, _current_sheet: &str) -> Option<ReferenceType> {
        None
    }

    /// True when the name exists and is a named CONSTANT (`MyRate = 0.1`, `Label = "x"`) rather
    /// than anything reference-shaped. `INDIRECT` of such a name is `#REF!` in Excel.
    fn named_range_is_constant(&self, _name: &str) -> bool {
        false
    }

    /// The `LAMBDA(...)` expression a defined name is bound to (`Dbl := =LAMBDA(x,x*2)`), resolved
    /// from `current_sheet` so a sheet-scoped name shadows a workbook one — `None` for every other
    /// kind of name. Excel treats such a name as a function (`=Dbl(21)`) and as a lambda value
    /// (`=MAP(A1:A3,Dbl)`, `=LET(f,Dbl,f(3))`); the interpreter builds the closure from this AST
    /// (rowsncolumns/spreadsheet#939 G-07). Only a definition whose root is `LAMBDA` qualifies —
    /// the graph caches a name's value as a `LiteralValue`, which cannot hold a callable, so a
    /// lambda reached through `LET(...)` is not recognised.
    fn named_lambda_ast(&self, _name: &str, _current_sheet: &str) -> Option<ASTNode> {
        None
    }

    /// The expression of a defined name that stands for several areas (`Both := =A1:A3,C1:C3`),
    /// resolved from `current_sheet`; `None` for every other kind of name. An argument that is such
    /// a name reads what `(A1:A3,C1:C3)` in its place would.
    fn named_areas_ast(&self, _name: &str, _current_sheet: &str) -> Option<ASTNode> {
        None
    }
}

/// True when `ast` is several areas in one (`A1:A3,C1:C3`).
pub(crate) fn ast_is_several_areas(ast: &ASTNode) -> bool {
    matches!(&ast.node_type, ASTNodeType::BinaryOp { op, .. } if op == ",")
}

/// True when `ast` is a `LAMBDA(...)` call — the shape a lambda-valued defined name has
/// (`_xlfn.LAMBDA` as written by Excel's file format included).
pub fn ast_is_lambda_definition(ast: &ASTNode) -> bool {
    match &ast.node_type {
        ASTNodeType::Function { name, .. } => name
            .rsplit('.')
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case("LAMBDA")),
        _ => false,
    }
}
pub trait TableResolver: Send + Sync {
    fn resolve_table_reference(
        &self,
        tref: &formualizer_parse::parser::TableReference,
    ) -> Result<Box<dyn Table>, ExcelError>;
}

pub trait SourceResolver: Send + Sync {
    fn source_scalar_version(&self, _name: &str) -> Option<u64> {
        None
    }

    fn resolve_source_scalar(&self, name: &str) -> Result<LiteralValue, ExcelError> {
        Err(ExcelError::new(ExcelErrorKind::NImpl)
            .with_message(format!("Source scalar not supported: {name}")))
    }

    fn source_table_version(&self, _name: &str) -> Option<u64> {
        None
    }

    fn resolve_source_table(&self, name: &str) -> Result<Box<dyn Table>, ExcelError> {
        Err(ExcelError::new(ExcelErrorKind::NImpl)
            .with_message(format!("Source table not supported: {name}")))
    }
}

pub trait Resolver: ReferenceResolver + RangeResolver + NamedRangeResolver + TableResolver {
    fn resolve_range_like(&self, r: &ReferenceType) -> Result<Box<dyn Range>, ExcelError> {
        match r {
            ReferenceType::Range {
                sheet,
                start_row,
                start_col,
                end_row,
                end_col,
                ..
            } => self.resolve_range_reference(
                sheet.as_deref(),
                *start_row,
                *start_col,
                *end_row,
                *end_col,
            ),
            ReferenceType::External(_) => Err(ExcelError::new(ExcelErrorKind::NImpl)
                .with_message("External references are not supported by Resolver".to_string())),
            ReferenceType::Table(tref) => {
                let t = self.resolve_table_reference(tref)?;
                match &tref.specifier {
                    Some(TableSpecifier::Column(c)) => t.get_column(c),
                    Some(TableSpecifier::ColumnRange(start, end)) => {
                        // Build a rectangular range from start..=end columns in table order
                        let cols = t.columns();
                        let start_key = crate::structured::table_column_key(start);
                        let end_key = crate::structured::table_column_key(end);
                        let start_idx = cols
                            .iter()
                            .position(|n| crate::structured::table_column_key(n) == start_key);
                        let end_idx = cols
                            .iter()
                            .position(|n| crate::structured::table_column_key(n) == end_key);
                        if let (Some(mut si), Some(mut ei)) = (start_idx, end_idx) {
                            if si > ei {
                                std::mem::swap(&mut si, &mut ei);
                            }
                            // Materialize by stacking columns into a 2D array
                            let h = t.data_height();
                            let w = ei - si + 1;
                            let mut rows = vec![vec![LiteralValue::Empty; w]; h];
                            for (offset, ci) in (si..=ei).enumerate() {
                                let cname = &cols[ci];
                                let col_range = t.get_column(cname)?;
                                let (rh, _) = col_range.dimensions();
                                for (r, row) in rows.iter_mut().enumerate().take(h.min(rh)) {
                                    row[offset] = col_range.get(r, 0)?;
                                }
                            }
                            Ok(Box::new(InMemoryRange::new(rows)))
                        } else {
                            Err(ExcelError::new(ExcelErrorKind::Ref).with_message(
                                "Column range refers to unknown column(s)".to_string(),
                            ))
                        }
                    }
                    Some(TableSpecifier::SpecialItem(
                        formualizer_parse::parser::SpecialItem::Headers,
                    )) => {
                        if let Some(h) = t.headers_row() {
                            Ok(h)
                        } else {
                            Ok(Box::new(InMemoryRange::new(vec![])))
                        }
                    }
                    Some(TableSpecifier::SpecialItem(
                        formualizer_parse::parser::SpecialItem::Totals,
                    )) => {
                        if let Some(tr) = t.totals_row() {
                            Ok(tr)
                        } else {
                            Ok(Box::new(InMemoryRange::new(vec![])))
                        }
                    }
                    Some(TableSpecifier::SpecialItem(
                        formualizer_parse::parser::SpecialItem::Data,
                    )) => {
                        if let Some(body) = t.data_body() {
                            Ok(body)
                        } else {
                            Ok(Box::new(InMemoryRange::new(vec![])))
                        }
                    }
                    Some(TableSpecifier::SpecialItem(
                        formualizer_parse::parser::SpecialItem::All,
                    )) => {
                        // Equivalent to TableSpecifier::All handling
                        let mut out: Vec<Vec<LiteralValue>> = Vec::new();
                        if let Some(h) = t.headers_row() {
                            out.extend(h.iter_rows());
                        }
                        if let Some(body) = t.data_body() {
                            out.extend(body.iter_rows());
                        }
                        if let Some(tr) = t.totals_row() {
                            out.extend(tr.iter_rows());
                        }
                        Ok(Box::new(InMemoryRange::new(out)))
                    }
                    Some(TableSpecifier::SpecialItem(
                        formualizer_parse::parser::SpecialItem::ThisRow,
                    )) => Err(ExcelError::new(ExcelErrorKind::NImpl).with_message(
                        "@ (This Row) requires table-aware context; not yet supported".to_string(),
                    )),
                    Some(TableSpecifier::All) => {
                        // Concatenate headers (if any), data, totals (if any)
                        let mut out: Vec<Vec<LiteralValue>> = Vec::new();
                        if let Some(h) = t.headers_row() {
                            out.extend(h.iter_rows());
                        }
                        if let Some(body) = t.data_body() {
                            out.extend(body.iter_rows());
                        }
                        if let Some(tr) = t.totals_row() {
                            out.extend(tr.iter_rows());
                        }
                        Ok(Box::new(InMemoryRange::new(out)))
                    }
                    Some(TableSpecifier::Data) => {
                        if let Some(body) = t.data_body() {
                            Ok(body)
                        } else {
                            Ok(Box::new(InMemoryRange::new(vec![])))
                        }
                    }
                    // Defer complex combinations and row selectors for tranche 1
                    Some(TableSpecifier::Combination(_)) => Err(ExcelError::new(
                        ExcelErrorKind::NImpl,
                    )
                    .with_message("Complex structured references not yet supported".to_string())),
                    Some(TableSpecifier::Row(_)) => Err(ExcelError::new(ExcelErrorKind::NImpl)
                        .with_message("Row selectors (@/index) not yet supported".to_string())),
                    Some(TableSpecifier::Headers) | Some(TableSpecifier::Totals) => {
                        Err(ExcelError::new(ExcelErrorKind::NImpl).with_message(
                            "Legacy Headers/Totals variants not used; use SpecialItem".to_string(),
                        ))
                    }
                    // A bare table name (`Table1`) is its data body, as in Excel.
                    None => {
                        if let Some(body) = t.data_body() {
                            Ok(body)
                        } else {
                            Ok(Box::new(InMemoryRange::new(vec![])))
                        }
                    }
                }
            }
            ReferenceType::NamedRange(n) => {
                let v = self.resolve_named_range_reference(n)?;
                Ok(Box::new(InMemoryRange::new(v)))
            }
            ReferenceType::Cell {
                sheet, row, col, ..
            } => {
                let v = self.resolve_cell_reference(sheet.as_deref(), *row, *col)?;
                Ok(Box::new(InMemoryRange::new(vec![vec![v]])))
            }
            ReferenceType::Cell3D { .. } | ReferenceType::Range3D { .. } => {
                Err(ExcelError::new(ExcelErrorKind::NImpl)
                    .with_message("3D references are not yet supported".to_string()))
            }
        }
    }
}

/* ───────────────────── EvaluationContext = Resolver+Fns ───────────── */

pub trait FunctionProvider: Send + Sync {
    fn get_function(&self, ns: &str, name: &str) -> Option<Arc<dyn Function>>;

    #[doc(hidden)]
    fn get_function_for_planning(&self, _ns: &str, _name: &str) -> Option<Arc<dyn Function>> {
        None
    }

    /// Monotonic revision for runtime function resolution and semantics used by
    /// compressed planning. Providers that cannot supply one fail closed.
    #[doc(hidden)]
    fn planning_semantic_revision(&self) -> Option<u64> {
        None
    }

    #[doc(hidden)]
    fn function_capabilities(&self, ns: &str, name: &str) -> Option<crate::function::FnCaps> {
        self.get_function(ns, name).map(|function| function.caps())
    }

    fn function_semantic_identity(
        &self,
        ns: &str,
        name: &str,
        arity: usize,
    ) -> Option<crate::function_contract::FunctionSemanticIdentity> {
        crate::function_registry::resolve_semantic_identity(self, ns, name, arity)
    }
}

/// What a calculation asks the host about a cell beside its value: `CELL` asks how it looks, a
/// function that reads an object standing over cells (a PivotTable) asks for that object, and a
/// loop that does not iterate asks for what its cells showed last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellAsk {
    /// The number format code (`"0.00%"`, `"m/d/yyyy"`, `"$#,##0_);[Red]($#,##0)"`), as Excel
    /// stores it. No answer is General.
    NumberFormat,
    /// How wide its column is. No answer is Excel's own default width.
    Width,
    /// Whether it is locked. No answer is locked, as a cell is until somebody unlocks it.
    Locked,
    /// How it is aligned across. No answer is General.
    Alignment,
    /// The object that stands over it or over any other cell of the rectangle to `last`, a row and
    /// a column. No answer is none.
    Object { last: (u32, u32) },
    /// The result the host holds for its formula, from a calculation or a file. No answer is none:
    /// the formula was just entered.
    LastResult,
}

/// The host's answer to a [`CellAsk`].
#[derive(Clone, Debug)]
pub enum CellAnswer {
    NumberFormat(String),
    Width {
        /// In characters of the default font; 0 for a hidden column.
        characters: f64,
        /// Whether the column has the width a column of its sheet has by default.
        is_default: bool,
    },
    Locked(bool),
    Alignment(CellAlignment),
    /// Whatever the host and its own functions agree on.
    Object(Arc<dyn Any + Send + Sync>),
    LastResult(LiteralValue),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellAlignment {
    /// To the left, or to both sides.
    Left,
    /// In the middle of the cell, or of several.
    Center,
    Right,
    Fill,
}

pub trait EvaluationContext: Resolver + FunctionProvider + SourceResolver {
    /// Get access to the shared thread pool for parallel evaluation
    /// Returns None if parallel evaluation is disabled or unavailable
    fn thread_pool(&self) -> Option<&Arc<rayon::ThreadPool>> {
        None
    }

    /// Optional cancellation token. When Some, long-running operations should periodically abort.
    fn cancellation_token(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }

    /// Optional chunk size hint for streaming visitors.
    fn chunk_hint(&self) -> Option<usize> {
        None
    }

    /// Resolve a reference into a `RangeView` with clear bounds.
    /// Implementations should resolve un/partially bounded references using used-region.
    fn resolve_range_view<'c>(
        &'c self,
        _reference: &ReferenceType,
        _current_sheet: &str,
    ) -> Result<RangeView<'c>, ExcelError> {
        Err(ExcelError::new(ExcelErrorKind::NImpl))
    }

    /// Whether reads are being recorded, to tell a circular reference that calculation walks
    /// from one only on paper. A function that passes over cells then resolves their range with
    /// `resolve_range_view_unread` and hands `record_read` the ones it takes a value from.
    fn records_reads(&self) -> bool {
        false
    }

    /// `resolve_range_view` for a range only some of whose cells are read.
    fn resolve_range_view_unread<'c>(
        &'c self,
        reference: &ReferenceType,
        current_sheet: &str,
    ) -> Result<RangeView<'c>, ExcelError> {
        self.resolve_range_view(reference, current_sheet)
    }

    /// The cells of `view` were read.
    fn record_read(&self, _view: &RangeView<'_>) {}

    /// Geometry of a defined workbook table, if this context tracks tables.
    /// Enables the interpreter to lower structured references that need row
    /// context or combination handling (`Table[[#This Row],[Col]]`,
    /// `Table[@]`, `Table[[#Data],[Col]]`, row selectors) into concrete
    /// ranges before resolution.
    fn table_geometry(&self, _name: &str) -> Option<crate::structured::TableGeometry> {
        None
    }

    /// Resolve a single-cell reference as a scalar value.
    ///
    /// Default implementation preserves existing reference semantics by routing through
    /// `resolve_range_view` and extracting a 1x1 value.
    fn resolve_cell_reference_value(
        &self,
        sheet: Option<&str>,
        row: u32,
        col: u32,
        current_sheet: &str,
    ) -> Result<LiteralValue, ExcelError> {
        let reference = ReferenceType::Cell {
            sheet: sheet.map(str::to_string),
            row,
            col,
            row_abs: true,
            col_abs: true,
        };
        let view = self.resolve_range_view(&reference, current_sheet)?;
        Ok(view.as_1x1().unwrap_or(LiteralValue::Empty))
    }

    /// Locale provider: invariant by default
    fn locale(&self) -> crate::locale::Locale {
        crate::locale::Locale::invariant()
    }

    /// Whether the workbook is in Manual calculation mode (Excel's Formulas > Calculation
    /// Options > Manual). `INFO("recalc")` reports it.
    fn manual_calculation(&self) -> bool {
        false
    }

    /// The workbook locale (BCP-47, e.g. `de-DE`) for locale-dependent functions; `None` is the
    /// invariant en-US locale. See [`crate::engine::EvalConfig::locale_name`].
    fn locale_name(&self) -> Option<std::sync::Arc<str>> {
        None
    }

    /// Number of active sheets in the workbook, if known.
    fn workbook_sheet_count(&self) -> Option<usize> {
        None
    }

    /// The open workbook's location and host platform, if the host supplied them.
    fn workbook_identity(&self) -> Option<crate::engine::WorkbookIdentity> {
        None
    }

    /// What the host answers `ask` about a cell; `row` / `col` are 1-based. `None` where it keeps
    /// no such thing, or the cell has what a cell has by default.
    fn about_cell(&self, _sheet: &str, _row: u32, _col: u32, _ask: CellAsk) -> Option<CellAnswer> {
        None
    }

    /// Excel-style 1-based active-sheet index for a sheet name, if known.
    fn sheet_index_by_name(&self, _sheet: &str) -> Option<usize> {
        None
    }

    /// Excel-style 1-based active-sheet index for the current formula sheet, if known.
    fn current_sheet_index(&self, current_sheet: &str) -> Option<usize> {
        self.sheet_index_by_name(current_sheet)
    }

    /// Inspect reference metadata without materializing referenced values.
    fn inspect_reference(
        &self,
        _reference: &ReferenceType,
        _current_sheet: &str,
    ) -> Result<Option<ReferenceInfo>, ExcelError> {
        Ok(None)
    }

    /// Retrieve formula text for a concrete cell, if that cell stores a formula.
    fn formula_text_at_cell(&self, _cell: CellRef) -> Result<Option<String>, ExcelError> {
        Ok(None)
    }

    /// Stable sheet id for a sheet name, so a [`RangeView`] can be turned back into
    /// [`CellRef`]s (SUBTOTAL/AGGREGATE nested-aggregate exclusion). Default `None`.
    fn sheet_id_by_name(&self, _sheet: &str) -> Option<crate::reference::SheetId> {
        None
    }

    /// Clock provider for volatile date/time builtins.
    ///
    /// Default when `system-clock` feature is enabled: `SystemClock(Local)` for
    /// Excel-compatible wall-clock behaviour.
    ///
    /// Default when `system-clock` is **disabled** (portable wasm profile): a
    /// UTC epoch `FixedClock`. Implementors that need real wall-clock time should
    /// override this method and inject an appropriate `ClockProvider`.
    fn clock(&self) -> &dyn crate::timezone::ClockProvider {
        #[cfg(feature = "system-clock")]
        {
            static DEFAULT_CLOCK: std::sync::OnceLock<crate::timezone::SystemClock> =
                std::sync::OnceLock::new();
            DEFAULT_CLOCK.get_or_init(|| {
                crate::timezone::SystemClock::new(crate::timezone::TimeZoneSpec::default())
            })
        }
        #[cfg(not(feature = "system-clock"))]
        {
            static DEFAULT_CLOCK: std::sync::OnceLock<crate::timezone::FixedClock> =
                std::sync::OnceLock::new();
            DEFAULT_CLOCK.get_or_init(|| {
                crate::timezone::FixedClock::new(
                    chrono::DateTime::UNIX_EPOCH,
                    crate::timezone::TimeZoneSpec::Utc,
                )
            })
        }
    }

    /// Timezone spec for date/time functions.
    ///
    /// Default: derived from `clock()`.
    fn timezone(&self) -> &crate::timezone::TimeZoneSpec {
        self.clock().timezone()
    }

    /// Volatile granularity. Default Always for backwards compatibility.
    fn volatile_level(&self) -> VolatileLevel {
        VolatileLevel::Always
    }

    /// A stable workbook seed for RNG composition.
    fn workbook_seed(&self) -> u64 {
        0xF0F0_D0D0_AAAA_5555
    }

    /// Recalc epoch that increments on each full recalc when appropriate.
    fn recalc_epoch(&self) -> u64 {
        0
    }

    /* ─────────────── Future-proof IO/backends hooks (default no-op) ─────────────── */

    /// Optional: Return the min/max used rows for a set of columns on a sheet.
    /// When None, the backend does not provide used-region hints.
    fn used_rows_for_columns(
        &self,
        _sheet: &str,
        _start_col: u32,
        _end_col: u32,
    ) -> Option<(u32, u32)> {
        None
    }

    /// Optional: Return the min/max used columns for a set of rows on a sheet.
    /// When None, the backend does not provide used-region hints.
    fn used_cols_for_rows(
        &self,
        _sheet: &str,
        _start_row: u32,
        _end_row: u32,
    ) -> Option<(u32, u32)> {
        None
    }

    /// Optional: Physical sheet bounds (max rows, max cols) if known.
    fn sheet_bounds(&self, _sheet: &str) -> Option<(u32, u32)> {
        None
    }

    /// The rectangle the spilled-range operator `A1#` denotes for the 1-based anchor
    /// `(row, col)`: `(start_row, start_col, end_row, end_col)` of the dynamic-array spill the
    /// cell anchors. A formula cell that does not spill is its own 1×1 region. `None` when the
    /// cell holds no formula (Excel: `#REF!`), or for contexts that do not track spills.
    fn spill_range_of_anchor(
        &self,
        _sheet: &str,
        _row: u32,
        _col: u32,
    ) -> Option<(u32, u32, u32, u32)> {
        None
    }

    /// Monotonic identifier for the current data snapshot; increments on mutation.
    fn data_snapshot_id(&self) -> u64 {
        0
    }

    /// Backend capability advertisement for IO/adapters.
    fn backend_caps(&self) -> BackendCaps {
        BackendCaps::default()
    }

    // Flats removed

    /// Workbook date system selection (1900 vs 1904).
    /// Defaults to 1900 for compatibility.
    fn date_system(&self) -> crate::engine::DateSystem {
        crate::engine::DateSystem::Excel1900
    }

    /// Optional: Build or fetch an exact-match lookup index over an Arrow-backed view.
    /// Implementations should return None if not supported or unsafe.
    fn build_lookup_index(
        &self,
        _view: &RangeView<'_>,
        _axis: LookupAxis,
    ) -> Option<std::sync::Arc<LookupIndex>> {
        None
    }

    /// Optional: which cells of `line`, a view of one row or one column, a search in order looks
    /// at, found out once for every formula that searches it. `None` where it is not kept.
    fn build_searched_line(
        &self,
        _line: &RangeView<'_>,
    ) -> Option<std::sync::Arc<crate::engine::searched_line::SearchedLine>> {
        None
    }

    /// Optional: Build or fetch a cached boolean mask for a criterion over an Arrow-backed view.
    /// Implementations should return None if not supported.
    fn build_criteria_mask(
        &self,
        _view: &RangeView<'_>,
        _col_in_view: usize,
        _pred: &crate::args::CriteriaPredicate,
    ) -> Option<std::sync::Arc<arrow_array::BooleanArray>> {
        None
    }

    /// Optional: Build row-visibility mask aligned to `view` rows.
    /// Returns None if not supported by the underlying context.
    fn build_row_visibility_mask(
        &self,
        _view: &RangeView<'_>,
        _mode: VisibilityMaskMode,
    ) -> Option<std::sync::Arc<arrow_array::BooleanArray>> {
        None
    }
}

/// Minimal backend capability descriptor for planning and adapters.
#[derive(Copy, Clone, Debug, Default)]
pub struct BackendCaps {
    /// Provides lazy access (// TODO REMOVE?)
    pub streaming: bool,
    /// Can compute used-region for rows/columns
    pub used_region: bool,
    /// Supports write-back mutations via external sink
    pub write: bool,
    /// Provides table metadata/streaming beyond basic column access
    pub tables: bool,
    /// May provide asynchronous/lazy remote streams (reserved)
    pub async_stream: bool,
}

/* ───────────────────── FunctionContext (narrow) ───────────────────── */

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum VolatileLevel {
    /// Value can change at any edit; seed excludes recalc_epoch by default.
    Always,
    /// Value changes per recalculation; seed should include recalc_epoch.
    OnRecalc,
    /// Value changes per open; seed uses only workbook_seed.
    OnOpen,
}

/// Minimal context exposed to functions (no engine/graph APIs)
pub trait FunctionContext<'ctx> {
    fn locale(&self) -> crate::locale::Locale;

    /// The name's CONCRETE reference when it is defined as a plain cell/range — see
    /// [`NamedRangeResolver::named_range_reference_definition`]. Default `None` (fall back to
    /// the values path).
    fn named_range_reference_definition(&self, _name: &str) -> Option<ReferenceType> {
        None
    }
    /// See [`NamedRangeResolver::named_range_is_constant`]. Default `false`.
    fn named_range_is_constant(&self, _name: &str) -> bool {
        false
    }
    fn timezone(&self) -> &crate::timezone::TimeZoneSpec;
    fn clock(&self) -> &dyn crate::timezone::ClockProvider;
    fn thread_pool(&self) -> Option<&std::sync::Arc<rayon::ThreadPool>>;
    fn cancellation_token(&self) -> Option<Arc<std::sync::atomic::AtomicBool>>;
    fn chunk_hint(&self) -> Option<usize>;

    /// Current formula sheet name.
    fn current_sheet(&self) -> &str;

    /// Whether the workbook is in Manual calculation mode (`INFO("recalc")`).
    fn manual_calculation(&self) -> bool {
        false
    }

    /// The workbook locale (BCP-47, e.g. `de-DE`) the locale-dependent functions (`TEXT`, `VALUE`,
    /// `DATEVALUE`, `NUMBERVALUE`, `DOLLAR`, `FIXED`) follow; `None` is the invariant en-US locale.
    fn locale_name(&self) -> Option<std::sync::Arc<str>> {
        None
    }

    fn workbook_sheet_count(&self) -> Option<usize> {
        None
    }

    fn workbook_identity(&self) -> Option<crate::engine::WorkbookIdentity> {
        None
    }

    fn sheet_index_by_name(&self, _sheet: &str) -> Option<usize> {
        None
    }

    fn current_sheet_index(&self) -> Option<usize> {
        self.sheet_index_by_name(self.current_sheet())
    }

    /// What the host answers `ask` about a cell (1-based; `None` sheet = the formula's own sheet).
    /// See [`EvaluationContext::about_cell`].
    fn about_cell(
        &self,
        _sheet: Option<&str>,
        _row: u32,
        _col: u32,
        _ask: CellAsk,
    ) -> Option<CellAnswer> {
        None
    }

    fn inspect_reference(
        &self,
        _reference: &ReferenceType,
    ) -> Result<Option<ReferenceInfo>, ExcelError> {
        Ok(None)
    }

    fn formula_text_at_cell(&self, _cell: CellRef) -> Result<Option<String>, ExcelError> {
        Ok(None)
    }

    /// Stable sheet id for a sheet name (see [`EvaluationContext::sheet_id_by_name`]).
    fn sheet_id_by_name(&self, _sheet: &str) -> Option<crate::reference::SheetId> {
        None
    }

    fn volatile_level(&self) -> VolatileLevel;
    fn workbook_seed(&self) -> u64;
    fn recalc_epoch(&self) -> u64;
    fn current_cell(&self) -> Option<CellRef>;

    /// Resolve a reference into a RangeView using the underlying engine context.
    fn resolve_range_view(
        &self,
        _reference: &ReferenceType,
        _current_sheet: &str,
    ) -> Result<RangeView<'ctx>, ExcelError>;

    /// See [`EvaluationContext::records_reads`].
    fn records_reads(&self) -> bool {
        false
    }

    /// See [`EvaluationContext::resolve_range_view_unread`].
    fn resolve_range_view_unread(
        &self,
        reference: &ReferenceType,
        current_sheet: &str,
    ) -> Result<RangeView<'ctx>, ExcelError> {
        self.resolve_range_view(reference, current_sheet)
    }

    /// See [`EvaluationContext::record_read`].
    fn record_read(&self, _view: &RangeView<'_>) {}

    // Flats removed

    /// Deterministic RNG seeded for the current evaluation site and function salt.
    fn rng_for_current(&self, fn_salt: u64) -> rand::rngs::SmallRng {
        use crate::rng::{compose_seed, small_rng_from_lanes};
        let (sheet_id, row, col) = self
            .current_cell()
            .map(|c| (c.sheet_id as u32, c.coord.row(), c.coord.col()))
            .unwrap_or((0, 0, 0));
        // Include epoch only for OnRecalc
        let epoch = match self.volatile_level() {
            VolatileLevel::OnRecalc => self.recalc_epoch(),
            _ => 0,
        };
        let (l0, l1) = compose_seed(self.workbook_seed(), sheet_id, row, col, fn_salt, epoch);
        small_rng_from_lanes(l0, l1)
    }

    /// Workbook date system selection (1900 vs 1904).
    fn date_system(&self) -> crate::engine::DateSystem {
        crate::engine::DateSystem::Excel1900
    }

    /// Optional: Build or fetch an exact-match lookup index over an Arrow-backed view.
    /// Returns None if not supported by the underlying context.
    fn get_lookup_index(
        &self,
        _view: &RangeView<'_>,
        _axis: LookupAxis,
    ) -> Option<std::sync::Arc<LookupIndex>> {
        None
    }

    /// Which cells of `line`, a view of one row or one column, a search in order looks at, where
    /// the context keeps it.
    fn get_searched_line(
        &self,
        _line: &RangeView<'_>,
    ) -> Option<std::sync::Arc<crate::engine::searched_line::SearchedLine>> {
        None
    }

    /// Optional: Build or fetch a cached boolean mask for a criterion over an Arrow-backed view.
    /// Returns None if not supported by the underlying context.
    fn get_criteria_mask(
        &self,
        _view: &RangeView<'_>,
        _col_in_view: usize,
        _pred: &crate::args::CriteriaPredicate,
    ) -> Option<std::sync::Arc<arrow_array::BooleanArray>> {
        None
    }

    /// Optional: Build row-visibility mask aligned to `view` rows.
    fn get_row_visibility_mask(
        &self,
        _view: &RangeView<'_>,
        _mode: VisibilityMaskMode,
    ) -> Option<std::sync::Arc<arrow_array::BooleanArray>> {
        None
    }
}

/// Default adapter that wraps an EvaluationContext and provides the narrow FunctionContext.
pub struct DefaultFunctionContext<'a> {
    pub base: &'a dyn EvaluationContext,
    pub current: Option<CellRef>,
    pub current_sheet: &'a str,
}

impl<'a> DefaultFunctionContext<'a> {
    pub fn new(
        base: &'a dyn EvaluationContext,
        current: Option<CellRef>,
        current_sheet: &'a str,
    ) -> Self {
        Self {
            base,
            current,
            current_sheet,
        }
    }

    pub fn new_with_sheet(
        base: &'a dyn EvaluationContext,
        current: Option<CellRef>,
        current_sheet: &'a str,
    ) -> Self {
        Self::new(base, current, current_sheet)
    }
}

impl<'a> FunctionContext<'a> for DefaultFunctionContext<'a> {
    fn locale(&self) -> crate::locale::Locale {
        self.base.locale()
    }

    fn named_range_reference_definition(&self, name: &str) -> Option<ReferenceType> {
        self.base.named_range_reference_definition(name)
    }

    fn named_range_is_constant(&self, name: &str) -> bool {
        self.base.named_range_is_constant(name)
    }

    fn current_sheet(&self) -> &str {
        self.current_sheet
    }

    fn manual_calculation(&self) -> bool {
        self.base.manual_calculation()
    }

    fn locale_name(&self) -> Option<std::sync::Arc<str>> {
        self.base.locale_name()
    }

    fn workbook_sheet_count(&self) -> Option<usize> {
        self.base.workbook_sheet_count()
    }

    fn workbook_identity(&self) -> Option<crate::engine::WorkbookIdentity> {
        self.base.workbook_identity()
    }

    fn about_cell(
        &self,
        sheet: Option<&str>,
        row: u32,
        col: u32,
        ask: CellAsk,
    ) -> Option<CellAnswer> {
        self.base
            .about_cell(sheet.unwrap_or(self.current_sheet), row, col, ask)
    }

    fn sheet_index_by_name(&self, sheet: &str) -> Option<usize> {
        self.base.sheet_index_by_name(sheet)
    }

    fn current_sheet_index(&self) -> Option<usize> {
        self.base.current_sheet_index(self.current_sheet)
    }

    fn inspect_reference(
        &self,
        reference: &ReferenceType,
    ) -> Result<Option<ReferenceInfo>, ExcelError> {
        self.base.inspect_reference(reference, self.current_sheet)
    }

    fn formula_text_at_cell(&self, cell: CellRef) -> Result<Option<String>, ExcelError> {
        self.base.formula_text_at_cell(cell)
    }

    fn sheet_id_by_name(&self, sheet: &str) -> Option<crate::reference::SheetId> {
        self.base.sheet_id_by_name(sheet)
    }

    fn timezone(&self) -> &crate::timezone::TimeZoneSpec {
        self.base.timezone()
    }

    fn clock(&self) -> &dyn crate::timezone::ClockProvider {
        self.base.clock()
    }
    fn thread_pool(&self) -> Option<&std::sync::Arc<rayon::ThreadPool>> {
        self.base.thread_pool()
    }
    fn cancellation_token(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.base.cancellation_token()
    }
    fn chunk_hint(&self) -> Option<usize> {
        self.base.chunk_hint()
    }

    fn volatile_level(&self) -> VolatileLevel {
        self.base.volatile_level()
    }
    fn workbook_seed(&self) -> u64 {
        self.base.workbook_seed()
    }
    fn recalc_epoch(&self) -> u64 {
        self.base.recalc_epoch()
    }
    fn current_cell(&self) -> Option<CellRef> {
        self.current
    }

    fn resolve_range_view(
        &self,
        reference: &ReferenceType,
        current_sheet: &str,
    ) -> Result<RangeView<'a>, ExcelError> {
        self.base.resolve_range_view(reference, current_sheet)
    }

    fn records_reads(&self) -> bool {
        self.base.records_reads()
    }

    fn resolve_range_view_unread(
        &self,
        reference: &ReferenceType,
        current_sheet: &str,
    ) -> Result<RangeView<'a>, ExcelError> {
        self.base
            .resolve_range_view_unread(reference, current_sheet)
    }

    fn record_read(&self, view: &RangeView<'_>) {
        self.base.record_read(view)
    }

    // Flats removed

    fn date_system(&self) -> crate::engine::DateSystem {
        self.base.date_system()
    }

    fn get_lookup_index(
        &self,
        view: &RangeView<'_>,
        axis: LookupAxis,
    ) -> Option<std::sync::Arc<LookupIndex>> {
        self.base.build_lookup_index(view, axis)
    }

    fn get_searched_line(
        &self,
        line: &RangeView<'_>,
    ) -> Option<std::sync::Arc<crate::engine::searched_line::SearchedLine>> {
        self.base.build_searched_line(line)
    }

    fn get_criteria_mask(
        &self,
        view: &RangeView<'_>,
        col_in_view: usize,
        pred: &crate::args::CriteriaPredicate,
    ) -> Option<std::sync::Arc<arrow_array::BooleanArray>> {
        self.base.build_criteria_mask(view, col_in_view, pred)
    }

    fn get_row_visibility_mask(
        &self,
        view: &RangeView<'_>,
        mode: VisibilityMaskMode,
    ) -> Option<std::sync::Arc<arrow_array::BooleanArray>> {
        self.base.build_row_visibility_mask(view, mode)
    }
}
