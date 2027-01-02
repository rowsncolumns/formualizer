use crate::{
    CellRef,
    broadcast::project_index,
    coercion,
    traits::{ArgumentHandle, DefaultFunctionContext, EvaluationContext},
};
use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_parse::parser::{ASTNode, ASTNodeType, ReferenceType};
use rustc_hash::FxHashMap;
use std::{borrow::Cow, sync::Arc};

use crate::engine::arena::ast::SheetKey;
use crate::engine::arena::{AstNodeData, AstNodeId, CompactRefType, DataStore};
use crate::engine::sheet_registry::SheetRegistry;
use crate::formula_plane::template_canonical::LiteralSlotId;

#[derive(Clone)]
pub enum LocalBinding {
    Value(LiteralValue),
    /// A `LET` name bound to a reference expression (`LET(p,B1:B3,…)`,
    /// `LET(c,OFFSET(A1,1,0),…)`). The name stays a reference inside the body,
    /// as in Excel: `MATCH(5,p,0)`, `INDEX(p,1):INDEX(p,2)`, `ROWS(p)`, `ROW(c)`
    /// and `OFFSET(p,…)` all see the bound range, and reading `p` as a value
    /// reads the cells at that time. The reference is already relocated for the
    /// evaluation offset in force when it was bound.
    Reference(ReferenceType),
    Callable(Arc<dyn crate::traits::CustomCallable>),
    /// An optional `LAMBDA` parameter (`[name]`) the caller did not supply.
    /// `ISOMITTED(name)` reports it; reading it as a value is `#VALUE!`.
    Omitted,
}

#[derive(Clone, Default)]
pub struct LocalEnv {
    head: Option<Arc<EnvFrame>>,
}

#[derive(Clone)]
struct EnvFrame {
    parent: Option<Arc<EnvFrame>>,
    bindings: FxHashMap<String, LocalBinding>,
}

impl LocalEnv {
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    fn norm(name: &str) -> String {
        name.to_ascii_uppercase()
    }

    pub fn lookup(&self, name: &str) -> Option<LocalBinding> {
        self.head.as_ref()?;
        let key = Self::norm(name);
        let mut cur = self.head.as_ref().cloned();
        while let Some(frame) = cur {
            if let Some(v) = frame.bindings.get(&key) {
                return Some(v.clone());
            }
            cur = frame.parent.clone();
        }
        None
    }

    pub fn with_binding(&self, name: &str, value: LocalBinding) -> Self {
        let mut bindings = FxHashMap::default();
        bindings.insert(Self::norm(name), value);
        Self {
            head: Some(Arc::new(EnvFrame {
                parent: self.head.clone(),
                bindings,
            })),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct InterpreterParameterBindings<'a> {
    pub(crate) literal_slots_by_node: &'a FxHashMap<AstNodeId, LiteralSlotId>,
    pub(crate) literal_values: &'a [LiteralValue],
}

fn no_reference_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Ref).with_message("Function does not return a reference")
}

/// A union `(A1:A2,B1:B2)` has no single rectangle; by-reference consumers fall back to the value
/// path, which stacks the areas (see `Interpreter::union_calc_values`).
fn multi_area_reference_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Ref)
        .with_message("A multi-area reference cannot be used as a single reference")
}

/// Excel only accepts a multi-area reference as a FUNCTION ARGUMENT: `=(A1,B1)` in a cell,
/// `(A1:A2,B1:B2)*2`, `-(A1,B1)` are all `#VALUE!`.
fn multi_area_value_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Value)
        .with_message("A multi-area reference can only be used as a function argument")
}

/// The two operators that a formula may end in for its last step to be settled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AddSub {
    Add,
    Subtract,
}

impl AddSub {
    fn of(op: &str) -> Option<Self> {
        match op {
            "+" => Some(Self::Add),
            "-" => Some(Self::Subtract),
            _ => None,
        }
    }
}

/// What becomes of a sum that is only the rounding of its two numbers, see [`crate::adding`].
#[derive(Clone, Copy)]
enum LastStep {
    Settled,
    AsItCame,
}

pub struct Interpreter<'a> {
    pub context: &'a dyn EvaluationContext,
    current_sheet: &'a str,
    current_cell: Option<crate::CellRef>,
    local_env: LocalEnv,
    reference_row_delta: i64,
    reference_col_delta: i64,
    disable_ast_planner: bool,
    parameter_bindings: Option<InterpreterParameterBindings<'a>>,
    /// The formula's whole columns have been looked at, see [`crate::side_by_side`].
    one_end: bool,
}

impl<'a> Interpreter<'a> {
    pub fn new(context: &'a dyn EvaluationContext, current_sheet: &'a str) -> Self {
        Self {
            context,
            current_sheet,
            current_cell: None,
            local_env: LocalEnv::default(),
            reference_row_delta: 0,
            reference_col_delta: 0,
            disable_ast_planner: false,
            parameter_bindings: None,
            one_end: false,
        }
    }

    pub fn new_with_cell(
        context: &'a dyn EvaluationContext,
        current_sheet: &'a str,
        cell: crate::CellRef,
    ) -> Self {
        crate::rng::begin_evaluation();
        Self {
            context,
            current_sheet,
            current_cell: Some(cell),
            local_env: LocalEnv::default(),
            reference_row_delta: 0,
            reference_col_delta: 0,
            disable_ast_planner: false,
            parameter_bindings: None,
            one_end: false,
        }
    }

    pub fn current_sheet(&self) -> &'a str {
        self.current_sheet
    }

    pub fn local_env(&self) -> &LocalEnv {
        &self.local_env
    }

    pub(crate) fn with_current_cell(&self, cell: crate::CellRef) -> Self {
        crate::rng::begin_evaluation();
        Self {
            context: self.context,
            current_sheet: self.current_sheet,
            current_cell: Some(cell),
            local_env: self.local_env.clone(),
            reference_row_delta: self.reference_row_delta,
            reference_col_delta: self.reference_col_delta,
            disable_ast_planner: self.disable_ast_planner,
            parameter_bindings: self.parameter_bindings,
            one_end: self.one_end,
        }
    }

    pub fn with_local_env(&self, env: LocalEnv) -> Self {
        Self {
            context: self.context,
            current_sheet: self.current_sheet,
            current_cell: self.current_cell,
            local_env: env,
            reference_row_delta: self.reference_row_delta,
            reference_col_delta: self.reference_col_delta,
            disable_ast_planner: self.disable_ast_planner,
            parameter_bindings: self.parameter_bindings,
            one_end: self.one_end,
        }
    }

    pub(crate) fn with_parameter_bindings(
        &self,
        bindings: InterpreterParameterBindings<'a>,
    ) -> Self {
        Self {
            context: self.context,
            current_sheet: self.current_sheet,
            current_cell: self.current_cell,
            local_env: self.local_env.clone(),
            reference_row_delta: self.reference_row_delta,
            reference_col_delta: self.reference_col_delta,
            disable_ast_planner: self.disable_ast_planner,
            parameter_bindings: Some(bindings),
            one_end: self.one_end,
        }
    }

    fn effective_reference<'r>(
        &self,
        reference: &'r ReferenceType,
    ) -> Result<Cow<'r, ReferenceType>, ExcelError> {
        if self.reference_row_delta == 0 && self.reference_col_delta == 0 {
            return Ok(Cow::Borrowed(reference));
        }

        Ok(Cow::Owned(relocate_reference_for_offset(
            reference,
            self.reference_row_delta,
            self.reference_col_delta,
        )?))
    }

    pub(crate) fn resolve_local_reference(
        &self,
        reference: &ReferenceType,
    ) -> Option<crate::traits::CalcValue<'a>> {
        if self.local_env.is_empty() {
            return None;
        }
        let name = match reference {
            ReferenceType::NamedRange(name) => name,
            _ => return None,
        };
        match self.local_env.lookup(name)? {
            LocalBinding::Value(v) => Some(crate::traits::CalcValue::Scalar(v)),
            LocalBinding::Reference(r) => Some(match self.eval_reference_to_calc(&r) {
                Ok(cv) => cv,
                Err(e) => crate::traits::CalcValue::Scalar(LiteralValue::Error(e)),
            }),
            LocalBinding::Callable(c) => Some(crate::traits::CalcValue::Callable(c)),
            LocalBinding::Omitted => Some(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                ExcelError::new(ExcelErrorKind::Value)
                    .with_message(format!("LAMBDA parameter {name} was omitted")),
            ))),
        }
    }

    fn resolve_local_callable(&self, name: &str) -> Option<Arc<dyn crate::traits::CustomCallable>> {
        if self.local_env.is_empty() {
            return None;
        }
        match self.local_env.lookup(name)? {
            LocalBinding::Callable(c) => Some(c),
            LocalBinding::Value(_) | LocalBinding::Reference(_) | LocalBinding::Omitted => None,
        }
    }

    pub fn resolve_local_name(&self, name: &str) -> Option<LocalBinding> {
        self.local_env.lookup(name)
    }

    /// The closure a lambda-valued defined name (`Dbl := =LAMBDA(x,x*2)`) stands for, so `=Dbl(21)`
    /// calls it and `=MAP(A1:A3,Dbl)` / `=LET(f,Dbl,f(3))` pass it on as a value the way Excel does
    /// (rowsncolumns/spreadsheet#939 G-07). Builtins and LET/LAMBDA-local bindings win first —
    /// callers consult them before this. The `LAMBDA(...)` expression is evaluated on a clean
    /// interpreter (no local scope, no relative-reference offset) because a name has no enclosing
    /// scope; the body resolves its references at call time, in the caller's context.
    /// The built-in `name` denotes when used as a value: always for Excel's `_xleta.` storage
    /// spelling, and for a bare name only when `prefixed_only` is false (the caller has already
    /// established that no defined name of that spelling exists).
    fn eta_callable(
        &self,
        name: &str,
        prefixed_only: bool,
    ) -> Option<Arc<dyn crate::traits::CustomCallable>> {
        let prefix = crate::builtins::lambda::ETA_PREFIX;
        let bare = match name.get(..prefix.len()) {
            Some(p) if p.eq_ignore_ascii_case(prefix) => &name[prefix.len()..],
            _ if prefixed_only => return None,
            _ => name,
        };
        let function = self.context.get_function("", bare)?;
        Some(Arc::new(crate::builtins::lambda::EtaCallable::new(
            function,
        )))
    }

    fn resolve_named_callable(&self, name: &str) -> Option<Arc<dyn crate::traits::CustomCallable>> {
        let ast = self.context.named_lambda_ast(name, self.current_sheet)?;
        match self.for_a_name().evaluate_ast(&ast) {
            Ok(crate::traits::CalcValue::Callable(c)) => Some(c),
            _ => None,
        }
    }

    /// The interpreter of what a defined name stands for: none of the scope or the offset of the
    /// formula that reads the name.
    fn for_a_name(&self) -> Interpreter<'a> {
        Interpreter {
            context: self.context,
            current_sheet: self.current_sheet,
            current_cell: self.current_cell,
            local_env: LocalEnv::default(),
            reference_row_delta: 0,
            reference_col_delta: 0,
            disable_ast_planner: self.disable_ast_planner,
            parameter_bindings: None,
            one_end: false,
        }
    }

    /// The areas the defined name `name` stands for, where they are several, those of the names
    /// among them in their place. `None` too where the names go on through one another for longer
    /// than any workbook's would.
    fn areas_of_name(&self, name: &str) -> Option<Vec<ASTNode>> {
        const MOST_STEPS: usize = 1024;
        if self.local_env.lookup(name).is_some() {
            return None;
        }
        let of_name = |name: &str| self.context.named_areas_ast(name, self.current_sheet);
        let mut ahead = vec![of_name(name)?];
        let mut areas = Vec::new();
        for _ in 0..MOST_STEPS {
            let Some(node) = ahead.pop() else {
                return Some(areas);
            };
            match &node.node_type {
                ASTNodeType::BinaryOp { op, left, right } if op == "," => {
                    ahead.extend([right, left].map(|area| area.as_ref().clone()));
                }
                ASTNodeType::Reference {
                    reference: ReferenceType::NamedRange(inner),
                    ..
                } => match of_name(inner) {
                    Some(several) => ahead.push(several),
                    None => areas.push(node),
                },
                _ => areas.push(node),
            }
        }
        None
    }

    /// [`Self::areas_of_name`] of a node that is a defined name.
    pub(crate) fn areas_of_named(&self, node: &ASTNode) -> Option<Vec<ASTNode>> {
        match &node.node_type {
            ASTNodeType::Reference {
                reference: ReferenceType::NamedRange(name),
                ..
            } => self.areas_of_name(name),
            _ => None,
        }
    }

    /// Arena twin of [`Self::areas_of_named`].
    pub(crate) fn areas_of_arena_named(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
    ) -> Option<Vec<ASTNode>> {
        match data_store.get_node(node_id)? {
            AstNodeData::Reference {
                ref_type: CompactRefType::NamedRange(name),
                ..
            } => self.areas_of_name(data_store.resolve_ast_string(*name)),
            _ => None,
        }
    }

    fn references_of_areas(&self, areas: &[ASTNode]) -> Result<Vec<ReferenceType>, ExcelError> {
        let of_name = self.for_a_name();
        let reference = |area| of_name.evaluate_ast_as_reference(area);
        areas.iter().map(reference).collect()
    }

    /// The areas of a name as the argument of a function, see [`Self::evaluate_union_argument`].
    fn evaluate_areas_of_name(
        &self,
        areas: &[ASTNode],
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let of_name = self.for_a_name();
        let mut all = crate::traits::CalcValue::Scalar(LiteralValue::Array(Vec::new()));
        for area in areas {
            let area = of_name.evaluate_ast(area)?;
            all = crate::traits::CalcValue::Scalar(self.union_calc_values(all, area)?);
        }
        Ok(all)
    }

    /// Lower a structured table reference that needs row context or
    /// combination handling into a concrete cell/range reference. Returns
    /// `Ok(None)` when the reference is not such a form (or the context does
    /// not track the table) — callers then resolve the original reference.
    ///
    /// Table geometry — and, for `#This Row`/`@`, the evaluating cell — is
    /// only available here; the context's resolution path is cell-agnostic.
    /// Graph ingest rewrites this-row forms in stored formulas before they
    /// reach evaluation; this covers direct AST evaluation (conditional
    /// formats, data validation, INDIRECT) and context-free combination forms.
    fn lower_structured_table_ref(
        &self,
        reference: &ReferenceType,
        current_sheet: &str,
    ) -> Result<Option<ReferenceType>, ExcelError> {
        let ReferenceType::Table(tref) = reference else {
            return Ok(None);
        };
        if !crate::structured::needs_lowering(tref.specifier.as_ref()) {
            return Ok(None);
        }
        let Some(geom) = self.context.table_geometry(&tref.name) else {
            return Ok(None);
        };
        if crate::structured::involves_this_row(tref.specifier.as_ref())
            && geom.sheet.as_deref() != Some(current_sheet)
        {
            return Err(ExcelError::new(ExcelErrorKind::Value)
                .with_message("@ (This Row) used outside the table's rows".to_string()));
        }
        let current_row = self.current_cell.map(|c| c.coord.row() + 1);
        let rect =
            crate::structured::lower_structured_rect(&geom, tref.specifier.as_ref(), current_row)?;
        Ok(Some(crate::structured::rect_to_reference(
            &rect,
            geom.sheet.clone(),
        )))
    }

    pub fn resolve_range_view<'c>(
        &'c self,
        reference: &ReferenceType,
        current_sheet: &str,
    ) -> Result<crate::engine::range_view::RangeView<'c>, ExcelError> {
        if let Some(lowered) = self.lower_structured_table_ref(reference, current_sheet)? {
            return self.context.resolve_range_view(&lowered, current_sheet);
        }
        self.context.resolve_range_view(reference, current_sheet)
    }

    /// The areas of a reference expression: a parenthesised union `(A1:A5,C1:C5)` is one area
    /// per `,` operand (nested unions flatten), anything else is the single reference
    /// `evaluate_ast_as_reference` yields. `AREAS` counts them and `INDEX(…, area_num)`
    /// selects one; a union stays an error for consumers that need one rectangle.
    pub fn evaluate_ast_as_reference_areas(
        &self,
        node: &ASTNode,
    ) -> Result<Vec<ReferenceType>, ExcelError> {
        match &node.node_type {
            ASTNodeType::BinaryOp { op, left, right } if op == "," => {
                let mut areas = self.evaluate_ast_as_reference_areas(left)?;
                areas.extend(self.evaluate_ast_as_reference_areas(right)?);
                Ok(areas)
            }
            _ => match self.areas_of_named(node) {
                Some(areas) => self.references_of_areas(&areas),
                None => Ok(vec![self.evaluate_ast_as_reference(node)?]),
            },
        }
    }

    /// Arena twin of [`Self::evaluate_ast_as_reference_areas`].
    pub(crate) fn evaluate_arena_ast_as_reference_areas(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<Vec<ReferenceType>, ExcelError> {
        if let Some(AstNodeData::BinaryOp {
            op_id,
            left_id,
            right_id,
        }) = data_store.get_node(node_id)
            && data_store.resolve_ast_string(*op_id) == ","
        {
            let mut areas =
                self.evaluate_arena_ast_as_reference_areas(*left_id, data_store, sheet_registry)?;
            areas.extend(self.evaluate_arena_ast_as_reference_areas(
                *right_id,
                data_store,
                sheet_registry,
            )?);
            return Ok(areas);
        }
        if let Some(areas) = self.areas_of_arena_named(node_id, data_store) {
            return self.references_of_areas(&areas);
        }
        Ok(vec![self.evaluate_arena_ast_as_reference(
            node_id,
            data_store,
            sheet_registry,
        )?])
    }

    /// One end of a range (`left:right`) as a reference: a call answers through
    /// `Function::eval_range_end`.
    pub(crate) fn range_end_of_ast(&self, node: &ASTNode) -> Result<ReferenceType, ExcelError> {
        let ASTNodeType::Function { name, args } = &node.node_type else {
            return self.evaluate_ast_as_reference(node);
        };
        let Some(fun) = self.context.get_function("", name) else {
            return self.evaluate_ast_as_reference(node);
        };
        let handles: Vec<ArgumentHandle> =
            args.iter().map(|n| ArgumentHandle::new(n, self)).collect();
        self.range_end_of_call(fun.as_ref(), &handles)
    }

    fn context_of_call(&self) -> DefaultFunctionContext<'a> {
        DefaultFunctionContext::new_with_sheet(self.context, self.current_cell, self.current_sheet)
    }

    /// One end of a range as the call of `fun` with `args` names it.
    pub(crate) fn range_end_of_call(
        &self,
        fun: &dyn crate::function::Function,
        args: &[ArgumentHandle<'_, 'a>],
    ) -> Result<ReferenceType, ExcelError> {
        fun.eval_range_end(args, &self.context_of_call())
            .unwrap_or_else(|| Err(no_reference_error()))
    }

    /// The reference the call of `fun` with `args` answers with.
    pub(crate) fn reference_of_call(
        &self,
        fun: &dyn crate::function::Function,
        args: &[ArgumentHandle<'_, 'a>],
    ) -> Result<ReferenceType, ExcelError> {
        fun.eval_reference(args, &self.context_of_call())
            .unwrap_or_else(|| {
                Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Function does not return a reference"))
            })
    }

    /// The value of the call of `fun` with `args`.
    pub(crate) fn value_of_call(
        &self,
        fun: &dyn crate::function::Function,
        args: &[ArgumentHandle<'_, 'a>],
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        self.function_error_as_value(fun.dispatch(args, &self.context_of_call()))
    }

    /// Whether this is a place inside a formula whose whole columns have been looked at.
    pub(crate) fn has_one_end(&self) -> bool {
        self.one_end
    }

    /// Arena twin of [`Self::range_end_of_ast`].
    pub(crate) fn range_end_of_arena_ast(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<ReferenceType, ExcelError> {
        let as_reference =
            || self.evaluate_arena_ast_as_reference(node_id, data_store, sheet_registry);
        let Some(AstNodeData::Function { name_id, .. }) = data_store.get_node(node_id) else {
            return as_reference();
        };
        let name = data_store.resolve_ast_string(*name_id);
        let (Some(fun), Some(args)) = (
            self.context.get_function("", name),
            data_store.get_args(node_id),
        ) else {
            return as_reference();
        };
        let handles: Vec<ArgumentHandle> = args
            .iter()
            .copied()
            .map(|arg_id| ArgumentHandle::new_arena(arg_id, self, data_store, sheet_registry))
            .collect();
        self.range_end_of_call(fun.as_ref(), &handles)
    }

    /// Evaluate an AST node in a reference context and return a ReferenceType.
    /// This is used for range combinators (e.g., ":"), by-ref argument flows,
    /// and spill planning. Functions that can return references must set
    /// `FnCaps::RETURNS_REFERENCE` and override `eval_reference`.
    pub fn evaluate_ast_as_reference(&self, node: &ASTNode) -> Result<ReferenceType, ExcelError> {
        match &node.node_type {
            ASTNodeType::Reference { reference, .. } => {
                self.reference_for_current_offset(reference)
            }
            ASTNodeType::Function { name, args } => {
                if let Some(fun) = self.context.get_function("", name) {
                    // Build handles; allow function to decide reference semantics
                    let handles: Vec<ArgumentHandle> =
                        args.iter().map(|n| ArgumentHandle::new(n, self)).collect();
                    let fctx = DefaultFunctionContext::new_with_sheet(
                        self.context,
                        self.current_cell,
                        self.current_sheet,
                    );
                    if let Some(res) = fun.eval_reference(&handles, &fctx) {
                        res
                    } else {
                        Err(ExcelError::new(ExcelErrorKind::Ref)
                            .with_message("Function does not return a reference"))
                    }
                } else {
                    Err(ExcelError::new(ExcelErrorKind::Name)
                        .with_message(format!("Unknown function: {name}")))
                }
            }
            ASTNodeType::BinaryOp { op, left, right } if op == ":" => {
                let lref = self.range_end_of_ast(left)?;
                let rref = self.range_end_of_ast(right)?;
                self.range_reference_operands(&lref, &rref)
            }
            ASTNodeType::BinaryOp { op, left, right } if op == " " => {
                let lref = self.evaluate_ast_as_reference(left)?;
                let rref = self.evaluate_ast_as_reference(right)?;
                self.intersect_reference_operands(&lref, &rref)
            }
            ASTNodeType::BinaryOp { op, .. } if op == "," => Err(multi_area_reference_error()),
            ASTNodeType::UnaryOp { op, expr } if op == "#" => {
                let anchor = self.evaluate_ast_as_reference(expr)?;
                self.spill_range_of_anchor_reference(&anchor)
            }
            // An error literal in reference position keeps its own error: `=#REF!#` (a spill
            // reference whose anchor row was deleted) is `#REF!`, not a generic "not a
            // reference" complaint.
            ASTNodeType::Literal(LiteralValue::Error(e)) => Err(e.clone()),
            ASTNodeType::Array(_)
            | ASTNodeType::UnaryOp { .. }
            | ASTNodeType::BinaryOp { .. }
            | ASTNodeType::Call { .. }
            | ASTNodeType::Literal(_) => Err(ExcelError::new(ExcelErrorKind::Ref)
                .with_message("Expression cannot be used as a reference")),
        }
    }

    pub(crate) fn evaluate_arena_ast_as_reference(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<ReferenceType, ExcelError> {
        let node = data_store.get_node(node_id).ok_or_else(|| {
            ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
        })?;

        match node {
            AstNodeData::Reference { ref_type, .. } => {
                let reference =
                    data_store.reconstruct_reference_type_for_eval(ref_type, sheet_registry);
                self.reference_for_current_offset(&reference)
            }
            AstNodeData::Function { name_id, .. } => {
                let name = data_store.resolve_ast_string(*name_id);
                let fun = self.context.get_function("", name).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Name)
                        .with_message(format!("Unknown function: {name}"))
                })?;

                let args = data_store.get_args(node_id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing function args")
                })?;

                let handles: Vec<ArgumentHandle> = args
                    .iter()
                    .copied()
                    .map(|arg_id| {
                        ArgumentHandle::new_arena(arg_id, self, data_store, sheet_registry)
                    })
                    .collect();

                let fctx = DefaultFunctionContext::new_with_sheet(
                    self.context,
                    self.current_cell,
                    self.current_sheet,
                );

                fun.eval_reference(&handles, &fctx).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Ref)
                        .with_message("Function does not return a reference")
                })?
            }
            AstNodeData::BinaryOp {
                op_id,
                left_id,
                right_id,
            } => {
                let op = data_store.resolve_ast_string(*op_id);
                if op == "," {
                    return Err(multi_area_reference_error());
                }
                if op != ":" && op != " " {
                    return Err(ExcelError::new(ExcelErrorKind::Ref)
                        .with_message("Expression cannot be used as a reference"));
                }
                if op == ":" {
                    let lref = self.range_end_of_arena_ast(*left_id, data_store, sheet_registry)?;
                    let rref =
                        self.range_end_of_arena_ast(*right_id, data_store, sheet_registry)?;
                    self.range_reference_operands(&lref, &rref)
                } else {
                    let lref =
                        self.evaluate_arena_ast_as_reference(*left_id, data_store, sheet_registry)?;
                    let rref = self.evaluate_arena_ast_as_reference(
                        *right_id,
                        data_store,
                        sheet_registry,
                    )?;
                    self.intersect_reference_operands(&lref, &rref)
                }
            }
            AstNodeData::UnaryOp { op_id, expr_id }
                if data_store.resolve_ast_string(*op_id) == "#" =>
            {
                let anchor =
                    self.evaluate_arena_ast_as_reference(*expr_id, data_store, sheet_registry)?;
                self.spill_range_of_anchor_reference(&anchor)
            }
            AstNodeData::Literal(vref) => match data_store.retrieve_value(*vref) {
                LiteralValue::Error(e) => Err(e),
                _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("Expression cannot be used as a reference")),
            },
            _ => Err(ExcelError::new(ExcelErrorKind::Ref)
                .with_message("Expression cannot be used as a reference")),
        }
    }

    /// An intersection operand read in value context: a literal or array constant is not a
    /// reference at all (`#VALUE!`, as in Excel); anything else resolves as a reference and
    /// keeps its own error (`INDIRECT("bad") A1:B2` stays `#REF!`).
    fn set_operand_reference(&self, node: &ASTNode) -> Result<ReferenceType, ExcelError> {
        match &node.node_type {
            ASTNodeType::Literal(_) | ASTNodeType::Array(_) => {
                Err(ExcelError::new(ExcelErrorKind::Value)
                    .with_message("Intersection operands must be references"))
            }
            _ => self.evaluate_ast_as_reference(node),
        }
    }

    fn set_operand_arena_reference(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<ReferenceType, ExcelError> {
        match data_store.get_node(node_id) {
            Some(AstNodeData::Literal(_)) | Some(AstNodeData::Array { .. }) => {
                Err(ExcelError::new(ExcelErrorKind::Value)
                    .with_message("Intersection operands must be references"))
            }
            _ => self.evaluate_arena_ast_as_reference(node_id, data_store, sheet_registry),
        }
    }

    /// `A1:B2 B1:C3` — the rectangle both operands share (`#NULL!` when disjoint). Named ranges
    /// and structured references take part through their concrete definition; anything that is
    /// not a reference is `#VALUE!`, as in Excel.
    fn intersect_reference_operands(
        &self,
        left: &ReferenceType,
        right: &ReferenceType,
    ) -> Result<ReferenceType, ExcelError> {
        let left = self.concrete_reference_for_set_op(left)?;
        let right = self.concrete_reference_for_set_op(right)?;
        crate::reference::intersect_references(&left, &right, self.current_sheet)
    }

    /// The range operator `:` over two evaluated ends: the rectangle spanning both. An end may be
    /// a defined name or a table (`A1:Last`), and an end that names no sheet is on the formula's.
    fn range_reference_operands(
        &self,
        left: &ReferenceType,
        right: &ReferenceType,
    ) -> Result<ReferenceType, ExcelError> {
        let left = self.concrete_reference_for_set_op(left)?;
        let right = self.concrete_reference_for_set_op(right)?;
        crate::reference::combine_references_on_sheet(&left, &right, Some(self.current_sheet))
    }

    fn concrete_reference_for_set_op(
        &self,
        reference: &ReferenceType,
    ) -> Result<ReferenceType, ExcelError> {
        match reference {
            ReferenceType::Cell { .. } | ReferenceType::Range { .. } => Ok(reference.clone()),
            ReferenceType::NamedRange(name) => {
                if let Some(concrete) = self.context.named_range_reference_definition(name) {
                    return Ok(concrete);
                }
                // No concrete range behind the name: an UNDEFINED name (or an unknown sheet
                // qualifier) reports its own error (`#NAME?` / `#REF!`); a name that exists but
                // is a constant or a formula is not a reference — `#VALUE!`.
                self.context
                    .resolve_range_view(reference, self.current_sheet)?;
                Err(ExcelError::new(ExcelErrorKind::Value)
                    .with_message(format!("{name} is not a range-valued name")))
            }
            ReferenceType::Table(tref) => {
                let geom = self.context.table_geometry(&tref.name).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value)
                        .with_message(format!("Unknown table: {}", tref.name))
                })?;
                let current_row = self.current_cell.map(|c| c.coord.row() + 1);
                let rect = crate::structured::lower_structured_rect(
                    &geom,
                    tref.specifier.as_ref(),
                    current_row,
                )?;
                Ok(crate::structured::rect_to_reference(&rect, geom.sheet))
            }
            _ => Err(ExcelError::new(ExcelErrorKind::Value)
                .with_message("Intersection operands must be references")),
        }
    }

    /// The range the spilled-range operator `A1#` denotes: the dynamic-array spill anchored at
    /// the operand cell (a formula that does not spill is its own 1×1 region). A non-formula
    /// anchor is `#REF!`, as in Excel.
    fn spill_range_of_anchor_reference(
        &self,
        anchor: &ReferenceType,
    ) -> Result<ReferenceType, ExcelError> {
        let (sheet, row, col) = match anchor {
            ReferenceType::Cell {
                sheet, row, col, ..
            } => (sheet.clone(), *row, *col),
            ReferenceType::Range {
                sheet,
                start_row: Some(sr),
                start_col: Some(sc),
                end_row: Some(er),
                end_col: Some(ec),
                ..
            } if sr == er && sc == ec => (sheet.clone(), *sr, *sc),
            _ => {
                return Err(ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("The spilled-range operator # needs a single anchor cell"));
            }
        };
        let sheet_name = sheet.as_deref().unwrap_or(self.current_sheet);
        let (sr, sc, er, ec) = self
            .context
            .spill_range_of_anchor(sheet_name, row, col)
            .ok_or_else(|| {
                ExcelError::new(ExcelErrorKind::Ref)
                    .with_message("The # operand does not anchor a spilled array")
            })?;
        Ok(ReferenceType::Range {
            sheet: Some(sheet_name.to_string()),
            start_row: Some(sr),
            start_col: Some(sc),
            end_row: Some(er),
            end_col: Some(ec),
            start_row_abs: true,
            start_col_abs: true,
            end_row_abs: true,
            end_col_abs: true,
        })
    }

    /// The union operator `(A1:A2,B1:B2)` in VALUE context: the areas stacked into one array so
    /// aggregate consumers (`SUM`, `COUNT`, `MAX`, …) see every cell of every area. Equal-width
    /// areas stack vertically, equal-height areas side by side, anything else flattens into a
    /// single column — the shape only matters to the aggregate's cell walk.
    fn union_calc_values(
        &self,
        left: crate::traits::CalcValue<'a>,
        right: crate::traits::CalcValue<'a>,
    ) -> Result<LiteralValue, ExcelError> {
        fn rows_of(cv: crate::traits::CalcValue<'_>) -> Result<Vec<Vec<LiteralValue>>, ExcelError> {
            match cv {
                crate::traits::CalcValue::Scalar(LiteralValue::Array(rows)) => Ok(rows),
                crate::traits::CalcValue::Scalar(v) => Ok(vec![vec![v]]),
                crate::traits::CalcValue::Range(view) => view.owned_rows(),
                crate::traits::CalcValue::Callable(_) => {
                    Err(ExcelError::new(ExcelErrorKind::Value)
                        .with_message("Union operands must be references"))
                }
            }
        }
        let mut left = rows_of(left)?;
        let mut right = rows_of(right)?;
        let width = |rows: &[Vec<LiteralValue>]| rows.iter().map(Vec::len).max().unwrap_or(0);
        if left.is_empty() {
            return Ok(LiteralValue::Array(right));
        }
        if right.is_empty() {
            return Ok(LiteralValue::Array(left));
        }
        if width(&left) == width(&right) {
            left.append(&mut right);
            return Ok(LiteralValue::Array(left));
        }
        if left.len() == right.len() {
            let lw = width(&left);
            for (l, mut r) in left.iter_mut().zip(right.into_iter()) {
                l.resize(lw, LiteralValue::Empty);
                l.append(&mut r);
            }
            return Ok(LiteralValue::Array(left));
        }
        let column: Vec<Vec<LiteralValue>> = left
            .into_iter()
            .chain(right)
            .flatten()
            .map(|v| vec![v])
            .collect();
        Ok(LiteralValue::Array(column))
    }

    /// Evaluate a function ARGUMENT: the one position where a union `(A1:A2,B1:B2,C1)` is legal.
    /// Every area of a (possibly nested) union is stacked for the consuming aggregate; any other
    /// node evaluates normally. Outside an argument slot the union operator is `#VALUE!`.
    pub(crate) fn evaluate_union_argument(
        &self,
        node: &ASTNode,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        match &node.node_type {
            ASTNodeType::BinaryOp { op, left, right } if op == "," => {
                let left = self.evaluate_union_argument(left)?;
                let right = self.evaluate_union_argument(right)?;
                self.union_calc_values(left, right)
                    .map(crate::traits::CalcValue::Scalar)
            }
            _ => match self.areas_of_named(node) {
                Some(areas) => self.evaluate_areas_of_name(&areas),
                None => self.evaluate_ast(node),
            },
        }
    }

    /// Arena twin of [`Self::evaluate_union_argument`].
    pub(crate) fn evaluate_union_argument_arena(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        if let Some(AstNodeData::BinaryOp {
            op_id,
            left_id,
            right_id,
        }) = data_store.get_node(node_id)
            && data_store.resolve_ast_string(*op_id) == ","
        {
            let left = self.evaluate_union_argument_arena(*left_id, data_store, sheet_registry)?;
            let right =
                self.evaluate_union_argument_arena(*right_id, data_store, sheet_registry)?;
            return self
                .union_calc_values(left, right)
                .map(crate::traits::CalcValue::Scalar);
        }
        if let Some(areas) = self.areas_of_arena_named(node_id, data_store) {
            return self.evaluate_areas_of_name(&areas);
        }
        self.evaluate_arena_ast(node_id, data_store, sheet_registry)
    }

    /* ===================  public  =================== */
    pub fn evaluate_ast(&self, node: &ASTNode) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        if self.one_end {
            return self.evaluate_ast_uncached(node);
        }
        let formula = self.with_one_end();
        match crate::side_by_side::with_one_end(&formula, node) {
            Some(node) => formula.evaluate_formula(&node),
            None => formula.evaluate_formula(node),
        }
    }

    /// A formula, or the body of a `LAMBDA`: [`Self::evaluate_ast`], with a sum or a difference
    /// that is its last step settled (see [`crate::adding`]).
    pub(crate) fn evaluate_formula(
        &self,
        node: &ASTNode,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let ASTNodeType::BinaryOp { op, left, right } = &node.node_type else {
            return self.evaluate_ast(node);
        };
        if !self.one_end {
            return self.evaluate_ast(node);
        }
        let Some(add) = AddSub::of(op) else {
            return self.evaluate_ast(node);
        };
        let left = self.evaluate_ast(left)?.into_literal();
        let right = self.evaluate_ast(right)?.into_literal();
        self.add_sub_date_aware(add, LastStep::Settled, left, right)
            .map(crate::traits::CalcValue::Scalar)
    }

    /// [`Self::evaluate_formula`] of a stored formula.
    fn evaluate_arena_formula(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let last = match data_store.get_node(node_id) {
            Some(AstNodeData::BinaryOp {
                op_id,
                left_id,
                right_id,
            }) => AddSub::of(data_store.resolve_ast_string(*op_id))
                .map(|add| (add, *left_id, *right_id)),
            _ => None,
        };
        let Some((add, left_id, right_id)) = last else {
            return self.evaluate_arena_ast(node_id, data_store, sheet_registry);
        };
        let left = self
            .evaluate_arena_ast(left_id, data_store, sheet_registry)?
            .into_literal();
        let right = self
            .evaluate_arena_ast(right_id, data_store, sheet_registry)?
            .into_literal();
        self.add_sub_date_aware(add, LastStep::Settled, left, right)
            .map(crate::traits::CalcValue::Scalar)
    }

    /// The same place, inside a formula whose whole columns have been looked at.
    fn with_one_end(&self) -> Self {
        Self {
            one_end: true,
            ..self.with_local_env(self.local_env.clone())
        }
    }

    pub(crate) fn evaluate_ast_with_offset(
        &self,
        node: &ASTNode,
        row_delta: i64,
        col_delta: i64,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let offset = Self {
            context: self.context,
            current_sheet: self.current_sheet,
            current_cell: self.current_cell,
            local_env: self.local_env.clone(),
            reference_row_delta: row_delta,
            reference_col_delta: col_delta,
            disable_ast_planner: true,
            parameter_bindings: self.parameter_bindings,
            one_end: self.one_end,
        };
        offset.evaluate_ast(node)
    }

    /// The reference an AST reference node stands for in this scope: a `LET` /
    /// `LAMBDA` local bound to a reference is that reference (already relocated
    /// when it was bound); a local bound to a value or a lambda is not a
    /// reference at all, so by-reference consumers fall back to the value;
    /// anything else is relocated for the current evaluation offset.
    pub(crate) fn reference_for_current_offset(
        &self,
        reference: &ReferenceType,
    ) -> Result<ReferenceType, ExcelError> {
        if let Some(local) = self.local_reference_binding(reference) {
            return local;
        }
        self.effective_reference(reference)
            .map(|reference| reference.into_owned())
    }

    /// `Some` when `reference` names a `LET` / `LAMBDA` local: the bound reference,
    /// or `#REF!` for a local that holds a value rather than a reference.
    pub(crate) fn local_reference_binding(
        &self,
        reference: &ReferenceType,
    ) -> Option<Result<ReferenceType, ExcelError>> {
        if self.local_env.is_empty() {
            return None;
        }
        let ReferenceType::NamedRange(name) = reference else {
            return None;
        };
        Some(match self.local_env.lookup(name)? {
            LocalBinding::Reference(r) => Ok(r),
            LocalBinding::Value(_) | LocalBinding::Callable(_) | LocalBinding::Omitted => {
                Err(ExcelError::new(ExcelErrorKind::Ref).with_message(format!(
                    "{name} is a local bound to a value, not a reference"
                )))
            }
        })
    }

    pub(crate) fn evaluate_arena_ast_with_offset(
        &self,
        node_id: AstNodeId,
        row_delta: i64,
        col_delta: i64,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let offset = Self {
            context: self.context,
            current_sheet: self.current_sheet,
            current_cell: self.current_cell,
            local_env: self.local_env.clone(),
            reference_row_delta: row_delta,
            reference_col_delta: col_delta,
            disable_ast_planner: true,
            parameter_bindings: self.parameter_bindings,
            one_end: self.one_end,
        };
        offset.evaluate_arena_ast(node_id, data_store, sheet_registry)
    }

    /// The constant that stands at this place in the formula being evaluated, where it is one of
    /// several that differ in their constants only.
    fn bound_literal(&self, node_id: AstNodeId) -> Option<LiteralValue> {
        let bindings = self.parameter_bindings?;
        let slot = bindings.literal_slots_by_node.get(&node_id)?;
        bindings.literal_values.get(slot.0 as usize).cloned()
    }

    pub(crate) fn evaluate_arena_ast(
        &self,
        node_id: AstNodeId,
        data_store: &DataStore,
        sheet_registry: &SheetRegistry,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        if !self.one_end {
            let formula = self.with_one_end();
            if crate::side_by_side::may_need_one_end(self, node_id, data_store)
                && let Some(node) =
                    data_store.reconstruct_ast_node(node_id, sheet_registry, &|literal| {
                        self.bound_literal(literal)
                    })
                && let Some(node) = crate::side_by_side::with_one_end(&formula, &node)
            {
                return formula.evaluate_formula(&node);
            }
            return formula.evaluate_arena_formula(node_id, data_store, sheet_registry);
        }
        let node = data_store.get_node(node_id).ok_or_else(|| {
            ExcelError::new(ExcelErrorKind::Value).with_message("Missing AST node")
        })?;

        match node {
            AstNodeData::Literal(vref) => {
                if let Some(value) = self.bound_literal(node_id) {
                    return Ok(crate::traits::CalcValue::Scalar(value));
                }
                Ok(crate::traits::CalcValue::Scalar(
                    data_store.retrieve_value(*vref),
                ))
            }
            AstNodeData::Reference { ref_type, .. } => {
                if self.local_env.is_empty()
                    && let CompactRefType::Cell {
                        sheet,
                        row,
                        col,
                        row_abs,
                        col_abs,
                    } = ref_type
                    && *row > 0
                    && *col > 0
                {
                    let sheet_name = match sheet {
                        Some(SheetKey::Id(id)) => Some(sheet_registry.name(*id)),
                        Some(SheetKey::Name(name_id)) => {
                            Some(data_store.resolve_ast_string(*name_id))
                        }
                        None => None,
                    };
                    let row = shift_axis_for_offset(*row, self.reference_row_delta, *row_abs)?;
                    let col = shift_axis_for_offset(*col, self.reference_col_delta, *col_abs)?;
                    let value = self.context.resolve_cell_reference_value(
                        sheet_name,
                        row,
                        col,
                        self.current_sheet,
                    )?;
                    Ok(crate::traits::CalcValue::Scalar(value))
                } else {
                    let reference =
                        data_store.reconstruct_reference_type_for_eval(ref_type, sheet_registry);
                    let reference = self.effective_reference(&reference)?;
                    if let Some(local) = self.resolve_local_reference(&reference) {
                        return Ok(local);
                    }
                    self.eval_reference_to_calc(&reference)
                }
            }
            AstNodeData::UnaryOp { op_id, expr_id } => {
                let op = data_store.resolve_ast_string(*op_id);
                if op == "#" {
                    let anchor =
                        self.evaluate_arena_ast_as_reference(*expr_id, data_store, sheet_registry)?;
                    let spill = self.spill_range_of_anchor_reference(&anchor)?;
                    return self.eval_reference_to_calc(&spill);
                }
                if op == "@" {
                    let reference =
                        self.evaluate_arena_ast_as_reference(*expr_id, data_store, sheet_registry);
                    if let Some(v) = self.implicit_intersection_from_reference(reference) {
                        return Ok(crate::traits::CalcValue::Scalar(v));
                    }
                    let expr = self.evaluate_arena_ast(*expr_id, data_store, sheet_registry)?;
                    let v = self.eval_implicit_intersection_calc(expr);
                    return Ok(crate::traits::CalcValue::Scalar(v));
                }
                let expr = self.evaluate_arena_ast(*expr_id, data_store, sheet_registry)?;
                // For now, materialize for operators. Future: virtual range ops.
                let v = expr.into_literal();
                match v {
                    LiteralValue::Array(arr) => self
                        .map_array(arr, |cell| self.eval_unary_scalar(op, cell))
                        .map(crate::traits::CalcValue::Scalar),
                    other => self
                        .eval_unary_scalar(op, other)
                        .map(crate::traits::CalcValue::Scalar),
                }
            }
            AstNodeData::BinaryOp {
                op_id,
                left_id,
                right_id,
            } => {
                let op = data_store.resolve_ast_string(*op_id);
                if op == ":" {
                    let lref = self.range_end_of_arena_ast(*left_id, data_store, sheet_registry)?;
                    let rref =
                        self.range_end_of_arena_ast(*right_id, data_store, sheet_registry)?;
                    return match self.range_reference_operands(&lref, &rref) {
                        Ok(_r) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                            ExcelError::new(ExcelErrorKind::Ref).with_message(
                                "Reference produced by ':' cannot be used directly as a value",
                            ),
                        ))),
                        Err(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
                    };
                }
                if op == " " {
                    let intersection = self
                        .set_operand_arena_reference(*left_id, data_store, sheet_registry)
                        .and_then(|lref| {
                            Ok((
                                lref,
                                self.set_operand_arena_reference(
                                    *right_id,
                                    data_store,
                                    sheet_registry,
                                )?,
                            ))
                        })
                        .and_then(|(lref, rref)| self.intersect_reference_operands(&lref, &rref));
                    return match intersection {
                        Ok(reference) => self.eval_reference_to_calc(&reference),
                        Err(e) => Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e))),
                    };
                }
                if op == "," {
                    // Only `ArgumentHandle` (a function argument slot) stacks a union; anywhere
                    // else the multi-area reference is being used as a value.
                    return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                        multi_area_value_error(),
                    )));
                }

                // A value-operator chain is as deep as it is long (`A1+A2+…`, left-associative):
                // walk its left spine with a loop, folding left to right (FX-02). The spine stops
                // at the first operand that is not itself a value operation — the reference
                // operators above evaluate their operands as references.
                let mut spine: Vec<(&str, AstNodeId)> = Vec::new();
                let mut cur = node_id;
                while let Some(AstNodeData::BinaryOp {
                    op_id,
                    left_id,
                    right_id,
                }) = data_store.get_node(cur)
                {
                    let op = data_store.resolve_ast_string(*op_id);
                    if matches!(op, ":" | " " | ",") {
                        break;
                    }
                    spine.push((op, *right_id));
                    cur = *left_id;
                }
                let mut acc = self
                    .evaluate_arena_ast(cur, data_store, sheet_registry)?
                    .into_literal();
                for (op, right_id) in spine.into_iter().rev() {
                    let right = self
                        .evaluate_arena_ast(right_id, data_store, sheet_registry)?
                        .into_literal();
                    acc = self.apply_value_binary_op(op, acc, right)?;
                }
                Ok(crate::traits::CalcValue::Scalar(acc))
            }
            AstNodeData::Array { .. } => {
                let (rows, cols, elements) =
                    data_store.get_array_elems(node_id).ok_or_else(|| {
                        ExcelError::new(ExcelErrorKind::Value).with_message("Invalid array")
                    })?;

                let rows_usize = rows as usize;
                let cols_usize = cols as usize;
                let mut out: Vec<Vec<LiteralValue>> = Vec::with_capacity(rows_usize);
                for r in 0..rows_usize {
                    let mut row = Vec::with_capacity(cols_usize);
                    for c in 0..cols_usize {
                        let idx = r * cols_usize + c;
                        if let Some(&elem_id) = elements.get(idx) {
                            row.push(
                                self.evaluate_arena_ast(elem_id, data_store, sheet_registry)?
                                    .into_literal(),
                            );
                        }
                    }
                    out.push(row);
                }

                Ok(crate::traits::CalcValue::Range(
                    crate::engine::range_view::RangeView::from_owned_rows(
                        out,
                        self.context.date_system(),
                    ),
                ))
            }
            AstNodeData::Function { name_id, .. } => {
                let name = data_store.resolve_ast_string(*name_id);
                let args = data_store.get_args(node_id).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Value).with_message("Missing function args")
                })?;

                if let Some(fun) = self.context.get_function("", name) {
                    let handles: Vec<ArgumentHandle> = args
                        .iter()
                        .copied()
                        .map(|arg_id| {
                            ArgumentHandle::new_arena(arg_id, self, data_store, sheet_registry)
                        })
                        .collect();

                    let fctx = DefaultFunctionContext::new_with_sheet(
                        self.context,
                        self.current_cell,
                        self.current_sheet,
                    );

                    return self.function_error_as_value(fun.dispatch(&handles, &fctx));
                }

                if let Some(callable) = self
                    .resolve_local_callable(name)
                    .or_else(|| self.resolve_named_callable(name))
                {
                    let mut eval_args = Vec::with_capacity(args.len());
                    for arg_id in args {
                        eval_args.push(self.evaluate_arena_ast(
                            *arg_id,
                            data_store,
                            sheet_registry,
                        )?);
                    }
                    return callable.invoke_with(self, eval_args);
                }

                // Same contract as `eval_function_to_calc`: an unknown function is a
                // `#NAME?` value that IS*/IFERROR can catch, not a hard failure.
                Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                    ExcelError::new(ExcelErrorKind::Name)
                        .with_message(format!("Unknown function: {name}")),
                )))
            }
        }
    }

    fn evaluate_ast_uncached(
        &self,
        node: &ASTNode,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        // Only a function call consults its plan (`eval_with_plan`); every other node evaluates
        // exactly as the unplanned tree walk, so skip planning its whole subtree.
        if self.disable_ast_planner || !matches!(node.node_type, ASTNodeType::Function { .. }) {
            return self.eval_tree_uncached(node);
        }

        // Plan-aware evaluation: build a plan for this node and execute accordingly.
        // Provide the planner with a lightweight range-dimension probe and function lookup
        // so it can select chunked reduction and arg-parallel strategies where appropriate.
        let current_sheet = self.current_sheet.to_string();
        let range_probe = |reference: &ReferenceType| -> Option<(u32, u32)> {
            // Mirror Engine::resolve_range_storage bound normalization without materialising
            use formualizer_parse::parser::ReferenceType as RT;
            match reference {
                RT::Range {
                    sheet,
                    start_row,
                    start_col,
                    end_row,
                    end_col,
                    ..
                } => {
                    let sheet_name = sheet.as_deref().unwrap_or(&current_sheet);
                    // Start with provided values, fill None from used-region or sheet bounds.
                    let mut sr = *start_row;
                    let mut sc = *start_col;
                    let mut er = *end_row;
                    let mut ec = *end_col;

                    // Column-only: rows are None on both ends
                    if sr.is_none() && er.is_none() {
                        // Full-column reference: anchor at row 1 for alignment across columns
                        let scv = sc.unwrap_or(1);
                        let ecv = ec.unwrap_or(scv);
                        sr = Some(1);
                        if let Some((_, max_r)) =
                            self.context.used_rows_for_columns(sheet_name, scv, ecv)
                        {
                            er = Some(max_r);
                        } else if let Some((max_rows, _)) = self.context.sheet_bounds(sheet_name) {
                            er = Some(max_rows);
                        }
                    }

                    // Row-only: cols are None on both ends
                    if sc.is_none() && ec.is_none() {
                        // Full-row reference: anchor at column 1 for alignment across rows
                        let srv = sr.unwrap_or(1);
                        let erv = er.unwrap_or(srv);
                        sc = Some(1);
                        if let Some((_, max_c)) =
                            self.context.used_cols_for_rows(sheet_name, srv, erv)
                        {
                            ec = Some(max_c);
                        } else if let Some((_, max_cols)) = self.context.sheet_bounds(sheet_name) {
                            ec = Some(max_cols);
                        }
                    }

                    // Partially bounded (e.g., A1:A or A:A10)
                    if sr.is_some() && er.is_none() {
                        let scv = sc.unwrap_or(1);
                        let ecv = ec.unwrap_or(scv);
                        if let Some((_, max_r)) =
                            self.context.used_rows_for_columns(sheet_name, scv, ecv)
                        {
                            er = Some(max_r);
                        } else if let Some((max_rows, _)) = self.context.sheet_bounds(sheet_name) {
                            er = Some(max_rows);
                        }
                    }
                    if er.is_some() && sr.is_none() {
                        // Open start: anchor at row 1
                        sr = Some(1);
                    }
                    if sc.is_some() && ec.is_none() {
                        let srv = sr.unwrap_or(1);
                        let erv = er.unwrap_or(srv);
                        if let Some((_, max_c)) =
                            self.context.used_cols_for_rows(sheet_name, srv, erv)
                        {
                            ec = Some(max_c);
                        } else if let Some((_, max_cols)) = self.context.sheet_bounds(sheet_name) {
                            ec = Some(max_cols);
                        }
                    }
                    if ec.is_some() && sc.is_none() {
                        // Open start: anchor at column 1
                        sc = Some(1);
                    }

                    let sr = sr.unwrap_or(1);
                    let sc = sc.unwrap_or(1);
                    let er = er.unwrap_or(sr.saturating_sub(1));
                    let ec = ec.unwrap_or(sc.saturating_sub(1));
                    if er < sr || ec < sc {
                        return Some((0, 0));
                    }
                    Some((er.saturating_sub(sr) + 1, ec.saturating_sub(sc) + 1))
                }
                RT::Cell { .. } => Some((1, 1)),
                _ => None,
            }
        };
        let fn_lookup = |ns: &str, name: &str| self.context.get_function(ns, name);

        let mut planner = crate::planner::Planner::new(crate::planner::PlanConfig::default())
            .with_range_probe(&range_probe)
            .with_function_lookup(&fn_lookup);
        let plan = planner.plan(node);
        self.eval_with_plan(node, &plan.root)
    }

    fn eval_tree_uncached(
        &self,
        node: &ASTNode,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        match &node.node_type {
            ASTNodeType::Literal(v) => Ok(crate::traits::CalcValue::Scalar(v.clone())),
            ASTNodeType::Reference { reference, .. } => self.eval_ast_reference_to_calc(reference),
            ASTNodeType::UnaryOp { op, expr } => self
                .eval_unary(op, expr)
                .map(crate::traits::CalcValue::Scalar),
            ASTNodeType::BinaryOp { op, left, right } => self
                .eval_binary(op, left, right)
                .map(crate::traits::CalcValue::Scalar),
            ASTNodeType::Function { name, args } => self.eval_function_to_calc(name, args),
            ASTNodeType::Call { callee, args } => self.eval_call_to_calc(callee, args),
            ASTNodeType::Array(rows) => self.eval_array_literal_to_calc(rows),
        }
    }

    fn eval_with_plan(
        &self,
        node: &ASTNode,
        plan_node: &crate::planner::PlanNode,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        match &node.node_type {
            ASTNodeType::Literal(v) => Ok(crate::traits::CalcValue::Scalar(v.clone())),
            ASTNodeType::Reference { reference, .. } => self.eval_ast_reference_to_calc(reference),
            ASTNodeType::UnaryOp { op, expr } => {
                // For now, reuse existing unary implementation (which recurses).
                // In a later phase, we can map plan_node.children[0].
                self.eval_unary(op, expr)
                    .map(crate::traits::CalcValue::Scalar)
            }
            ASTNodeType::BinaryOp { op, left, right } => self
                .eval_binary(op, left, right)
                .map(crate::traits::CalcValue::Scalar),
            ASTNodeType::Function { name, args } => {
                let strategy = plan_node.strategy;
                if let Some(fun) = self.context.get_function("", name) {
                    use crate::function::FnCaps;
                    use crate::planner::ExecStrategy;
                    let caps = fun.caps();

                    // Short-circuit or volatile: always sequential
                    if caps.contains(FnCaps::SHORT_CIRCUIT) || caps.contains(FnCaps::VOLATILE) {
                        return self.eval_function_to_calc(name, args);
                    }

                    // Windowed/chunked strategies are handled by the unified `eval()` path.

                    // Arg-parallel: prewarm subexpressions and then dispatch
                    if matches!(strategy, ExecStrategy::ArgParallel)
                        && caps.contains(FnCaps::PARALLEL_ARGS)
                    {
                        // Sequential prewarm of subexpressions (safe without Sync bounds)
                        for arg in args {
                            match &arg.node_type {
                                ASTNodeType::Reference { reference, .. } => {
                                    if let Ok(reference) = self.effective_reference(reference) {
                                        let _ = self
                                            .context
                                            .resolve_range_view(&reference, self.current_sheet);
                                    }
                                }
                                _ => {
                                    let _ = self.evaluate_ast(arg);
                                }
                            }
                        }
                        return self.eval_function_to_calc(name, args);
                    }

                    // Default path
                    return self.eval_function_to_calc(name, args);
                }
                self.eval_function_to_calc(name, args)
            }
            ASTNodeType::Call { callee, args } => self.eval_call_to_calc(callee, args),
            ASTNodeType::Array(rows) => self.eval_array_literal_to_calc(rows),
        }
    }

    /* ===================  reference  =================== */
    fn eval_ast_reference_to_calc(
        &self,
        reference: &ReferenceType,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        if !self.local_env.is_empty() {
            let reference = self.effective_reference(reference)?;
            if let Some(local) = self.resolve_local_reference(&reference) {
                return Ok(local);
            }
            return self.eval_reference_to_calc(&reference);
        }

        if let ReferenceType::Cell {
            sheet,
            row,
            col,
            row_abs,
            col_abs,
        } = reference
        {
            let row = shift_axis_for_offset(*row, self.reference_row_delta, *row_abs)?;
            let col = shift_axis_for_offset(*col, self.reference_col_delta, *col_abs)?;
            return Ok(crate::traits::CalcValue::Scalar(
                self.context.resolve_cell_reference_value(
                    sheet.as_deref(),
                    row,
                    col,
                    self.current_sheet,
                )?,
            ));
        }

        let reference = self.effective_reference(reference)?;
        self.eval_reference_to_calc(&reference)
    }

    fn eval_reference_to_calc(
        &self,
        reference: &ReferenceType,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        // A lambda-valued defined name used as a VALUE (`MAP(A1:A3,Dbl)`, `LET(f,Dbl,f(3))`) is
        // the closure itself; the graph's cached literal for it can only be `#CALC!`.
        if let ReferenceType::NamedRange(name) = reference {
            if let Some(callable) = self.resolve_named_callable(name) {
                return Ok(crate::traits::CalcValue::Callable(callable));
            }
            // `_xleta.SUM` (how a file stores a function passed as a value) is always the function.
            if let Some(callable) = self.eta_callable(name, true) {
                return Ok(crate::traits::CalcValue::Callable(callable));
            }
        }
        if let ReferenceType::Cell {
            sheet, row, col, ..
        } = reference
        {
            return Ok(crate::traits::CalcValue::Scalar(
                self.context.resolve_cell_reference_value(
                    sheet.as_deref(),
                    *row,
                    *col,
                    self.current_sheet,
                )?,
            ));
        }

        let lowered = self.lower_structured_table_ref(reference, self.current_sheet)?;
        let target = lowered.as_ref().unwrap_or(reference);
        let view = match self.context.resolve_range_view(target, self.current_sheet) {
            Ok(view) => view,
            // A defined name that does not resolve is Excel's `#NAME?` *value*, not a
            // failure of the formula: `=ISERROR(FOO)` is TRUE, `=IFERROR(FOO,1)` is 1 and
            // `=ERROR.TYPE(FOO)` is 5. Surfacing it as `Err` would bypass every
            // argument-level handler. Cancellation is the one genuine abort.
            Err(e)
                if matches!(target, ReferenceType::NamedRange(_))
                    && e.kind != ExcelErrorKind::Cancelled =>
            {
                // The dot-field operator over a cell (`A1.Price`) that nothing resolved: no linked
                // data type, so Excel's `#FIELD!`.
                if e.kind == ExcelErrorKind::Name
                    && let ReferenceType::NamedRange(name) = target
                    && formualizer_parse::parser::split_field_access(name).is_some()
                {
                    return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                        ExcelError::new(ExcelErrorKind::Field)
                            .with_message(format!("{name}: the value has no linked data type")),
                    )));
                }
                // A bare built-in name that is not a defined name (`BYROW(r,SUM)`) is the function
                // itself — Excel's eta-reduced lambda.
                if e.kind == ExcelErrorKind::Name
                    && let ReferenceType::NamedRange(name) = target
                    && let Some(callable) = self.eta_callable(name, false)
                {
                    return Ok(crate::traits::CalcValue::Callable(callable));
                }
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e)));
            }
            Err(e) => return Err(e),
        };
        let view = view.with_cancel_token(self.context.cancellation_token());
        Ok(crate::traits::CalcValue::Range(view))
    }

    fn eval_reference(&self, reference: &ReferenceType) -> Result<LiteralValue, ExcelError> {
        self.eval_reference_to_calc(reference)
            .map(|cv| cv.into_literal())
    }

    /* ===================  unary ops  =================== */
    fn eval_unary(&self, op: &str, expr: &ASTNode) -> Result<LiteralValue, ExcelError> {
        if op == "#" {
            let anchor = self.evaluate_ast_as_reference(expr)?;
            let spill = self.spill_range_of_anchor_reference(&anchor)?;
            return Ok(self.eval_reference_to_calc(&spill)?.into_literal());
        }
        if op == "@" {
            let reference = self.evaluate_ast_as_reference(expr);
            if let Some(v) = self.implicit_intersection_from_reference(reference) {
                return Ok(v);
            }
            let cv = self.evaluate_ast(expr)?;
            return Ok(self.eval_implicit_intersection_calc(cv));
        }

        let v = self.evaluate_ast(expr)?.into_literal();
        match v {
            LiteralValue::Array(arr) => {
                self.map_array(arr, |cell| self.eval_unary_scalar(op, cell))
            }
            other => self.eval_unary_scalar(op, other),
        }
    }

    fn eval_unary_scalar(&self, op: &str, v: LiteralValue) -> Result<LiteralValue, ExcelError> {
        match op {
            // Excel/LibreOffice treat unary `+` as a pass-through (identity) operator,
            // not as a numeric coercion. `=+"2014F"` returns the text "2014F"; only the
            // unary `-` form coerces operands to numbers. The `=+A1` idiom is common in
            // finance models (Lotus 1-2-3 carry-over) and must preserve text labels.
            "+" => Ok(v),
            "-" => self.apply_number_unary(v, |n| -n),
            "%" => self.apply_number_unary(v, |n| n / 100.0),
            _ => {
                Err(ExcelError::new(ExcelErrorKind::NImpl).with_message(format!("Unary op '{op}'")))
            }
        }
    }

    fn eval_implicit_intersection_calc(&self, cv: crate::traits::CalcValue<'a>) -> LiteralValue {
        let (cur_r0, cur_c0) = match self.current_cell {
            Some(cell) => (cell.coord.row() as usize, cell.coord.col() as usize),
            None => (0usize, 0usize),
        };

        match cv {
            crate::traits::CalcValue::Scalar(v) => match v {
                LiteralValue::Array(arr) => {
                    if arr.is_empty() || arr.first().map(|r| r.is_empty()).unwrap_or(true) {
                        return LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value));
                    }
                    arr[0][0].clone()
                }
                other => other,
            },
            crate::traits::CalcValue::Range(rv) => {
                if rv.is_empty() {
                    return LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value));
                }

                // Array results (array literals and many dynamic-array functions) are materialized
                // into an owned RangeView with a temporary backing sheet ("__tmp").
                // For explicit @, interpret these as anchored at the formula cell and select the
                // top-left element.
                if rv.sheet_name() == "__tmp" {
                    return rv.get_cell(0, 0);
                }

                if let Some(v) = rv.as_1x1() {
                    return v;
                }

                let (rows, cols) = rv.dims();
                let sr = rv.start_row();
                let sc = rv.start_col();
                let er = rv.end_row();
                let ec = rv.end_col();

                // Excel-compatible implicit intersection (simplified):
                // - Nx1: pick by row
                // - 1xM: pick by column
                // - NxM: pick by (row,col)
                if cols == 1 {
                    if cur_r0 < sr || cur_r0 > er {
                        return LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value));
                    }
                    let rel_r = cur_r0 - sr;
                    return rv.get_cell(rel_r, 0);
                }

                if rows == 1 {
                    if cur_c0 < sc || cur_c0 > ec {
                        return LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value));
                    }
                    let rel_c = cur_c0 - sc;
                    return rv.get_cell(0, rel_c);
                }

                if cur_r0 < sr || cur_r0 > er || cur_c0 < sc || cur_c0 > ec {
                    return LiteralValue::Error(ExcelError::new(ExcelErrorKind::Value));
                }
                let rel_r = cur_r0 - sr;
                let rel_c = cur_c0 - sc;
                rv.get_cell(rel_r, rel_c)
            }
            crate::traits::CalcValue::Callable(_) => LiteralValue::Error(
                ExcelError::new(ExcelErrorKind::Calc).with_message("LAMBDA value must be invoked"),
            ),
        }
    }

    /// The cell `@reference` reads: the one of the reference on the formula's row or column.
    /// The reference's own bounds decide, not its used cells: an open side (`A:A`) runs to the
    /// edge of the grid, and an empty cell stays blank. `None` where the operand is no
    /// reference to a rectangle; its value is intersected then.
    fn implicit_intersection_from_reference(
        &self,
        reference: Result<ReferenceType, ExcelError>,
    ) -> Option<LiteralValue> {
        let reference = match reference.ok()? {
            ReferenceType::NamedRange(name) => {
                self.context.named_reference(&name, self.current_sheet)?
            }
            reference => reference,
        };
        let reference = self.concrete_reference_for_set_op(&reference).ok()?;
        let current = self.current_cell.map_or((1, 1), |cell| {
            (
                cell.coord.row().saturating_add(1),
                cell.coord.col().saturating_add(1),
            )
        });
        // The same pick as the function spelling `SINGLE(range)`: a file stores `@` as
        // `_xlfn.SINGLE`, so the two must never drift.
        let pick = crate::builtins::reference_fns::implicit_intersection_pick(&reference, current)?;
        let value = pick.and_then(|(sheet, row, col)| {
            self.context
                .resolve_cell_reference_value(sheet, row, col, self.current_sheet)
        });
        Some(value.unwrap_or_else(LiteralValue::Error))
    }

    /// Excel's lenient text→number coercion for operators: locale-aware numeric text and
    /// date/time text, with year-less dates (`"1/2"`) taken in the evaluation clock's year. Date
    /// text lands on the workbook's date system: in a 1904 workbook `"1/1/2024"+0` is 43830, and a
    /// date before 1904-01-01 has no serial there (`#VALUE!`, as Excel returns).
    pub(crate) fn lenient_number(&self, v: &LiteralValue) -> Result<f64, ExcelError> {
        let locale = self.context.locale();
        let LiteralValue::Text(text) = v else {
            return crate::coercion::to_number_lenient_with_clock(v, &locale, self.context.clock());
        };
        locale
            .parse_number_invariant(text)
            .or_else(|| {
                crate::coercion::parse_date_time_text_in_system(
                    text,
                    self.context.clock(),
                    self.context.date_system(),
                )
            })
            .ok_or_else(|| {
                ExcelError::new(ExcelErrorKind::Value)
                    .with_message(format!("Cannot convert '{text}' to number"))
            })
    }

    fn apply_number_unary<F>(&self, v: LiteralValue, f: F) -> Result<LiteralValue, ExcelError>
    where
        F: Fn(f64) -> f64,
    {
        match self.lenient_number(&v) {
            Ok(n) => match crate::coercion::sanitize_numeric(f(n)) {
                Ok(n2) => Ok(LiteralValue::Number(n2)),
                Err(e) => Ok(LiteralValue::Error(e)),
            },
            Err(e) => Ok(LiteralValue::Error(e)),
        }
    }

    /* ===================  binary ops  =================== */
    fn eval_binary(
        &self,
        op: &str,
        left: &ASTNode,
        right: &ASTNode,
    ) -> Result<LiteralValue, ExcelError> {
        // Reference set operators: intersection yields a reference (read like any range),
        // union stacks its areas for the consuming aggregate.
        if op == " " {
            let intersection = self
                .set_operand_reference(left)
                .and_then(|lref| Ok((lref, self.set_operand_reference(right)?)))
                .and_then(|(lref, rref)| self.intersect_reference_operands(&lref, &rref));
            return match intersection {
                Ok(reference) => Ok(self.eval_reference_to_calc(&reference)?.into_literal()),
                Err(e) => Ok(LiteralValue::Error(e)),
            };
        }
        if op == "," {
            // See `evaluate_union_argument`: a union is only legal as a function argument.
            return Ok(LiteralValue::Error(multi_area_value_error()));
        }

        if op != ":" {
            // A value-operator chain is as deep as it is long (`A1+A2+…`, left-associative): walk
            // its left spine with a loop, folding left to right (FX-02). The spine stops at the
            // first operand that is not itself a value operation.
            let mut spine: Vec<(&str, &ASTNode)> = vec![(op, right)];
            let mut cur = left;
            while let ASTNodeType::BinaryOp { op, left, right } = &cur.node_type {
                if matches!(op.as_str(), ":" | " " | ",") {
                    break;
                }
                spine.push((op, right));
                cur = left;
            }
            let mut acc = self.evaluate_ast(cur)?.into_literal();
            for (op, right) in spine.into_iter().rev() {
                let r_val = self.evaluate_ast(right)?.into_literal();
                acc = self.apply_value_binary_op(op, acc, r_val)?;
            }
            return Ok(acc);
        }

        let l_val = self.evaluate_ast(left)?.into_literal();
        let r_val = self.evaluate_ast(right)?.into_literal();

        match op {
            ":" => {
                // Compute a combined reference; in value context return #REF! for now.
                let lref = self.range_end_of_ast(left)?;
                let rref = self.range_end_of_ast(right)?;
                match self.range_reference_operands(&lref, &rref) {
                    Ok(_r) => Err(ExcelError::new(ExcelErrorKind::Ref).with_message(
                        "Reference produced by ':' cannot be used directly as a value",
                    )),
                    Err(e) => Ok(LiteralValue::Error(e)),
                }
            }
            _ => {
                Err(ExcelError::new(ExcelErrorKind::NImpl)
                    .with_message(format!("Binary op '{op}'")))
            }
        }
    }

    /// One value operator applied to its evaluated operands (`+ - * / ^ &` and the comparisons).
    fn apply_value_binary_op(
        &self,
        op: &str,
        left: LiteralValue,
        right: LiteralValue,
    ) -> Result<LiteralValue, ExcelError> {
        match op {
            "=" | "<>" | ">" | "<" | ">=" | "<=" => self.compare(op, left, right),
            "+" => self.add_sub_date_aware(AddSub::Add, LastStep::AsItCame, left, right),
            "-" => self.add_sub_date_aware(AddSub::Subtract, LastStep::AsItCame, left, right),
            "*" => self.numeric_binary(left, right, |a, b| a * b),
            "/" => self.divide(left, right),
            "^" => self.power(left, right),
            "&" => self.concat(left, right),
            _ => {
                Err(ExcelError::new(ExcelErrorKind::NImpl)
                    .with_message(format!("Binary op '{op}'")))
            }
        }
    }

    fn add_sub_date_aware(
        &self,
        op: AddSub,
        last: LastStep,
        left: LiteralValue,
        right: LiteralValue,
    ) -> Result<LiteralValue, ExcelError> {
        let work_out = |l: f64, r: f64| -> f64 {
            let r = match op {
                AddSub::Add => r,
                AddSub::Subtract => -r,
            };
            match last {
                LastStep::Settled => crate::adding::settled(l, r),
                LastStep::AsItCame => l + r,
            }
        };

        self.broadcast_apply(left, right, |l, r| {
            use LiteralValue::*;

            let date_system = self.context.date_system();

            let date_like_serial = |v: &LiteralValue| -> Option<f64> {
                match v {
                    Date(d) => Some(crate::builtins::datetime::date_to_serial_for(
                        date_system,
                        d,
                    )),
                    DateTime(dt) => Some(crate::builtins::datetime::datetime_to_serial_for(
                        date_system,
                        dt,
                    )),
                    _ => None,
                }
            };

            let to_num = |v: &LiteralValue| -> Result<f64, ExcelError> { self.lenient_number(v) };

            let serial_to_literal = |serial: f64| -> LiteralValue {
                match crate::coercion::sanitize_numeric(serial) {
                    Ok(serial) => {
                        match crate::builtins::datetime::serial_to_datetime_for(date_system, serial)
                        {
                            Ok(dt) => {
                                if dt.time() == chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap() {
                                    Date(dt.date())
                                } else {
                                    DateTime(dt)
                                }
                            }
                            Err(e) => Error(e),
                        }
                    }
                    Err(e) => Error(e),
                }
            };

            // Date +/- number => date (propagate temporal tag)
            if let Some(ls) = date_like_serial(&l) {
                // Date - Date => numeric day delta (Excel-compatible)
                if op == AddSub::Subtract
                    && let Some(rs) = date_like_serial(&r)
                {
                    return Ok(Number(work_out(ls, rs)));
                }
                return Ok(serial_to_literal(work_out(ls, to_num(&r)?)));
            }

            // Number + Date => date (commutative)
            if op == AddSub::Add
                && let Some(rs) = date_like_serial(&r)
            {
                return Ok(serial_to_literal(work_out(to_num(&l)?, rs)));
            }

            // Fallback: regular numeric operation
            self.numeric_binary(l, r, work_out)
        })
    }

    /* ===================  function calls  =================== */
    /// Immediate invocation of a callable expression: `LAMBDA(x,x*2)(3)` or
    /// `LET(f,LAMBDA(x,x+1),f)(41)`. The callee must evaluate to a `LAMBDA`
    /// value; arguments are evaluated eagerly (ranges arrive as arrays).
    pub(crate) fn eval_call_to_calc(
        &self,
        callee: &ASTNode,
        args: &[ASTNode],
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let callable = match self.evaluate_ast(callee)? {
            crate::traits::CalcValue::Callable(c) => c,
            crate::traits::CalcValue::Scalar(LiteralValue::Error(e)) => {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e)));
            }
            _ => {
                return Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
                    ExcelError::new(ExcelErrorKind::Value)
                        .with_message("Only a LAMBDA value can be invoked"),
                )));
            }
        };
        let mut eval_args = Vec::with_capacity(args.len());
        for arg in without_trailing_omitted(args) {
            eval_args.push(self.evaluate_ast(arg)?);
        }
        callable.invoke_with(self, eval_args)
    }

    /// A worksheet function that fails with an Excel error has *produced* that error: in
    /// Excel `=ISERROR(VLOOKUP(1,FOO,1,FALSE))` is TRUE and `=IF(ISERROR(SUMIF(FOO,1)),1,2)`
    /// is 1 — the idiom every pre-IFERROR workbook uses. Builtins reach such errors through
    /// `?` on `ArgumentHandle::range_view()`/`resolve_range_view` (an undefined name, a
    /// `#REF!` reference), which would otherwise bypass every argument-level handler and
    /// make IS* disagree with IFERROR on the same expression. Cancellation is the one
    /// genuine abort.
    /// Every function result passes through here: an evaluation error becomes an error
    /// *value* (Excel has no exceptions), and a non-finite number becomes `#NUM!`.
    ///
    /// Excel has no infinity or NaN — any function whose result overflows a double is
    /// `#NUM!` (`EXP(710)`, `FACTDOUBLE(301)`, `COMBIN(1030,515)`, `SUMSQ(1E200,1E200)`,
    /// `PRODUCT(1E200,1E200)`, `POWER(10,400)`). The operators already guard through
    /// `sanitize_numeric`; guarding once at the dispatch boundary covers every builtin and
    /// host function without each implementation having to remember it, so `ISNUMBER`,
    /// `IFERROR`, `TEXT` and the cell writers never see an `inf`.
    fn function_error_as_value(
        &self,
        result: Result<crate::traits::CalcValue<'a>, ExcelError>,
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        match result {
            Err(e) if e.kind != ExcelErrorKind::Cancelled => {
                Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(e)))
            }
            Ok(cv) => Ok(self.finite_function_result(cv)),
            other => other,
        }
    }

    fn finite_function_result(
        &self,
        cv: crate::traits::CalcValue<'a>,
    ) -> crate::traits::CalcValue<'a> {
        use crate::traits::CalcValue;
        // A non-finite number is `#NUM!`, and minus zero is 0; text past Excel's 32,767-character
        // cell limit is `#VALUE!` (CONCAT, TEXTJOIN, SUBSTITUTE, … — "Excel specifications and
        // limits").
        fn is_none_of_excels(v: &LiteralValue) -> bool {
            match v {
                LiteralValue::Number(n) => !n.is_finite() || (*n == 0.0 && n.is_sign_negative()),
                LiteralValue::Text(s) => crate::coercion::text_exceeds_cell_limit(s),
                _ => false,
            }
        }
        fn to_excels(v: &mut LiteralValue) {
            match v {
                LiteralValue::Number(n) if !n.is_finite() => {
                    *v = LiteralValue::Error(ExcelError::new_num());
                }
                LiteralValue::Number(n) => *n = crate::coercion::without_minus_zero(*n),
                LiteralValue::Text(s) if crate::coercion::text_exceeds_cell_limit(s) => {
                    *v = LiteralValue::Error(ExcelError::new_value());
                }
                _ => {}
            }
        }
        match cv {
            CalcValue::Scalar(LiteralValue::Number(n)) if !n.is_finite() => {
                CalcValue::Scalar(LiteralValue::Error(ExcelError::new_num()))
            }
            CalcValue::Scalar(LiteralValue::Number(n)) => {
                CalcValue::Scalar(LiteralValue::Number(crate::coercion::without_minus_zero(n)))
            }
            CalcValue::Scalar(LiteralValue::Text(s))
                if crate::coercion::text_exceeds_cell_limit(&s) =>
            {
                CalcValue::Scalar(LiteralValue::Error(ExcelError::new_value()))
            }
            CalcValue::Scalar(LiteralValue::Array(mut rows)) => {
                for v in rows.iter_mut().flat_map(|r| r.iter_mut()) {
                    to_excels(v);
                }
                CalcValue::Scalar(LiteralValue::Array(rows))
            }
            // A borrowed range is a reference into the sheet (`INDEX`, `OFFSET`, `CHOOSE`
            // over ranges): its cells were sanitized when they were computed, and scanning
            // it would cost a full read of a range the function never materialized.
            CalcValue::Range(rv) if rv.is_owned() => {
                let mut dirty = false;
                let _ = rv.for_each_stored_cell(&mut |v| {
                    if is_none_of_excels(v) {
                        dirty = true;
                        return Err(ExcelError::new_num());
                    }
                    Ok(())
                });
                if !dirty {
                    return CalcValue::Range(rv);
                }
                let (rows, _) = rv.dims();
                let mut data = Vec::with_capacity(rows);
                let _ = rv.for_each_row(&mut |row| {
                    let mut row = row.to_vec();
                    row.iter_mut().for_each(to_excels);
                    data.push(row);
                    Ok(())
                });
                CalcValue::Range(crate::engine::range_view::RangeView::from_owned_rows(
                    data,
                    self.context.date_system(),
                ))
            }
            other => other,
        }
    }

    fn eval_function_to_calc(
        &self,
        name: &str,
        args: &[ASTNode],
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        if let Some(fun) = self.context.get_function("", name) {
            let handles: Vec<ArgumentHandle> =
                args.iter().map(|n| ArgumentHandle::new(n, self)).collect();
            // Use the function's built-in dispatch method with a narrow FunctionContext
            let fctx = DefaultFunctionContext::new_with_sheet(
                self.context,
                self.current_cell,
                self.current_sheet,
            );
            return self.function_error_as_value(fun.dispatch(&handles, &fctx));
        }

        if let Some(callable) = self
            .resolve_local_callable(name)
            .or_else(|| self.resolve_named_callable(name))
        {
            let mut eval_args = Vec::with_capacity(args.len());
            for arg in without_trailing_omitted(args) {
                eval_args.push(self.evaluate_ast(arg)?);
            }
            return callable.invoke_with(self, eval_args);
        }

        // Include the function name in the error message for better debugging
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Error(
            ExcelError::new(ExcelErrorKind::Name).with_message(format!("Unknown function: {name}")),
        )))
    }

    fn eval_function(&self, name: &str, args: &[ASTNode]) -> Result<LiteralValue, ExcelError> {
        self.eval_function_to_calc(name, args)
            .map(|cv| cv.into_literal())
    }

    pub fn function_context(&self, cell_ref: Option<&CellRef>) -> DefaultFunctionContext<'_> {
        DefaultFunctionContext::new_with_sheet(self.context, cell_ref.cloned(), self.current_sheet)
    }

    /* ===================  array literal  =================== */
    fn eval_array_literal_to_calc(
        &self,
        rows: &[Vec<ASTNode>],
    ) -> Result<crate::traits::CalcValue<'a>, ExcelError> {
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut r = Vec::with_capacity(row.len());
            for cell in row {
                r.push(self.evaluate_ast(cell)?.into_literal());
            }
            out.push(r);
        }
        Ok(crate::traits::CalcValue::Range(
            crate::engine::range_view::RangeView::from_owned_rows(out, self.context.date_system()),
        ))
    }

    fn eval_array_literal(&self, rows: &[Vec<ASTNode>]) -> Result<LiteralValue, ExcelError> {
        self.eval_array_literal_to_calc(rows)
            .map(|cv| cv.into_literal())
    }

    /* ===================  helpers  =================== */
    fn numeric_binary<F>(
        &self,
        left: LiteralValue,
        right: LiteralValue,
        f: F,
    ) -> Result<LiteralValue, ExcelError>
    where
        F: Fn(f64, f64) -> f64 + Copy,
    {
        self.broadcast_apply(left, right, |l, r| {
            let a = self.lenient_number(&l);
            let b = self.lenient_number(&r);
            match (a, b) {
                (Ok(a), Ok(b)) => match crate::coercion::sanitize_numeric(f(a, b)) {
                    Ok(n2) => Ok(LiteralValue::Number(n2)),
                    Err(e) => Ok(LiteralValue::Error(e)),
                },
                (Err(e), _) | (_, Err(e)) => Ok(LiteralValue::Error(e)),
            }
        })
    }

    /// `&` lifts over arrays element-wise (`A1:A3&"x"` spills `10x,20x,30x`) and
    /// propagates an error operand instead of concatenating its text.
    fn concat(&self, left: LiteralValue, right: LiteralValue) -> Result<LiteralValue, ExcelError> {
        self.broadcast_apply(left, right, |l, r| {
            if let LiteralValue::Error(e) = l {
                return Ok(LiteralValue::Error(e));
            }
            if let LiteralValue::Error(e) = r {
                return Ok(LiteralValue::Error(e));
            }
            let text = format!(
                "{}{}",
                crate::coercion::to_text_invariant(&l),
                crate::coercion::to_text_invariant(&r)
            );
            if crate::coercion::text_exceeds_cell_limit(&text) {
                return Ok(LiteralValue::Error(ExcelError::new_value()));
            }
            Ok(LiteralValue::Text(text))
        })
    }

    fn divide(&self, left: LiteralValue, right: LiteralValue) -> Result<LiteralValue, ExcelError> {
        self.broadcast_apply(left, right, |l, r| {
            let ln = self.lenient_number(&l);
            let rn = self.lenient_number(&r);
            let (a, b) = match (ln, rn) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => return Ok(LiteralValue::Error(e)),
            };
            if b == 0.0 {
                return Ok(LiteralValue::Error(ExcelError::from_error_string(
                    "#DIV/0!",
                )));
            }
            match crate::coercion::sanitize_numeric(a / b) {
                Ok(n) => Ok(LiteralValue::Number(n)),
                Err(e) => Ok(LiteralValue::Error(e)),
            }
        })
    }

    fn power(&self, left: LiteralValue, right: LiteralValue) -> Result<LiteralValue, ExcelError> {
        self.broadcast_apply(left, right, |l, r| {
            let ln = self.lenient_number(&l);
            let rn = self.lenient_number(&r);
            let (a, b) = match (ln, rn) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => return Ok(LiteralValue::Error(e)),
            };
            // Excel domain: negative base with non-integer exponent -> #NUM!,
            // 0^0 -> #NUM!, 0 to a negative power -> #DIV/0!
            if a < 0.0 && b.fract() != 0.0 {
                return Ok(LiteralValue::Error(ExcelError::new_num()));
            }
            if a == 0.0 && b == 0.0 {
                return Ok(LiteralValue::Error(ExcelError::new_num()));
            }
            if a == 0.0 && b < 0.0 {
                return Ok(LiteralValue::Error(ExcelError::new_div()));
            }
            match crate::coercion::sanitize_numeric(a.powf(b)) {
                Ok(n) => Ok(LiteralValue::Number(n)),
                Err(e) => Ok(LiteralValue::Error(e)),
            }
        })
    }

    fn map_array<F>(&self, arr: Vec<Vec<LiteralValue>>, f: F) -> Result<LiteralValue, ExcelError>
    where
        F: Fn(LiteralValue) -> Result<LiteralValue, ExcelError>,
    {
        let mut arr = arr;
        for cell in arr.iter_mut().flatten() {
            let value = std::mem::replace(cell, LiteralValue::Empty);
            *cell = f(value).unwrap_or_else(LiteralValue::Error);
        }
        Ok(LiteralValue::Array(arr))
    }

    fn combine_arrays<F>(
        &self,
        mut l: Vec<Vec<LiteralValue>>,
        r: Vec<Vec<LiteralValue>>,
        f: F,
    ) -> Result<LiteralValue, ExcelError>
    where
        F: Fn(LiteralValue, LiteralValue) -> Result<LiteralValue, ExcelError> + Copy,
    {
        // Excel operator broadcasting: a dimension of 1 stretches; when both operands
        // are wider than 1 the result takes the larger extent and the cells the shorter
        // operand does not reach evaluate to #N/A (`{1;2;3}+{1;2}` → `{2;4;#N/A}`).
        let l_shape = (l.len(), l.first().map(|r| r.len()).unwrap_or(0));
        let r_shape = (r.len(), r.first().map(|r| r.len()).unwrap_or(0));
        let dim = |a: usize, b: usize| {
            if a == 1 {
                b
            } else if b == 1 {
                a
            } else {
                a.max(b)
            }
        };
        let target = (dim(l_shape.0, r_shape.0), dim(l_shape.1, r_shape.1));
        let one = |v: LiteralValue, w: LiteralValue| f(v, w).unwrap_or_else(LiteralValue::Error);
        let full = |a: &[Vec<LiteralValue>]| a.iter().all(|row| row.len() == target.1);
        if l_shape == r_shape && full(&l) && full(&r) {
            // The result takes the left operand's place.
            for (l, r) in l.iter_mut().zip(r) {
                for (v, w) in l.iter_mut().zip(r) {
                    *v = one(std::mem::replace(v, LiteralValue::Empty), w);
                }
            }
            return Ok(LiteralValue::Array(l));
        }
        crate::array_size::check_held(&[l_shape, r_shape], target)?;

        let mut out = Vec::with_capacity(target.0);
        for i in 0..target.0 {
            let mut row = Vec::with_capacity(target.1);
            for j in 0..target.1 {
                let (li, lj) = project_index((i, j), l_shape);
                let (ri, rj) = project_index((i, j), r_shape);
                let (lv, rv) = match (
                    l.get(li).and_then(|r| r.get(lj)),
                    r.get(ri).and_then(|r| r.get(rj)),
                ) {
                    (Some(lv), Some(rv)) => (lv.clone(), rv.clone()),
                    _ => {
                        row.push(LiteralValue::Error(ExcelError::new(ExcelErrorKind::Na)));
                        continue;
                    }
                };
                row.push(match f(lv, rv) {
                    Ok(v) => v,
                    Err(e) => LiteralValue::Error(e),
                });
            }
            out.push(row);
        }
        Ok(LiteralValue::Array(out))
    }

    fn broadcast_apply<F>(
        &self,
        left: LiteralValue,
        right: LiteralValue,
        f: F,
    ) -> Result<LiteralValue, ExcelError>
    where
        F: Fn(LiteralValue, LiteralValue) -> Result<LiteralValue, ExcelError> + Copy,
    {
        use LiteralValue::*;
        match (left, right) {
            (Array(l), Array(r)) => self.combine_arrays(l, r, f),
            // One value against every value of the array, which the result takes the place of.
            (Array(arr), v) => self.map_array(arr, |cell| f(cell, v.clone())),
            (v, Array(arr)) => self.map_array(arr, |cell| f(v.clone(), cell)),
            (l, r) => f(l, r),
        }
    }

    /* ---------- coercion helpers ---------- */
    fn coerce_text(&self, v: &LiteralValue) -> String {
        coercion::to_text_invariant(v)
    }

    /* ---------- comparison ---------- */
    fn compare(
        &self,
        op: &str,
        left: LiteralValue,
        right: LiteralValue,
    ) -> Result<LiteralValue, ExcelError> {
        use LiteralValue::*;
        if matches!(left, Error(_)) {
            return Ok(left);
        }
        if matches!(right, Error(_)) {
            return Ok(right);
        }

        // arrays: element‑wise with broadcasting
        match (left, right) {
            (Array(l), Array(r)) => self.combine_arrays(l, r, |a, b| self.compare(op, a, b)),
            (Array(arr), v) => self.broadcast_apply(Array(arr), v, |a, b| self.compare(op, a, b)),
            (v, Array(arr)) => self.broadcast_apply(v, Array(arr), |a, b| self.compare(op, a, b)),
            (l, r) => {
                // Excel never coerces across types in a comparison: a blank
                // takes the counterpart's type (0 / "" / FALSE), same-type
                // values compare by value, and mixed types compare by rank
                // (numbers < text < booleans) so `="1"=1` and `=TRUE=1` are
                // FALSE while `=TRUE>"z"` and `="a">1` are TRUE.
                let (l, r) = match (l, r) {
                    (Empty, Empty) => (Int(0), Int(0)),
                    (Empty, r) => (Self::blank_as(&r), r),
                    (l, Empty) => {
                        let blank = Self::blank_as(&l);
                        (l, blank)
                    }
                    pair => pair,
                };
                let res = match (Self::compare_rank(&l), Self::compare_rank(&r)) {
                    (Some(1), Some(1)) => {
                        // Excel compares numbers at 15 significant digits, so
                        // `=0.1+0.2=0.3` is TRUE.
                        let a = crate::coercion::to_excel_precision(
                            crate::coercion::to_number_strict(&l)?,
                        );
                        let b = crate::coercion::to_excel_precision(
                            crate::coercion::to_number_strict(&r)?,
                        );
                        self.cmp_f64(a, b, op)
                    }
                    (Some(2), Some(2)) => match (&l, &r) {
                        (Text(a), Text(b)) => self.cmp_text(a, b, op),
                        _ => unreachable!(),
                    },
                    (Some(3), Some(3)) => match (&l, &r) {
                        (Boolean(a), Boolean(b)) => {
                            self.cmp_f64(if *a { 1.0 } else { 0.0 }, if *b { 1.0 } else { 0.0 }, op)
                        }
                        _ => unreachable!(),
                    },
                    (Some(ra), Some(rb)) => self.cmp_f64(ra as f64, rb as f64, op),
                    _ => {
                        // Pending / other placeholders: keep the lenient
                        // numeric-then-text fallback.
                        let an = self.lenient_number(&l).ok();
                        let bn = self.lenient_number(&r).ok();
                        if let (Some(a), Some(b)) = (an, bn) {
                            self.cmp_f64(a, b, op)
                        } else {
                            self.cmp_text(
                                &crate::coercion::to_text_invariant(&l),
                                &crate::coercion::to_text_invariant(&r),
                                op,
                            )
                        }
                    }
                };
                Ok(LiteralValue::Boolean(res))
            }
        }
    }

    /// Excel's comparison type rank: numbers (incl. date/time serials) 1,
    /// text 2, booleans 3. `None` for values that have no Excel rank.
    fn compare_rank(v: &LiteralValue) -> Option<u8> {
        use LiteralValue::*;
        match v {
            Int(_) | Number(_) | Date(_) | DateTime(_) | Time(_) | Duration(_) => Some(1),
            Text(_) => Some(2),
            Boolean(_) => Some(3),
            _ => None,
        }
    }

    /// The value a blank cell compares as against `counterpart` (Excel: 0
    /// against numbers, "" against text, FALSE against booleans).
    fn blank_as(counterpart: &LiteralValue) -> LiteralValue {
        use LiteralValue::*;
        match counterpart {
            Text(_) => Text(String::new()),
            Boolean(_) => Boolean(false),
            _ => Int(0),
        }
    }

    fn cmp_f64(&self, a: f64, b: f64, op: &str) -> bool {
        match op {
            "=" => a == b,
            "<>" => a != b,
            ">" => a > b,
            "<" => a < b,
            ">=" => a >= b,
            "<=" => a <= b,
            _ => unreachable!(),
        }
    }
    fn cmp_text(&self, a: &str, b: &str, op: &str) -> bool {
        let loc = self.context.locale();
        let (a, b) = (loc.fold_case_invariant(a), loc.fold_case_invariant(b));
        self.cmp_f64(
            a.cmp(&b) as i32 as f64,
            0.0,
            match op {
                "=" => "=",
                "<>" => "<>",
                ">" => ">",
                "<" => "<",
                ">=" => ">=",
                "<=" => "<=",
                _ => unreachable!(),
            },
        )
    }
}

fn relocate_reference_for_offset(
    reference: &ReferenceType,
    row_delta: i64,
    col_delta: i64,
) -> Result<ReferenceType, ExcelError> {
    match reference {
        ReferenceType::Cell {
            sheet,
            row,
            col,
            row_abs,
            col_abs,
        } => Ok(ReferenceType::Cell {
            sheet: sheet.clone(),
            row: shift_axis_for_offset(*row, row_delta, *row_abs)?,
            col: shift_axis_for_offset(*col, col_delta, *col_abs)?,
            row_abs: *row_abs,
            col_abs: *col_abs,
        }),
        ReferenceType::Range {
            sheet,
            start_row,
            start_col,
            end_row,
            end_col,
            start_row_abs,
            start_col_abs,
            end_row_abs,
            end_col_abs,
        } => Ok(ReferenceType::Range {
            sheet: sheet.clone(),
            start_row: shift_optional_axis_for_offset(*start_row, row_delta, *start_row_abs)?,
            start_col: shift_optional_axis_for_offset(*start_col, col_delta, *start_col_abs)?,
            end_row: shift_optional_axis_for_offset(*end_row, row_delta, *end_row_abs)?,
            end_col: shift_optional_axis_for_offset(*end_col, col_delta, *end_col_abs)?,
            start_row_abs: *start_row_abs,
            start_col_abs: *start_col_abs,
            end_row_abs: *end_row_abs,
            end_col_abs: *end_col_abs,
        }),
        // Defined names are placement-invariant: a relocated copy of the
        // formula references the same name, resolved at evaluation time.
        ReferenceType::NamedRange(name) => Ok(ReferenceType::NamedRange(name.clone())),
        // 3-D references relocate exactly like their 2-D counterparts: the
        // sheet span is fixed, the rectangle follows the copy offset.
        ReferenceType::Cell3D {
            sheet_first,
            sheet_last,
            row,
            col,
            row_abs,
            col_abs,
        } => Ok(ReferenceType::Cell3D {
            sheet_first: sheet_first.clone(),
            sheet_last: sheet_last.clone(),
            row: shift_axis_for_offset(*row, row_delta, *row_abs)?,
            col: shift_axis_for_offset(*col, col_delta, *col_abs)?,
            row_abs: *row_abs,
            col_abs: *col_abs,
        }),
        ReferenceType::Range3D {
            sheet_first,
            sheet_last,
            start_row,
            start_col,
            end_row,
            end_col,
            start_row_abs,
            start_col_abs,
            end_row_abs,
            end_col_abs,
        } => Ok(ReferenceType::Range3D {
            sheet_first: sheet_first.clone(),
            sheet_last: sheet_last.clone(),
            start_row: shift_optional_axis_for_offset(*start_row, row_delta, *start_row_abs)?,
            start_col: shift_optional_axis_for_offset(*start_col, col_delta, *start_col_abs)?,
            end_row: shift_optional_axis_for_offset(*end_row, row_delta, *end_row_abs)?,
            end_col: shift_optional_axis_for_offset(*end_col, col_delta, *end_col_abs)?,
            start_row_abs: *start_row_abs,
            start_col_abs: *start_col_abs,
            end_row_abs: *end_row_abs,
            end_col_abs: *end_col_abs,
        }),
        ReferenceType::Table(_) | ReferenceType::External(_) => {
            Err(unsupported_reference_relocation_error())
        }
    }
}

fn shift_optional_axis_for_offset(
    value: Option<u32>,
    delta: i64,
    is_absolute: bool,
) -> Result<Option<u32>, ExcelError> {
    value
        .map(|value| shift_axis_for_offset(value, delta, is_absolute))
        .transpose()
}

fn shift_axis_for_offset(value: u32, delta: i64, is_absolute: bool) -> Result<u32, ExcelError> {
    if is_absolute {
        return Ok(value);
    }
    let shifted = i64::from(value) + delta;
    if shifted < 1 || shifted > i64::from(u32::MAX) {
        return Err(unsupported_reference_relocation_error());
    }
    Ok(shifted as u32)
}

fn unsupported_reference_relocation_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Ref)
        .with_message("Unsupported reference relocation for FormulaPlane span evaluation")
}

/// A LAMBDA call's arguments without its trailing omitted ones (`LAMBDA(x,y,…)(1,)`, `MyFn(1,)` —
/// the parser writes an empty literal for each skipped slot, and no expression evaluates to one).
/// They are not passed, so the callable binds those parameters as omitted and `ISOMITTED`
/// reports them, as Excel does.
fn without_trailing_omitted(args: &[ASTNode]) -> &[ASTNode] {
    let omitted = args
        .iter()
        .rev()
        .take_while(|a| matches!(a.node_type, ASTNodeType::Literal(LiteralValue::Empty)))
        .count();
    &args[..args.len() - omitted]
}
