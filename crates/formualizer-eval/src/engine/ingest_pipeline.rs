//! FP8 IngestPipeline: arena-native ingest parity path.
//!
//! The pipeline is intentionally side-effect-light: it interns/reuses formula AST
//! nodes in the engine arena, computes arena canonical metadata bottom-up, and
//! returns dependency-planning facts without adding graph edges or creating
//! vertices. Graph materialization remains in the existing graph code.

use crate::SheetId;
use crate::engine::arena::{
    AstNodeData, AstNodeId, AstNodeMetadata, CanonicalLabels, CompactRefType, DataStore, SheetKey,
    StringId, ValueRef,
};
use crate::engine::graph::DependencyGraph;
use crate::engine::plan::{DependencyPlan, F_HAS_NAMES, F_HAS_RANGES, F_HAS_TABLES, F_VOLATILE};
use crate::engine::sheet_registry::SheetRegistry;
use crate::engine::vertex::VertexId;
use crate::formula_plane::dependency_summary::{AnalyzerContext, function_argument_context};
use crate::formula_plane::placement::{build_template_slot_map, value_ref_slot_descriptors};
use crate::formula_plane::producer::{
    AxisProjection, DirtyProjectionRule, ProjectionFallbackReason, ReadProjection,
    SpanReadDependency, SpanReadSummary,
};
use crate::formula_plane::region_index::Region;
use crate::formula_plane::runtime::{TemplateSlotMap, ValueRefSlotDescriptor};
use crate::formula_plane::template_canonical::LiteralSlotDescriptor;
use crate::function::FnCaps;
use crate::reference::{CellRef, Coord, RangeRef, SharedRangeRef, SharedRef, SharedSheetLocator};
use crate::traits::FunctionProvider;
use formualizer_common::{ExcelError, ExcelErrorKind, LiteralValue};
use formualizer_parse::parser::{
    ASTNode, ASTNodeType, CollectPolicy, ExternalRefKind, ReferenceType, SpecialItem,
    TableReference, TableSpecifier,
};
use rustc_hash::FxHashSet;
use std::marker::PhantomData;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NamedEntryRef {
    pub(crate) vertex: VertexId,
    /// Concrete resolution target snapshot for FormulaPlane read projections.
    pub(crate) target: NamedTarget,
}

/// Snapshot of what a defined name resolves to, taken at ingest time.
///
/// Only `Cell` and `Range` definitions are FormulaPlane-supported; `Other`
/// covers Literal/Formula definitions, which fall back to legacy evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NamedTarget {
    Cell(CellRef),
    Range(RangeRef),
    Other,
}

#[derive(Clone, Debug)]
pub(crate) struct TableEntrySnapshot {
    pub(crate) name: String,
    pub(crate) range: RangeRef,
    pub(crate) header_row: bool,
    pub(crate) totals_row: bool,
    pub(crate) headers: Vec<String>,
    pub(crate) vertex: VertexId,
}

impl TableEntrySnapshot {
    fn sheet_id(&self) -> SheetId {
        self.range.start.sheet_id
    }

    fn col_index(&self, header: &str) -> Option<usize> {
        let header_key = crate::structured::table_column_key(header);
        self.headers
            .iter()
            .position(|h| crate::structured::table_column_key(h) == header_key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceEntryRef {
    pub(crate) vertex: VertexId,
}

type NameResolveFn<'a> = dyn Fn(&str, SheetId) -> Option<NamedEntryRef> + 'a;
type TableResolveFn<'a> = dyn Fn(&str) -> Option<TableEntrySnapshot> + 'a;
type TableContainingCellFn<'a> = dyn Fn(CellRef) -> Option<TableEntrySnapshot> + 'a;
type SourceResolveFn<'a> = dyn Fn(&str) -> Option<SourceEntryRef> + 'a;

pub(crate) struct NameRegistryView<'a> {
    resolve: Box<NameResolveFn<'a>>,
}

impl<'a> NameRegistryView<'a> {
    pub(crate) fn new(resolve: impl Fn(&str, SheetId) -> Option<NamedEntryRef> + 'a) -> Self {
        Self {
            resolve: Box::new(resolve),
        }
    }

    pub(crate) fn resolve(&self, name: &str, current_sheet: SheetId) -> Option<NamedEntryRef> {
        (self.resolve)(name, current_sheet)
    }
}

pub(crate) struct TableRegistryView<'a> {
    resolve: Box<TableResolveFn<'a>>,
    containing_cell: Box<TableContainingCellFn<'a>>,
}

impl<'a> TableRegistryView<'a> {
    pub(crate) fn new(
        resolve: impl Fn(&str) -> Option<TableEntrySnapshot> + 'a,
        containing_cell: impl Fn(CellRef) -> Option<TableEntrySnapshot> + 'a,
    ) -> Self {
        Self {
            resolve: Box::new(resolve),
            containing_cell: Box::new(containing_cell),
        }
    }

    pub(crate) fn resolve(&self, name: &str) -> Option<TableEntrySnapshot> {
        (self.resolve)(name)
    }

    pub(crate) fn find_containing_cell(&self, cell: CellRef) -> Option<TableEntrySnapshot> {
        (self.containing_cell)(cell)
    }
}

pub(crate) struct SourceRegistryView<'a> {
    resolve_scalar: Box<SourceResolveFn<'a>>,
    resolve_table: Box<SourceResolveFn<'a>>,
}

impl<'a> SourceRegistryView<'a> {
    pub(crate) fn new(
        resolve_scalar: impl Fn(&str) -> Option<SourceEntryRef> + 'a,
        resolve_table: impl Fn(&str) -> Option<SourceEntryRef> + 'a,
    ) -> Self {
        Self {
            resolve_scalar: Box::new(resolve_scalar),
            resolve_table: Box::new(resolve_table),
        }
    }

    pub(crate) fn resolve_scalar(&self, name: &str) -> Option<SourceEntryRef> {
        (self.resolve_scalar)(name)
    }

    pub(crate) fn resolve_table(&self, name: &str) -> Option<SourceEntryRef> {
        (self.resolve_table)(name)
    }
}

pub(crate) struct IngestPipeline<'a> {
    data_store: &'a mut DataStore,
    sheet_registry: &'a mut SheetRegistry,
    names: NameRegistryView<'a>,
    tables: TableRegistryView<'a>,
    sources: SourceRegistryView<'a>,
    function_provider: &'a dyn FunctionProvider,
    policy: CollectPolicy,
    function_semantics_enabled: bool,
}

impl<'a> IngestPipeline<'a> {
    pub(crate) fn new(
        data_store: &'a mut DataStore,
        sheet_registry: &'a mut SheetRegistry,
        names: NameRegistryView<'a>,
        tables: TableRegistryView<'a>,
        sources: SourceRegistryView<'a>,
        function_provider: &'a dyn FunctionProvider,
        policy: CollectPolicy,
    ) -> Self {
        Self {
            data_store,
            sheet_registry,
            names,
            tables,
            sources,
            function_provider,
            policy,
            function_semantics_enabled: true,
        }
    }

    pub(crate) fn enable_function_semantics(mut self) -> Self {
        self.function_semantics_enabled = true;
        self
    }

    /// Keeps `ast` in the data store, its structured references written as the ranges they stand for
    /// at `placement`, and returns it as it was kept.
    fn store_formula(
        &mut self,
        ast: FormulaAstInput<'_>,
        placement: CellRef,
    ) -> Result<(AstNodeId, ASTNode), ExcelError> {
        Ok(match ast {
            FormulaAstInput::Tree(mut tree) => {
                self.rewrite_structured_references_for_cell(&mut tree, placement)?;
                let ast_id = self.data_store.store_ast(&tree, self.sheet_registry);
                (ast_id, tree)
            }
            FormulaAstInput::RawArena(id) => {
                let needs_rewrite = self.data_store.ast_needs_structural_rewrite(id);
                if needs_rewrite {
                    let mut tree = self
                        .data_store
                        .retrieve_ast(id, self.sheet_registry)
                        .ok_or_else(missing_ast_error)?;
                    self.rewrite_structured_references_for_cell(&mut tree, placement)?;
                    let rewritten_id = self.data_store.store_ast(&tree, self.sheet_registry);
                    (rewritten_id, tree)
                } else {
                    let tree = self
                        .data_store
                        .retrieve_ast(id, self.sheet_registry)
                        .ok_or_else(missing_ast_error)?;
                    (id, tree)
                }
            }
            FormulaAstInput::_Lifetime(_) => unreachable!("marker variant is not constructible"),
        })
    }

    /// What the formula reads, and whether that or its value can change by itself.
    fn plan_dependencies(
        &mut self,
        ast: &ASTNode,
        placement: CellRef,
        dynamic: bool,
    ) -> Result<DependencyPlanRow, ExcelError> {
        let mut dep_plan = DependencyPlanRow::default();
        let mut local_scopes = Vec::new();
        self.collect_dependencies_tree(ast, placement.sheet_id, &mut dep_plan, &mut local_scopes)?;
        dep_plan.volatile = self.ast_is_volatile(ast);
        dep_plan.dynamic = dynamic;
        dep_plan.dedup_and_sort();
        Ok(dep_plan)
    }

    /// The part of [`Self::ingest_formula`] the dependency graph needs: the formula kept and its
    /// dependencies. What the formula plane alone asks of a formula (its canonical template, its
    /// read projections) costs several times as much, and a formula that goes straight to the
    /// graph has no use for it.
    pub(crate) fn plan_formula(
        &mut self,
        ast: FormulaAstInput<'_>,
        placement: CellRef,
    ) -> Result<PlannedFormula, ExcelError> {
        let (ast_id, tree) = self.store_formula(ast, placement)?;
        let dynamic = self.function_semantics_enabled && self.ast_is_dynamic(&tree);
        let dep_plan = self.plan_dependencies(&tree, placement, dynamic)?;
        Ok(PlannedFormula {
            ast_id,
            placement,
            dep_plan,
        })
    }

    /// Whether a function of the formula reads cells its text does not name, as
    /// [`CanonicalLabels::FLAG_DYNAMIC`] says it.
    fn ast_is_dynamic(&self, ast: &ASTNode) -> bool {
        use crate::function_contract::FunctionDependencySemantics;
        match &ast.node_type {
            ASTNodeType::Function { name, args } => {
                self.function_provider
                    .function_semantic_identity("", name, args.len())
                    .is_some_and(|identity| {
                        identity.caps.contains(FnCaps::DYNAMIC_DEPENDENCY)
                            || identity.contract.dependency == FunctionDependencySemantics::Dynamic
                    })
                    || args.iter().any(|arg| self.ast_is_dynamic(arg))
            }
            ASTNodeType::BinaryOp { .. } => {
                ast.any_chain_operand(|operand| self.ast_is_dynamic(operand))
            }
            ASTNodeType::UnaryOp { expr, .. } => self.ast_is_dynamic(expr),
            ASTNodeType::Array(rows) => rows.iter().flatten().any(|cell| self.ast_is_dynamic(cell)),
            ASTNodeType::Call { callee, args } => {
                self.ast_is_dynamic(callee) || args.iter().any(|arg| self.ast_is_dynamic(arg))
            }
            ASTNodeType::Literal(_) | ASTNodeType::Reference { .. } => false,
        }
    }

    pub(crate) fn ingest_formula(
        &mut self,
        ast: FormulaAstInput<'_>,
        placement: CellRef,
        formula_text: Option<Arc<str>>,
    ) -> Result<IngestedFormula, ExcelError> {
        let (ast_id, ast_for_oracles) = self.store_formula(ast, placement)?;

        let metadata = compute_tree_metadata(
            &ast_for_oracles,
            self.data_store,
            self.function_provider,
            placement,
            self.function_semantics_enabled,
        );
        let anchor_row = placement.coord.row().saturating_add(1);
        let anchor_col = placement.coord.col().saturating_add(1);
        let canonical_template =
            crate::formula_plane::template_canonical::canonicalize_template_with_provider(
                &ast_for_oracles,
                anchor_row,
                anchor_col,
                self.function_semantics_enabled
                    .then_some(self.function_provider),
            );
        let dep_plan = self.plan_dependencies(
            &ast_for_oracles,
            placement,
            metadata.labels.has_flag(CanonicalLabels::FLAG_DYNAMIC),
        )?;

        let (read_projections, read_projection_fallback) = match compute_read_projections(
            &ast_for_oracles,
            placement,
            self.sheet_registry,
            &self.names,
            self.function_semantics_enabled
                .then_some(self.function_provider),
        ) {
            Ok(projections) => (Some(projections), None),
            Err(reason) => (None, Some(reason)),
        };
        let read_summary = read_projections.as_ref().and_then(|projections| {
            span_read_summary_from_projections(placement, projections).ok()
        });

        Ok(IngestedFormula {
            ast_id,
            placement,
            canonical_hash: metadata.canonical_hash,
            exact_canonical_hash: canonical_template.key.stable_hash(),
            exact_canonical_key: Arc::<str>::from(canonical_template.key.payload()),
            parameterized_canonical_hash: canonical_template.parameterized_key.stable_hash(),
            parameterized_canonical_key: Arc::<str>::from(
                canonical_template.parameterized_key.payload(),
            ),
            literal_slot_descriptors: canonical_template.literal_slot_descriptors.clone(),
            literal_bindings: canonical_template.literal_bindings.clone(),
            value_ref_slot_descriptors: Arc::from(
                value_ref_slot_descriptors(&canonical_template.expr).into_boxed_slice(),
            ),
            template_slot_map: build_template_slot_map(
                ast_id,
                self.data_store,
                &canonical_template.expr,
            ),
            labels: metadata.labels,
            dep_plan,
            read_summary,
            read_projections,
            read_projection_fallback,
            formula_text,
        })
    }

    /// [`Self::plan_formula`] for each of `formulas`, in order.
    pub(crate) fn plan_batch<'b, I>(
        &mut self,
        formulas: I,
    ) -> Result<Vec<PlannedFormula>, ExcelError>
    where
        I: IntoIterator<Item = (FormulaAstInput<'b>, CellRef)>,
    {
        formulas
            .into_iter()
            .map(|(ast, placement)| self.plan_formula(ast, placement))
            .collect()
    }

    fn ast_is_volatile(&self, ast: &ASTNode) -> bool {
        if ast.contains_volatile() {
            return true;
        }
        match &ast.node_type {
            ASTNodeType::Function { name, args } => {
                self.function_provider
                    .function_capabilities("", name)
                    .is_some_and(|caps| caps.contains(FnCaps::VOLATILE))
                    || args.iter().any(|arg| self.ast_is_volatile(arg))
            }
            ASTNodeType::BinaryOp { .. } => {
                ast.any_chain_operand(|operand| self.ast_is_volatile(operand))
            }
            ASTNodeType::UnaryOp { expr, .. } => self.ast_is_volatile(expr),
            ASTNodeType::Array(rows) => rows
                .iter()
                .any(|row| row.iter().any(|cell| self.ast_is_volatile(cell))),
            ASTNodeType::Call { callee, args } => {
                self.ast_is_volatile(callee) || args.iter().any(|arg| self.ast_is_volatile(arg))
            }
            ASTNodeType::Literal(_) | ASTNodeType::Reference { .. } => false,
        }
    }

    /// The rectangles `ast` reads beyond its operands (see `range_envelope`):
    /// `A1:INDEX(B1:B3,n)` reads inside `A1:B3` whatever `n` is, and `SUMIF(A1:A5,"x",B1)` adds
    /// `B1:B5`.
    fn envelopes(
        &self,
        ast: &ASTNode,
        current_sheet_id: SheetId,
        local_scopes: &[FxHashSet<String>],
    ) -> Vec<ReferenceType> {
        let name_definition = |name: &str| {
            let key = name.to_ascii_uppercase();
            if local_scopes.iter().rev().any(|scope| scope.contains(&key)) {
                return None;
            }
            let (start, end) = match self.names.resolve(name, current_sheet_id)?.target {
                NamedTarget::Cell(at) => (at, at),
                NamedTarget::Range(range) => (range.start, range.end),
                NamedTarget::Other => return None,
            };
            Some(written_range(self.sheet_registry, start, end))
        };
        let table_range = |name: &str| {
            let range = self.tables.resolve(name)?.range;
            Some(written_range(self.sheet_registry, range.start, range.end))
        };
        let ends = crate::engine::range_envelope::Ends {
            name: &name_definition,
            table: &table_range,
        };
        let current_sheet = self.sheet_registry.name(current_sheet_id);
        crate::engine::range_envelope::envelopes(ast, current_sheet, &ends)
    }

    fn collect_dependencies_tree(
        &mut self,
        ast: &ASTNode,
        current_sheet_id: SheetId,
        plan: &mut DependencyPlanRow,
        local_scopes: &mut Vec<FxHashSet<String>>,
    ) -> Result<(), ExcelError> {
        match &ast.node_type {
            ASTNodeType::Reference { reference, .. } => {
                self.collect_reference(reference, current_sheet_id, plan, local_scopes)
            }
            ASTNodeType::BinaryOp { .. } => {
                for envelope in self.envelopes(ast, current_sheet_id, local_scopes) {
                    self.collect_reference(&envelope, current_sheet_id, plan, local_scopes)?;
                }
                ast.try_for_each_chain_operand(|operand| {
                    self.collect_dependencies_tree(operand, current_sheet_id, plan, local_scopes)
                })
            }
            ASTNodeType::UnaryOp { expr, .. } => {
                self.collect_dependencies_tree(expr, current_sheet_id, plan, local_scopes)
            }
            ASTNodeType::Function { name, args } => {
                for envelope in self.envelopes(ast, current_sheet_id, local_scopes) {
                    self.collect_reference(&envelope, current_sheet_id, plan, local_scopes)?;
                }
                use crate::function_contract::FunctionArgumentDependencyContract as Arguments;
                let argument_contract = self
                    .function_provider
                    .function_semantic_identity("", name, args.len())
                    .filter(|identity| {
                        identity.contract.environment
                            == crate::function_contract::FunctionEnvironmentSemantics::LocalBindings
                    })
                    .and_then(|identity| identity.contract.precision)
                    .map(|precision| precision.arguments);
                match argument_contract {
                    Some(Arguments::LocalBindingPairs)
                        if args.len() >= 3 && args.len() % 2 == 1 =>
                    {
                        local_scopes.push(FxHashSet::default());
                        for pair_idx in (0..args.len() - 1).step_by(2) {
                            self.collect_dependencies_tree(
                                &args[pair_idx + 1],
                                current_sheet_id,
                                plan,
                                local_scopes,
                            )?;
                            if let ASTNodeType::Reference {
                                reference: ReferenceType::NamedRange(local_name),
                                ..
                            } = &args[pair_idx].node_type
                                && let Some(scope) = local_scopes.last_mut()
                            {
                                scope.insert(local_name.to_ascii_uppercase());
                            }
                        }
                        self.collect_dependencies_tree(
                            &args[args.len() - 1],
                            current_sheet_id,
                            plan,
                            local_scopes,
                        )?;
                        local_scopes.pop();
                        Ok(())
                    }
                    Some(Arguments::LambdaParameters) => {
                        if let Some(body) = args.last() {
                            let mut lambda_scope = FxHashSet::default();
                            for param in &args[..args.len().saturating_sub(1)] {
                                if let ASTNodeType::Reference {
                                    reference: ReferenceType::NamedRange(param_name),
                                    ..
                                } = &param.node_type
                                {
                                    lambda_scope.insert(param_name.to_ascii_uppercase());
                                }
                            }
                            local_scopes.push(lambda_scope);
                            self.collect_dependencies_tree(
                                body,
                                current_sheet_id,
                                plan,
                                local_scopes,
                            )?;
                            local_scopes.pop();
                        }
                        Ok(())
                    }
                    _ => {
                        for arg in args {
                            self.collect_dependencies_tree(
                                arg,
                                current_sheet_id,
                                plan,
                                local_scopes,
                            )?;
                        }
                        Ok(())
                    }
                }
            }
            ASTNodeType::Call { callee, args } => {
                self.collect_dependencies_tree(callee, current_sheet_id, plan, local_scopes)?;
                for arg in args {
                    self.collect_dependencies_tree(arg, current_sheet_id, plan, local_scopes)?;
                }
                Ok(())
            }
            ASTNodeType::Array(rows) => {
                for row in rows {
                    for item in row {
                        self.collect_dependencies_tree(item, current_sheet_id, plan, local_scopes)?;
                    }
                }
                Ok(())
            }
            ASTNodeType::Literal(_) => Ok(()),
        }
    }

    fn collect_reference(
        &mut self,
        reference: &ReferenceType,
        current_sheet_id: SheetId,
        plan: &mut DependencyPlanRow,
        local_scopes: &[FxHashSet<String>],
    ) -> Result<(), ExcelError> {
        match reference {
            ReferenceType::External(ext) => match ext.kind {
                ExternalRefKind::Cell { .. } => {
                    let name = ext.raw.as_str();
                    if self.sources.resolve_scalar(name).is_some() {
                        plan.source_refs.push(name.to_string());
                        Ok(())
                    } else {
                        Err(ExcelError::new(ExcelErrorKind::Name)
                            .with_message(format!("Undefined name: {name}")))
                    }
                }
                ExternalRefKind::Range { .. } => {
                    let name = ext.raw.as_str();
                    if self.sources.resolve_table(name).is_some() {
                        plan.source_refs.push(name.to_string());
                        Ok(())
                    } else {
                        Err(ExcelError::new(ExcelErrorKind::Name)
                            .with_message(format!("Undefined table: {name}")))
                    }
                }
            },
            ReferenceType::Cell {
                sheet, row, col, ..
            } => {
                let sheet_id = self.resolve_reference_sheet(sheet.as_deref(), current_sheet_id)?;
                plan.direct_cell_deps.push(CellRef::new(
                    sheet_id,
                    Coord::from_excel(*row, *col, true, true),
                ));
                Ok(())
            }
            ReferenceType::Range {
                sheet,
                start_row,
                start_col,
                end_row,
                end_col,
                ..
            } => {
                let has_unbounded = start_row.is_none()
                    || end_row.is_none()
                    || start_col.is_none()
                    || end_col.is_none();
                if has_unbounded {
                    if let Some(SharedRef::Range(range)) = reference.to_sheet_ref_lossy() {
                        let owned = range.into_owned();
                        let sheet_id = self.resolve_shared_sheet(owned.sheet, current_sheet_id)?;
                        plan.range_deps.push(SharedRangeRef {
                            sheet: SharedSheetLocator::Id(sheet_id),
                            start_row: owned.start_row,
                            start_col: owned.start_col,
                            end_row: owned.end_row,
                            end_col: owned.end_col,
                        });
                    }
                    return Ok(());
                }

                let (Some(sr), Some(sc), Some(er), Some(ec)) =
                    (*start_row, *start_col, *end_row, *end_col)
                else {
                    return Err(ExcelError::new(ExcelErrorKind::Ref));
                };
                if sr > er || sc > ec {
                    return Err(ExcelError::new(ExcelErrorKind::Ref));
                }

                let height = er.saturating_sub(sr) + 1;
                let width = ec.saturating_sub(sc) + 1;
                let size = u64::from(width) * u64::from(height);
                if self.policy.expand_small_ranges
                    && size <= self.policy.range_expansion_limit as u64
                {
                    let sheet_id =
                        self.resolve_reference_sheet(sheet.as_deref(), current_sheet_id)?;
                    for row in sr..=er {
                        for col in sc..=ec {
                            plan.direct_cell_deps.push(CellRef::new(
                                sheet_id,
                                Coord::from_excel(row, col, true, true),
                            ));
                        }
                    }
                } else if let Some(SharedRef::Range(range)) = reference.to_sheet_ref_lossy() {
                    let owned = range.into_owned();
                    let sheet_id = self.resolve_shared_sheet(owned.sheet, current_sheet_id)?;
                    plan.range_deps.push(SharedRangeRef {
                        sheet: SharedSheetLocator::Id(sheet_id),
                        start_row: owned.start_row,
                        start_col: owned.start_col,
                        end_row: owned.end_row,
                        end_col: owned.end_col,
                    });
                }
                Ok(())
            }
            ReferenceType::NamedRange(name) => {
                let key = name.to_ascii_uppercase();
                if local_scopes.iter().rev().any(|scope| scope.contains(&key)) {
                    return Ok(());
                }
                if self.names.resolve(name, current_sheet_id).is_some() {
                    plan.resolved_named_refs.push(name.to_string());
                } else if self.tables.resolve(name).is_some() {
                    // A bare table name (`=ROWS(Table1)`) is the table's data body: it depends
                    // on the table exactly like a structured reference.
                    plan.table_refs.push(name.to_string());
                } else if self.sources.resolve_scalar(name).is_some() {
                    plan.source_refs.push(name.to_string());
                } else {
                    plan.named_refs.push(name.to_string());
                }
                Ok(())
            }
            ReferenceType::Table(tref) => {
                if self.tables.resolve(&tref.name).is_some() {
                    plan.table_refs.push(tref.name.clone());
                    Ok(())
                } else if self.sources.resolve_table(&tref.name).is_some() {
                    plan.source_refs.push(tref.name.clone());
                    Ok(())
                } else {
                    Err(ExcelError::new(ExcelErrorKind::Name)
                        .with_message(format!("Undefined table: {}", tref.name)))
                }
            }
            // A 3-D reference depends on the same rectangle on every sheet
            // between its endpoints (tab order, inclusive); an endpoint that
            // is not a sheet is #REF!, like any unknown sheet name.
            ReferenceType::Cell3D {
                sheet_first,
                sheet_last,
                row,
                col,
                ..
            } => self.collect_three_d_dependencies(
                sheet_first,
                sheet_last,
                (Some(*row), Some(*col), Some(*row), Some(*col)),
                plan,
            ),
            ReferenceType::Range3D {
                sheet_first,
                sheet_last,
                start_row,
                start_col,
                end_row,
                end_col,
                ..
            } => self.collect_three_d_dependencies(
                sheet_first,
                sheet_last,
                (*start_row, *start_col, *end_row, *end_col),
                plan,
            ),
        }
    }

    fn collect_three_d_dependencies(
        &mut self,
        sheet_first: &str,
        sheet_last: &str,
        bounds: (Option<u32>, Option<u32>, Option<u32>, Option<u32>),
        plan: &mut DependencyPlanRow,
    ) -> Result<(), ExcelError> {
        let span = self
            .sheet_registry
            .active_span_ids(sheet_first, sheet_last)
            .ok_or_else(|| {
                ExcelError::new(ExcelErrorKind::Ref)
                    .with_message(format!("Sheet not found: {sheet_first}:{sheet_last}"))
            })?;
        let (start_row, start_col, end_row, end_col) = bounds;
        for sheet_id in span {
            if let (Some(sr), Some(sc), Some(er), Some(ec)) =
                (start_row, start_col, end_row, end_col)
            {
                if sr > er || sc > ec {
                    return Err(ExcelError::new(ExcelErrorKind::Ref));
                }
                let size = u64::from(ec - sc + 1) * u64::from(er - sr + 1);
                if self.policy.expand_small_ranges
                    && size <= self.policy.range_expansion_limit as u64
                {
                    for row in sr..=er {
                        for col in sc..=ec {
                            plan.direct_cell_deps.push(CellRef::new(
                                sheet_id,
                                Coord::from_excel(row, col, true, true),
                            ));
                        }
                    }
                    continue;
                }
            }
            let per_sheet = ReferenceType::Range {
                sheet: None,
                start_row,
                start_col,
                end_row,
                end_col,
                start_row_abs: true,
                start_col_abs: true,
                end_row_abs: true,
                end_col_abs: true,
            };
            if let Some(SharedRef::Range(range)) = per_sheet.to_sheet_ref_lossy() {
                let owned = range.into_owned();
                plan.range_deps.push(SharedRangeRef {
                    sheet: SharedSheetLocator::Id(sheet_id),
                    start_row: owned.start_row,
                    start_col: owned.start_col,
                    end_row: owned.end_row,
                    end_col: owned.end_col,
                });
            }
        }
        Ok(())
    }

    fn resolve_reference_sheet(
        &mut self,
        sheet: Option<&str>,
        current_sheet_id: SheetId,
    ) -> Result<SheetId, ExcelError> {
        match sheet {
            Some(name) => self.sheet_registry.get_id(name).ok_or_else(|| {
                ExcelError::new(ExcelErrorKind::Ref)
                    .with_message(format!("Sheet not found: {name}"))
            }),
            None => Ok(current_sheet_id),
        }
    }

    fn resolve_shared_sheet(
        &mut self,
        sheet: SharedSheetLocator<'static>,
        current_sheet_id: SheetId,
    ) -> Result<SheetId, ExcelError> {
        match sheet {
            SharedSheetLocator::Id(id) => Ok(id),
            SharedSheetLocator::Current => Ok(current_sheet_id),
            SharedSheetLocator::Name(name) => {
                self.sheet_registry.get_id(name.as_ref()).ok_or_else(|| {
                    ExcelError::new(ExcelErrorKind::Ref)
                        .with_message(format!("Sheet not found: {name}"))
                })
            }
        }
    }

    fn rewrite_structured_references_for_cell(
        &self,
        ast: &mut ASTNode,
        cell: CellRef,
    ) -> Result<bool, ExcelError> {
        self.rewrite_structured_references_node(ast, cell)
    }

    fn rewrite_structured_references_node(
        &self,
        node: &mut ASTNode,
        cell: CellRef,
    ) -> Result<bool, ExcelError> {
        match &mut node.node_type {
            ASTNodeType::Reference { reference, .. } => {
                self.rewrite_structured_reference(reference, cell)
            }
            ASTNodeType::UnaryOp { expr, .. } => {
                self.rewrite_structured_references_node(expr, cell)
            }
            ASTNodeType::BinaryOp { .. } => {
                let mut rewritten = false;
                node.try_for_each_chain_operand_mut(|operand| -> Result<(), ExcelError> {
                    rewritten |= self.rewrite_structured_references_node(operand, cell)?;
                    Ok(())
                })?;
                Ok(rewritten)
            }
            ASTNodeType::Function { args, .. } => {
                let mut rewritten = false;
                for arg in args {
                    rewritten |= self.rewrite_structured_references_node(arg, cell)?;
                }
                Ok(rewritten)
            }
            ASTNodeType::Call { callee, args } => {
                let mut rewritten = self.rewrite_structured_references_node(callee, cell)?;
                for arg in args {
                    rewritten |= self.rewrite_structured_references_node(arg, cell)?;
                }
                Ok(rewritten)
            }
            ASTNodeType::Array(rows) => {
                let mut rewritten = false;
                for row in rows {
                    for item in row {
                        rewritten |= self.rewrite_structured_references_node(item, cell)?;
                    }
                }
                Ok(rewritten)
            }
            ASTNodeType::Literal(_) => Ok(false),
        }
    }

    fn rewrite_structured_reference(
        &self,
        reference: &mut ReferenceType,
        cell: CellRef,
    ) -> Result<bool, ExcelError> {
        let ReferenceType::Table(tref) = reference else {
            return Ok(false);
        };
        let spec = tref.specifier.as_ref();
        let involves_this_row = crate::structured::involves_this_row(spec);

        let table = if tref.name.is_empty() {
            // Unqualified form: the table is the one containing the evaluating cell. Excel
            // accepts every specifier this way inside a table — the this-row shorthand ([@Col],
            // [@], [[#This Row],[Col]]) and the bare column / item forms its own totals row uses
            // (`=SUBTOTAL(109,[Qty])`, `[[#Totals],[Qty]]`, `[#Totals]`); outside any table the
            // reference is `#NAME?` (rowsncolumns/spreadsheet#939 K-07).
            let Some(table) = self.tables.find_containing_cell(cell) else {
                return Err(ExcelError::new(ExcelErrorKind::Name).with_message(
                    "Unqualified structured reference used outside a table".to_string(),
                ));
            };
            if table.sheet_id() != cell.sheet_id {
                return Err(ExcelError::new(ExcelErrorKind::Name).with_message(
                    "This-row structured reference used outside a table".to_string(),
                ));
            }
            table
        } else {
            // The parser reads a bare `[X]` as the data-body shorthand of a table named X. Inside a
            // table whose column is X and with no table of that name, it is Excel's unqualified
            // column reference (`=SUBTOTAL(109,[Qty])` in the totals row): qualify it with the
            // containing table (rowsncolumns/spreadsheet#939 K-07).
            if !involves_this_row
                && matches!(
                    tref.specifier,
                    Some(TableSpecifier::SpecialItem(SpecialItem::Data))
                )
                && self.tables.resolve(&tref.name).is_none()
            {
                if let Some(table) = self.tables.find_containing_cell(cell) {
                    if table.sheet_id() == cell.sheet_id {
                        let column = crate::structured::table_column_key(&tref.name);
                        if table
                            .headers
                            .iter()
                            .any(|h| crate::structured::table_column_key(h) == column)
                        {
                            *tref = TableReference {
                                name: table.name.clone(),
                                specifier: Some(TableSpecifier::Column(std::mem::take(
                                    &mut tref.name,
                                ))),
                            };
                            return Ok(true);
                        }
                    }
                }
            }
            // Named table: only this-row forms need the evaluating cell here;
            // everything else resolves at evaluation time.
            if !involves_this_row {
                return Ok(false);
            }
            let Some(table) = self.tables.resolve(&tref.name) else {
                // Dependency extraction reports the undefined table.
                return Ok(false);
            };
            if table.sheet_id() != cell.sheet_id {
                return Err(ExcelError::new(ExcelErrorKind::Value)
                    .with_message("@ (This Row) used outside the table's rows".to_string()));
            }
            table
        };

        if !involves_this_row {
            // A bare column / item form inside a table is that table's named form: qualify the
            // reference so dependency extraction and evaluation resolve it like `Table[Col]`.
            tref.name = table.name.clone();
            return Ok(true);
        }

        let geom = crate::structured::TableGeometry {
            sheet: None,
            start_row: table.range.start.coord.row() + 1,
            start_col: table.range.start.coord.col() + 1,
            end_row: table.range.end.coord.row() + 1,
            end_col: table.range.end.coord.col() + 1,
            header_row: table.header_row,
            totals_row: table.totals_row,
            columns: table.headers.clone(),
        };
        *reference = crate::structured::plan_this_row_rewrite(&geom, spec, cell.coord.row() + 1)?;
        Ok(true)
    }
}

pub(crate) enum FormulaAstInput<'a> {
    Tree(ASTNode),
    RawArena(AstNodeId),
    #[doc(hidden)]
    _Lifetime(PhantomData<&'a ()>),
}

/// A formula as the dependency graph takes it ([`IngestPipeline::plan_formula`]).
pub(crate) struct PlannedFormula {
    pub(crate) ast_id: AstNodeId,
    pub(crate) placement: CellRef,
    pub(crate) dep_plan: DependencyPlanRow,
}

pub(crate) struct IngestedFormula {
    pub(crate) ast_id: AstNodeId,
    pub(crate) placement: CellRef,
    pub(crate) canonical_hash: u64,
    pub(crate) exact_canonical_hash: u64,
    pub(crate) exact_canonical_key: Arc<str>,
    pub(crate) parameterized_canonical_hash: u64,
    pub(crate) parameterized_canonical_key: Arc<str>,
    pub(crate) literal_slot_descriptors: Arc<[LiteralSlotDescriptor]>,
    pub(crate) literal_bindings: Box<[LiteralValue]>,
    pub(crate) value_ref_slot_descriptors: Arc<[ValueRefSlotDescriptor]>,
    pub(crate) template_slot_map: TemplateSlotMap,
    pub(crate) labels: CanonicalLabels,
    pub(crate) dep_plan: DependencyPlanRow,
    pub(crate) read_summary: Option<SpanReadSummary>,
    pub(crate) read_projections: Option<Vec<ReadProjection>>,
    pub(crate) read_projection_fallback: Option<ProjectionFallbackReason>,
    pub(crate) formula_text: Option<Arc<str>>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct DependencyPlanRow {
    pub(crate) direct_cell_deps: Vec<CellRef>,
    pub(crate) range_deps: Vec<SharedRangeRef<'static>>,
    pub(crate) named_refs: Vec<String>,
    pub(crate) table_refs: Vec<String>,
    pub(crate) source_refs: Vec<String>,
    pub(crate) external_refs: Vec<String>,
    pub(crate) volatile: bool,
    pub(crate) dynamic: bool,
    pub(crate) resolved_named_refs: Vec<String>,
}

impl DependencyPlanRow {
    fn dedup_and_sort(&mut self) {
        self.direct_cell_deps.sort();
        self.direct_cell_deps.dedup();
        dedup_strings(&mut self.named_refs);
        dedup_strings(&mut self.table_refs);
        dedup_strings(&mut self.source_refs);
        dedup_strings(&mut self.external_refs);
        dedup_strings(&mut self.resolved_named_refs);
        let mut ranges = Vec::new();
        for range in self.range_deps.drain(..) {
            if !ranges.contains(&range) {
                ranges.push(range);
            }
        }
        self.range_deps = ranges;
    }
}

impl From<DependencyPlanRow> for DependencyPlan {
    fn from(row: DependencyPlanRow) -> Self {
        let mut plan = DependencyPlan::default();
        plan.per_formula_flags.push(
            (if row.volatile { F_VOLATILE } else { 0 })
                | (if !row.range_deps.is_empty() {
                    F_HAS_RANGES
                } else {
                    0
                })
                | (if !row.named_refs.is_empty() || !row.resolved_named_refs.is_empty() {
                    F_HAS_NAMES
                } else {
                    0
                })
                | (if !row.table_refs.is_empty() {
                    F_HAS_TABLES
                } else {
                    0
                }),
        );
        plan.per_formula_names.push(row.named_refs);
        plan.per_formula_tables.push(row.table_refs);
        plan
    }
}

fn dedup_strings(values: &mut Vec<String>) {
    values.sort();
    values.dedup();
}

fn compute_read_projections(
    ast: &ASTNode,
    placement: CellRef,
    sheet_registry: &SheetRegistry,
    names: &NameRegistryView<'_>,
    function_provider: Option<&dyn FunctionProvider>,
) -> Result<Vec<ReadProjection>, ProjectionFallbackReason> {
    fn axis_projection(index: u32, is_abs: bool, anchor: i64) -> AxisProjection {
        if is_abs {
            AxisProjection::Absolute {
                index: index.saturating_sub(1),
            }
        } else {
            AxisProjection::Relative {
                offset: i64::from(index) - anchor,
            }
        }
    }

    fn push_projection(projections: &mut Vec<ReadProjection>, read_projection: ReadProjection) {
        if !projections.contains(&read_projection) {
            projections.push(read_projection);
        }
    }

    fn visit(
        ast: &ASTNode,
        placement: CellRef,
        sheet_registry: &SheetRegistry,
        names: &NameRegistryView<'_>,
        function_provider: Option<&dyn FunctionProvider>,
        projections: &mut Vec<ReadProjection>,
        context: AnalyzerContext,
        in_function_arg: bool,
    ) -> Result<(), ProjectionFallbackReason> {
        match &ast.node_type {
            ASTNodeType::Literal(_) => {
                if matches!(
                    context,
                    AnalyzerContext::Value | AnalyzerContext::CriteriaExpressionArg
                ) {
                    Ok(())
                } else {
                    Err(ProjectionFallbackReason::UnsupportedDependencySummary)
                }
            }
            ASTNodeType::Reference {
                reference: ReferenceType::NamedRange(name),
                ..
            } => {
                // Resolve the name with the placement's sheet scope (the same
                // resolution legacy dependency planning uses, so sheet-scoped
                // names shadow workbook-scoped names identically). A resolved
                // Cell/Range definition is an all-absolute read region; the
                // resolved target's sheet need not be the placement sheet.
                let entry = names
                    .resolve(name, placement.sheet_id)
                    .ok_or(ProjectionFallbackReason::NamedReferenceUnsupported)?;
                match entry.target {
                    NamedTarget::Cell(cell) => {
                        // A named CELL behaves like a concrete cell reference:
                        // no extra context gating beyond what cells get.
                        push_projection(
                            projections,
                            ReadProjection {
                                target_sheet_id: cell.sheet_id,
                                rule: DirtyProjectionRule::AffineCell {
                                    row: AxisProjection::Absolute {
                                        index: cell.coord.row(),
                                    },
                                    col: AxisProjection::Absolute {
                                        index: cell.coord.col(),
                                    },
                                },
                            },
                        );
                        Ok(())
                    }
                    NamedTarget::Range(range) => {
                        // A named RANGE behaves like its underlying range
                        // reference: only valid as a function argument in a
                        // range-accepting position (same gating as concrete
                        // ranges below).
                        if !in_function_arg
                            || !matches!(
                                context,
                                AnalyzerContext::Value | AnalyzerContext::CriteriaRangeArg
                            )
                        {
                            return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                        }
                        if range.start.sheet_id != range.end.sheet_id {
                            return Err(ProjectionFallbackReason::NamedReferenceUnsupported);
                        }
                        let (row_min, row_max) = (
                            range.start.coord.row().min(range.end.coord.row()),
                            range.start.coord.row().max(range.end.coord.row()),
                        );
                        let (col_min, col_max) = (
                            range.start.coord.col().min(range.end.coord.col()),
                            range.start.coord.col().max(range.end.coord.col()),
                        );
                        push_projection(
                            projections,
                            ReadProjection {
                                target_sheet_id: range.start.sheet_id,
                                rule: DirtyProjectionRule::AffineRange {
                                    row_start: AxisProjection::Absolute { index: row_min },
                                    row_end: AxisProjection::Absolute { index: row_max },
                                    col_start: AxisProjection::Absolute { index: col_min },
                                    col_end: AxisProjection::Absolute { index: col_max },
                                },
                            },
                        );
                        Ok(())
                    }
                    NamedTarget::Other => Err(ProjectionFallbackReason::NamedReferenceUnsupported),
                }
            }
            ASTNodeType::Reference { reference, .. } => {
                let target_sheet_id = match reference {
                    ReferenceType::Cell { sheet, .. } | ReferenceType::Range { sheet, .. } => {
                        match sheet {
                            Some(name) => sheet_registry
                                .get_id(name)
                                .ok_or(ProjectionFallbackReason::UnsupportedSheetBinding)?,
                            None => placement.sheet_id,
                        }
                    }
                    _ => return Err(ProjectionFallbackReason::UnsupportedDependencySummary),
                };
                let anchor_row = placement.coord.row() as i64 + 1;
                let anchor_col = placement.coord.col() as i64 + 1;
                match reference {
                    ReferenceType::Cell {
                        row,
                        col,
                        row_abs,
                        col_abs,
                        ..
                    } => {
                        push_projection(
                            projections,
                            ReadProjection {
                                target_sheet_id,
                                rule: DirtyProjectionRule::AffineCell {
                                    row: axis_projection(*row, *row_abs, anchor_row),
                                    col: axis_projection(*col, *col_abs, anchor_col),
                                },
                            },
                        );
                        Ok(())
                    }
                    ReferenceType::Range {
                        start_row,
                        start_col,
                        end_row,
                        end_col,
                        start_row_abs,
                        start_col_abs,
                        end_row_abs,
                        end_col_abs,
                        ..
                    } => {
                        if !in_function_arg
                            || !matches!(
                                context,
                                AnalyzerContext::Value | AnalyzerContext::CriteriaRangeArg
                            )
                        {
                            return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                        }
                        let whole_column = start_row.is_none()
                            && end_row.is_none()
                            && start_col.is_some()
                            && end_col.is_some();
                        let whole_row = start_col.is_none()
                            && end_col.is_none()
                            && start_row.is_some()
                            && end_row.is_some();
                        if whole_row {
                            return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                        }
                        if whole_column {
                            if start_col_abs != end_col_abs {
                                return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                            }
                            let (Some(start_col), Some(end_col)) = (*start_col, *end_col) else {
                                return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                            };
                            push_projection(
                                projections,
                                ReadProjection {
                                    target_sheet_id,
                                    rule: DirtyProjectionRule::WholeColumnRange {
                                        col_start: axis_projection(
                                            start_col,
                                            *start_col_abs,
                                            anchor_col,
                                        ),
                                        col_end: axis_projection(end_col, *end_col_abs, anchor_col),
                                    },
                                },
                            );
                            return Ok(());
                        }
                        if start_row.is_none() != end_row.is_none()
                            || start_col.is_none() != end_col.is_none()
                        {
                            return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                        }
                        let (Some(start_row), Some(start_col), Some(end_row), Some(end_col)) =
                            (start_row, start_col, end_row, end_col)
                        else {
                            return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                        };
                        // Mixed-anchor bounds (one absolute, one placement-
                        // relative per axis, e.g. `$A$2:$A2` running totals or
                        // `$A2:$A$100` tail reads) are supported: the read
                        // region is the per-bound extent union and the dirty
                        // projection inverts them as half-open placement
                        // intervals.
                        push_projection(
                            projections,
                            ReadProjection {
                                target_sheet_id,
                                rule: DirtyProjectionRule::AffineRange {
                                    row_start: axis_projection(
                                        *start_row,
                                        *start_row_abs,
                                        anchor_row,
                                    ),
                                    row_end: axis_projection(*end_row, *end_row_abs, anchor_row),
                                    col_start: axis_projection(
                                        *start_col,
                                        *start_col_abs,
                                        anchor_col,
                                    ),
                                    col_end: axis_projection(*end_col, *end_col_abs, anchor_col),
                                },
                            },
                        );
                        Ok(())
                    }
                    _ => Err(ProjectionFallbackReason::UnsupportedDependencySummary),
                }
            }
            ASTNodeType::UnaryOp { op, expr } => match op.as_str() {
                "+" | "-" | "%" => visit(
                    expr,
                    placement,
                    sheet_registry,
                    names,
                    function_provider,
                    projections,
                    context,
                    in_function_arg,
                ),
                _ => Err(ProjectionFallbackReason::UnsupportedDependencySummary),
            },
            ASTNodeType::BinaryOp { .. } => {
                let (bottom, spine) = ast.binary_chain();
                for node in &spine {
                    if !matches!(
                        node.binary_parts().0,
                        "+" | "-" | "*" | "/" | "^" | "&" | "=" | "<>" | "<" | "<=" | ">" | ">="
                    ) {
                        return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                    }
                }
                let mut operands =
                    std::iter::once(bottom).chain(spine.iter().map(|node| node.binary_parts().1));
                operands.try_for_each(|operand| {
                    visit(
                        operand,
                        placement,
                        sheet_registry,
                        names,
                        function_provider,
                        projections,
                        context,
                        in_function_arg,
                    )
                })
            }
            ASTNodeType::Function { name, args } => {
                let function = crate::formula_plane::template_canonical::resolve_canonical_function_with_provider(
                    function_provider,
                    name,
                    args.len(),
                );
                let contract = function
                    .contract
                    .ok_or(ProjectionFallbackReason::UnsupportedDependencySummary)?;
                if contract.dependency
                    != crate::function_contract::FunctionDependencySemantics::RecursiveSyntacticArgs
                    || contract.environment
                        != crate::function_contract::FunctionEnvironmentSemantics::None
                    || contract.context != crate::function_contract::FunctionContextDependence::None
                    || contract.result.may_return_reference()
                    || contract.result.may_spill()
                    || function.semantic_flags & crate::function::FnCaps::VOLATILE.bits() != 0
                {
                    return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                }
                // `SUMIF(A1:A5,"x",B1)` reads cells no argument names.
                let name_definition = |name: &str| {
                    let (start, end) = match names.resolve(name, placement.sheet_id)?.target {
                        NamedTarget::Cell(at) => (at, at),
                        NamedTarget::Range(range) => (range.start, range.end),
                        NamedTarget::Other => return None,
                    };
                    Some(written_range(sheet_registry, start, end))
                };
                let ends = crate::engine::range_envelope::Ends {
                    name: &name_definition,
                    table: &|_| None,
                };
                if crate::engine::range_envelope::resized_value_range(name, args, &ends).is_some() {
                    return Err(ProjectionFallbackReason::UnsupportedDependencySummary);
                }
                for (arg_index, arg) in args.iter().enumerate() {
                    let arg_context = function_argument_context(&function, arg_index);
                    let accepts_range = matches!(
                        arg_context,
                        AnalyzerContext::Value | AnalyzerContext::CriteriaRangeArg
                    );
                    visit(
                        arg,
                        placement,
                        sheet_registry,
                        names,
                        function_provider,
                        projections,
                        arg_context,
                        accepts_range,
                    )?;
                }
                if matches!(context, AnalyzerContext::Value) {
                    Ok(())
                } else {
                    Err(ProjectionFallbackReason::UnsupportedDependencySummary)
                }
            }
            ASTNodeType::Call { .. } | ASTNodeType::Array(_) => {
                Err(ProjectionFallbackReason::UnsupportedDependencySummary)
            }
        }
    }

    let mut projections = Vec::new();
    visit(
        ast,
        placement,
        sheet_registry,
        names,
        function_provider,
        &mut projections,
        AnalyzerContext::Value,
        false,
    )?;
    Ok(projections)
}

pub(crate) fn span_read_summary_from_projections(
    placement: CellRef,
    projections: &[ReadProjection],
) -> Result<SpanReadSummary, crate::formula_plane::producer::ProjectionFallbackReason> {
    let result_region = Region::col_interval(
        placement.sheet_id,
        placement.coord.col(),
        placement.coord.row(),
        placement.coord.row(),
    );
    let mut dependencies = Vec::new();
    for &read_projection in projections {
        let projection = read_projection.rule;
        for read_region in
            projection.read_regions_for_result(read_projection.target_sheet_id, result_region)?
        {
            let dependency = SpanReadDependency {
                read_region,
                projection,
            };
            if !dependencies.contains(&dependency) {
                dependencies.push(dependency);
            }
        }
    }
    Ok(SpanReadSummary {
        result_region,
        dependencies,
    })
}

/// The cells from `start` to `end` as a reference written in full.
fn written_range(sheets: &SheetRegistry, start: CellRef, end: CellRef) -> ReferenceType {
    ReferenceType::Range {
        sheet: Some(sheets.name(start.sheet_id).to_string()),
        start_row: Some(start.coord.row() + 1),
        start_col: Some(start.coord.col() + 1),
        end_row: Some(end.coord.row() + 1),
        end_col: Some(end.coord.col() + 1),
        start_row_abs: true,
        start_col_abs: true,
        end_row_abs: true,
        end_col_abs: true,
    }
}

fn missing_ast_error() -> ExcelError {
    ExcelError::new(ExcelErrorKind::Value).with_message("Missing interned formula AST")
}

fn compute_tree_metadata(
    ast: &ASTNode,
    data_store: &DataStore,
    function_provider: &dyn FunctionProvider,
    placement: CellRef,
    allow_function_semantics: bool,
) -> AstNodeMetadata {
    fn visit(
        ast: &ASTNode,
        data_store: &DataStore,
        function_provider: &dyn FunctionProvider,
        placement: CellRef,
        allow_function_semantics: bool,
    ) -> AstNodeMetadata {
        if matches!(ast.node_type, ASTNodeType::BinaryOp { .. }) {
            // A chain is as deep as it is long: walk its left spine with a loop (FX-02).
            let (bottom, spine) = ast.binary_chain();
            let mut acc = visit(
                bottom,
                data_store,
                function_provider,
                placement,
                allow_function_semantics,
            );
            for node in spine {
                let (op, right) = node.binary_parts();
                let data = AstNodeData::BinaryOp {
                    op_id: ast_string_id(data_store, op),
                    left_id: AstNodeId::from_u32(0),
                    right_id: AstNodeId::from_u32(0),
                };
                let right_metadata = visit(
                    right,
                    data_store,
                    function_provider,
                    placement,
                    allow_function_semantics,
                );
                acc = finish(
                    node,
                    data,
                    vec![acc, right_metadata],
                    data_store,
                    function_provider,
                    placement,
                    allow_function_semantics,
                );
            }
            return acc;
        }
        let (data, child_metadata) = match &ast.node_type {
            ASTNodeType::Literal(value) => (
                AstNodeData::Literal(canonical_literal_value_ref(value.clone())),
                Vec::new(),
            ),
            ASTNodeType::Reference {
                original,
                reference,
            } => (
                AstNodeData::Reference {
                    original_id: ast_string_id(data_store, original),
                    ref_type: compact_ref_type_from_ast(reference, data_store),
                },
                Vec::new(),
            ),
            ASTNodeType::UnaryOp { op, expr } => (
                AstNodeData::UnaryOp {
                    op_id: ast_string_id(data_store, op),
                    expr_id: AstNodeId::from_u32(0),
                },
                vec![visit(
                    expr,
                    data_store,
                    function_provider,
                    placement,
                    allow_function_semantics,
                )],
            ),
            ASTNodeType::BinaryOp { .. } => unreachable!("binary chains are walked above"),
            ASTNodeType::Function { name, args } => (
                AstNodeData::Function {
                    name_id: ast_string_id(data_store, name),
                    args_offset: 0,
                    args_count: args.len() as u16,
                },
                args.iter()
                    .map(|arg| {
                        visit(
                            arg,
                            data_store,
                            function_provider,
                            placement,
                            allow_function_semantics,
                        )
                    })
                    .collect(),
            ),
            ASTNodeType::Array(rows) => {
                let child_metadata = rows
                    .iter()
                    .flat_map(|row| row.iter())
                    .map(|cell| {
                        visit(
                            cell,
                            data_store,
                            function_provider,
                            placement,
                            allow_function_semantics,
                        )
                    })
                    .collect();
                (
                    AstNodeData::Array {
                        rows: rows.len() as u16,
                        cols: rows.first().map(|row| row.len()).unwrap_or(0) as u16,
                        elements_offset: 0,
                    },
                    child_metadata,
                )
            }
            ASTNodeType::Call { callee, args } => {
                let mut child_metadata = Vec::with_capacity(args.len() + 1);
                child_metadata.push(visit(
                    callee,
                    data_store,
                    function_provider,
                    placement,
                    allow_function_semantics,
                ));
                child_metadata.extend(args.iter().map(|arg| {
                    visit(
                        arg,
                        data_store,
                        function_provider,
                        placement,
                        allow_function_semantics,
                    )
                }));
                (
                    AstNodeData::Function {
                        name_id: StringId::INVALID,
                        args_offset: 0,
                        args_count: child_metadata.len() as u16,
                    },
                    child_metadata,
                )
            }
        };
        finish(
            ast,
            data,
            child_metadata,
            data_store,
            function_provider,
            placement,
            allow_function_semantics,
        )
    }

    fn finish(
        ast: &ASTNode,
        mut data: AstNodeData,
        child_metadata: Vec<AstNodeMetadata>,
        data_store: &DataStore,
        function_provider: &dyn FunctionProvider,
        placement: CellRef,
        allow_function_semantics: bool,
    ) -> AstNodeMetadata {
        normalize_node_for_canonical_metadata(&mut data, data_store, placement);
        let child_refs: Vec<&AstNodeMetadata> = child_metadata.iter().collect();
        let mut metadata = crate::engine::arena::canonical::compute_node_metadata(
            &data,
            &child_refs,
            data_store.ast_strings(),
            function_provider,
            allow_function_semantics,
        );
        if matches!(ast.node_type, ASTNodeType::Call { .. }) {
            metadata.labels = CanonicalLabels::default();
            for child in &child_metadata {
                metadata.labels.flags |= child.labels.flags;
                metadata.labels.rejects |= child.labels.rejects;
            }
            metadata.labels.rejects |= CanonicalLabels::REJECT_CALL_EXPRESSION;
        }
        metadata
    }

    visit(
        ast,
        data_store,
        function_provider,
        placement,
        allow_function_semantics,
    )
}

fn ast_string_id(data_store: &DataStore, value: &str) -> StringId {
    data_store
        .ast_strings()
        .get_id(value)
        .unwrap_or(StringId::INVALID)
}

fn compact_ref_type_from_ast(reference: &ReferenceType, data_store: &DataStore) -> CompactRefType {
    match reference {
        ReferenceType::Cell {
            sheet,
            row,
            col,
            row_abs,
            col_abs,
        } => CompactRefType::Cell {
            sheet: sheet
                .as_ref()
                .map(|sheet| SheetKey::Name(ast_string_id(data_store, sheet))),
            row: *row,
            col: *col,
            row_abs: *row_abs,
            col_abs: *col_abs,
        },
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
        } => CompactRefType::Range {
            sheet: sheet
                .as_ref()
                .map(|sheet| SheetKey::Name(ast_string_id(data_store, sheet))),
            start_row: start_row.unwrap_or(0),
            start_col: start_col.unwrap_or(0),
            end_row: end_row.unwrap_or(u32::MAX),
            end_col: end_col.unwrap_or(u32::MAX),
            start_row_abs: *start_row_abs,
            start_col_abs: *start_col_abs,
            end_row_abs: *end_row_abs,
            end_col_abs: *end_col_abs,
        },
        ReferenceType::External(ext) => CompactRefType::External {
            raw_id: ast_string_id(data_store, &ext.raw),
            book_id: ast_string_id(data_store, ext.book.token()),
            sheet_id: ast_string_id(data_store, &ext.sheet),
            kind: ext.kind,
        },
        ReferenceType::NamedRange(name) => {
            CompactRefType::NamedRange(ast_string_id(data_store, name))
        }
        ReferenceType::Table(table) => CompactRefType::Table {
            name_id: ast_string_id(data_store, &table.name),
            specifier_id: None,
        },
        ReferenceType::Cell3D {
            sheet_first,
            sheet_last,
            row,
            col,
            row_abs,
            col_abs,
        } => CompactRefType::Cell3D {
            sheet_first: ast_string_id(data_store, sheet_first),
            sheet_last: ast_string_id(data_store, sheet_last),
            row: *row,
            col: *col,
            row_abs: *row_abs,
            col_abs: *col_abs,
        },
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
        } => CompactRefType::Range3D {
            sheet_first: ast_string_id(data_store, sheet_first),
            sheet_last: ast_string_id(data_store, sheet_last),
            start_row: start_row.unwrap_or(0),
            start_col: start_col.unwrap_or(0),
            end_row: end_row.unwrap_or(u32::MAX),
            end_col: end_col.unwrap_or(u32::MAX),
            start_row_abs: *start_row_abs,
            start_col_abs: *start_col_abs,
            end_row_abs: *end_row_abs,
            end_col_abs: *end_col_abs,
        },
    }
}

fn normalize_node_for_canonical_metadata(
    node: &mut AstNodeData,
    _data_store: &DataStore,
    placement: CellRef,
) {
    match node {
        AstNodeData::Literal(_) => {}
        AstNodeData::Reference { ref_type, .. } => normalize_reference_axes(ref_type, placement),
        AstNodeData::UnaryOp { .. }
        | AstNodeData::BinaryOp { .. }
        | AstNodeData::Function { .. }
        | AstNodeData::Array { .. } => {}
    }
}

fn normalize_reference_axes(ref_type: &mut CompactRefType, placement: CellRef) {
    let anchor_row = placement.coord.row() + 1;
    let anchor_col = placement.coord.col() + 1;
    match ref_type {
        CompactRefType::Cell {
            row,
            col,
            row_abs,
            col_abs,
            ..
        } => {
            normalize_finite_axis(row, anchor_row, *row_abs);
            normalize_finite_axis(col, anchor_col, *col_abs);
        }
        CompactRefType::Range {
            start_row,
            start_col,
            end_row,
            end_col,
            start_row_abs,
            start_col_abs,
            end_row_abs,
            end_col_abs,
            ..
        } => {
            normalize_start_axis(start_row, anchor_row, *start_row_abs);
            normalize_start_axis(start_col, anchor_col, *start_col_abs);
            normalize_end_axis(end_row, anchor_row, *end_row_abs);
            normalize_end_axis(end_col, anchor_col, *end_col_abs);
        }
        CompactRefType::Cell3D {
            row,
            col,
            row_abs,
            col_abs,
            ..
        } => {
            normalize_finite_axis(row, anchor_row, *row_abs);
            normalize_finite_axis(col, anchor_col, *col_abs);
        }
        CompactRefType::Range3D {
            start_row,
            start_col,
            end_row,
            end_col,
            start_row_abs,
            start_col_abs,
            end_row_abs,
            end_col_abs,
            ..
        } => {
            normalize_start_axis(start_row, anchor_row, *start_row_abs);
            normalize_start_axis(start_col, anchor_col, *start_col_abs);
            normalize_end_axis(end_row, anchor_row, *end_row_abs);
            normalize_end_axis(end_col, anchor_col, *end_col_abs);
        }
        CompactRefType::External { kind, .. } => match kind {
            ExternalRefKind::Cell {
                row,
                col,
                row_abs,
                col_abs,
            } => {
                normalize_finite_axis(row, anchor_row, *row_abs);
                normalize_finite_axis(col, anchor_col, *col_abs);
            }
            ExternalRefKind::Range {
                start_row,
                start_col,
                end_row,
                end_col,
                start_row_abs,
                start_col_abs,
                end_row_abs,
                end_col_abs,
            } => {
                normalize_optional_axis(start_row, anchor_row, *start_row_abs);
                normalize_optional_axis(start_col, anchor_col, *start_col_abs);
                normalize_optional_axis(end_row, anchor_row, *end_row_abs);
                normalize_optional_axis(end_col, anchor_col, *end_col_abs);
            }
        },
        CompactRefType::NamedRange(_) | CompactRefType::Table { .. } => {}
    }
}

fn normalize_start_axis(value: &mut u32, anchor: u32, absolute: bool) {
    if *value != 0 {
        normalize_finite_axis(value, anchor, absolute);
    }
}

fn normalize_end_axis(value: &mut u32, anchor: u32, absolute: bool) {
    if *value != u32::MAX {
        normalize_finite_axis(value, anchor, absolute);
    }
}

fn normalize_optional_axis(value: &mut Option<u32>, anchor: u32, absolute: bool) {
    if let Some(value) = value {
        normalize_finite_axis(value, anchor, absolute);
    }
}

fn normalize_finite_axis(value: &mut u32, anchor: u32, absolute: bool) {
    if !absolute {
        *value = ((i64::from(*value) - i64::from(anchor)) as i32 as u32) ^ 0x8000_0000;
    }
}

fn canonical_literal_value_ref(value: LiteralValue) -> ValueRef {
    match value {
        LiteralValue::Empty => ValueRef::empty(),
        LiteralValue::Boolean(value) => ValueRef::boolean(value),
        LiteralValue::Int(value) => i32::try_from(value)
            .ok()
            .and_then(ValueRef::small_int)
            .unwrap_or_else(|| {
                ValueRef::large_int(fnv1a_literal_payload(b"int", &value.to_le_bytes()))
            }),
        LiteralValue::Number(value) => ValueRef::number(fnv1a_literal_payload(
            b"number",
            &value.to_bits().to_le_bytes(),
        )),
        LiteralValue::Text(value) => {
            ValueRef::string(fnv1a_literal_payload(b"text", value.as_bytes()))
        }
        LiteralValue::Error(error) => ValueRef::error(fnv1a_literal_payload(
            b"error",
            error.to_string().as_bytes(),
        )),
        LiteralValue::Array(array) => ValueRef::array(fnv1a_literal_payload(
            b"array",
            format!("{array:?}").as_bytes(),
        )),
        LiteralValue::Date(value) => {
            ValueRef::date_time(fnv1a_literal_payload(b"date", value.to_string().as_bytes()))
        }
        LiteralValue::DateTime(value) => ValueRef::date_time(fnv1a_literal_payload(
            b"datetime",
            value.to_string().as_bytes(),
        )),
        LiteralValue::Time(value) => {
            ValueRef::date_time(fnv1a_literal_payload(b"time", value.to_string().as_bytes()))
        }
        LiteralValue::Duration(value) => ValueRef::duration(fnv1a_literal_payload(
            b"duration",
            &value
                .num_nanoseconds()
                .unwrap_or(value.num_seconds())
                .to_le_bytes(),
        )),
        LiteralValue::Pending => ValueRef::pending(),
    }
}

fn fnv1a_literal_payload(tag: &[u8], bytes: &[u8]) -> u32 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for byte in tag.iter().chain(bytes) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    (hash as u32 ^ (hash >> 32) as u32) & 0x0fff_ffff
}

impl DependencyGraph {
    pub(crate) fn ingest_pipeline<'a>(
        &'a mut self,
        function_provider: &'a dyn FunctionProvider,
    ) -> IngestPipeline<'a> {
        let range_expansion_limit = self.range_expansion_limit();
        let policy = CollectPolicy {
            expand_small_ranges: true,
            range_expansion_limit,
            include_names: true,
        };
        self.ingest_pipeline_with_policy(function_provider, policy)
    }

    pub(crate) fn ingest_pipeline_with_policy<'a>(
        &'a mut self,
        function_provider: &'a dyn FunctionProvider,
        policy: CollectPolicy,
    ) -> IngestPipeline<'a> {
        self.make_ingest_pipeline(function_provider, policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, EvalConfig};
    use crate::test_workbook::TestWorkbook;
    use formualizer_parse::parser::parse;

    fn empty_names() -> NameRegistryView<'static> {
        NameRegistryView::new(|_, _| None)
    }

    fn read_projections_for(formula: &str, row: u32, col: u32) -> Vec<ReadProjection> {
        let mut sheet_registry = SheetRegistry::new();
        let sheet = sheet_registry.id_for("Sheet1");
        let ast = parse(formula).unwrap();
        compute_read_projections(
            &ast,
            CellRef::new(sheet, Coord::from_excel(row, col, true, true)),
            &sheet_registry,
            &empty_names(),
            Some(&crate::function_registry::GlobalRegistryFunctionProvider),
        )
        .unwrap()
    }

    #[test]
    fn formula_plane_ingest_read_projections_accept_function_arg_range() {
        let projections = read_projections_for("=SUM(A1:A10)", 1, 2);

        assert_eq!(
            projections,
            vec![ReadProjection {
                target_sheet_id: 0,
                rule: DirtyProjectionRule::AffineRange {
                    row_start: AxisProjection::Relative { offset: 0 },
                    row_end: AxisProjection::Relative { offset: 9 },
                    col_start: AxisProjection::Relative { offset: -1 },
                    col_end: AxisProjection::Relative { offset: -1 },
                },
            }]
        );
    }

    #[test]
    fn formula_plane_ingest_read_projections_accept_whole_column_function_arg_range() {
        let projections = read_projections_for("=SUM($A:$A)", 1, 2);

        assert_eq!(
            projections,
            vec![ReadProjection {
                target_sheet_id: 0,
                rule: DirtyProjectionRule::WholeColumnRange {
                    col_start: AxisProjection::Absolute { index: 0 },
                    col_end: AxisProjection::Absolute { index: 0 },
                },
            }]
        );
    }

    #[test]
    fn formula_plane_ingest_read_projections_reject_top_level_and_open_ranges() {
        let mut sheet_registry = SheetRegistry::new();
        let sheet = sheet_registry.id_for("Sheet1");
        let placement = CellRef::new(sheet, Coord::from_excel(1, 2, true, true));
        let top_level = parse("=A1:A10").unwrap();
        let top_level_whole_column = parse("=$A:$A").unwrap();
        let open_whole_column = parse("=SUM($A$1:$A)").unwrap();
        let whole_row = parse("=SUM($1:$1)").unwrap();
        let mixed_whole_column = parse("=SUM(A:$A)").unwrap();

        assert_eq!(
            compute_read_projections(
                &top_level,
                placement,
                &sheet_registry,
                &empty_names(),
                Some(&crate::function_registry::GlobalRegistryFunctionProvider)
            ),
            Err(ProjectionFallbackReason::UnsupportedDependencySummary)
        );
        assert_eq!(
            compute_read_projections(
                &top_level_whole_column,
                placement,
                &sheet_registry,
                &empty_names(),
                Some(&crate::function_registry::GlobalRegistryFunctionProvider),
            ),
            Err(ProjectionFallbackReason::UnsupportedDependencySummary)
        );
        assert_eq!(
            compute_read_projections(
                &open_whole_column,
                placement,
                &sheet_registry,
                &empty_names(),
                Some(&crate::function_registry::GlobalRegistryFunctionProvider),
            ),
            Err(ProjectionFallbackReason::UnsupportedDependencySummary)
        );
        assert_eq!(
            compute_read_projections(
                &whole_row,
                placement,
                &sheet_registry,
                &empty_names(),
                Some(&crate::function_registry::GlobalRegistryFunctionProvider)
            ),
            Err(ProjectionFallbackReason::UnsupportedDependencySummary)
        );
        // Whole-column ranges with mixed column anchors stay rejected to match
        // the dependency-summary analyzer.
        assert_eq!(
            compute_read_projections(
                &mixed_whole_column,
                placement,
                &sheet_registry,
                &empty_names(),
                Some(&crate::function_registry::GlobalRegistryFunctionProvider),
            ),
            Err(ProjectionFallbackReason::UnsupportedDependencySummary)
        );
    }

    #[test]
    fn formula_plane_ingest_read_projections_accept_mixed_anchor_ranges() {
        let mut sheet_registry = SheetRegistry::new();
        let sheet = sheet_registry.id_for("Sheet1");
        let placement = CellRef::new(sheet, Coord::from_excel(1, 2, true, true));

        // Running total `=SUM($A$1:$A1)`: absolute start row, relative end row.
        let running_total = parse("=SUM($A$1:$A1)").unwrap();
        let projections = compute_read_projections(
            &running_total,
            placement,
            &sheet_registry,
            &empty_names(),
            Some(&crate::function_registry::GlobalRegistryFunctionProvider),
        )
        .unwrap();
        assert_eq!(projections.len(), 1);
        assert_eq!(
            projections[0].rule,
            DirtyProjectionRule::AffineRange {
                row_start: AxisProjection::Absolute { index: 0 },
                row_end: AxisProjection::Relative { offset: 0 },
                col_start: AxisProjection::Absolute { index: 0 },
                col_end: AxisProjection::Absolute { index: 0 },
            }
        );

        // Tail read `=SUM($A1:$A$100)`: relative start row, absolute end row.
        let tail_read = parse("=SUM($A1:$A$100)").unwrap();
        let projections = compute_read_projections(
            &tail_read,
            placement,
            &sheet_registry,
            &empty_names(),
            Some(&crate::function_registry::GlobalRegistryFunctionProvider),
        )
        .unwrap();
        assert_eq!(projections.len(), 1);
        assert_eq!(
            projections[0].rule,
            DirtyProjectionRule::AffineRange {
                row_start: AxisProjection::Relative { offset: 0 },
                row_end: AxisProjection::Absolute { index: 99 },
                col_start: AxisProjection::Absolute { index: 0 },
                col_end: AxisProjection::Absolute { index: 0 },
            }
        );
    }

    /// The graph's own path leaves out what the formula plane asks, and nothing of the plan.
    #[test]
    fn a_planned_formula_depends_on_what_an_ingested_one_does() {
        crate::builtins::load_builtins();
        for formula in [
            "=A1+1",
            "=SUM(A1:B9,Sheet2!C:C)-$D$4*Sheet2!E5",
            "=IF(A1>0,VLOOKUP(A1,Sheet2!$A$1:$D$99,2,FALSE),\"\")",
            "=INDIRECT(\"A\"&B1)+A2",
            "=SUM(OFFSET(A1,1,1,B2,1))",
            "=SUM(A1:INDEX(B1:B30,C1))",
            "=1+INDEX(A1:C9,B2,2)",
            "=NOW()-A1",
            "=RAND()+RANDBETWEEN(1,A3)",
            "=LET(x,A1:A3,y,NOW(),SUM(x)+y)",
            "=MAP(A1:A3,LAMBDA(v,INDIRECT(v)))",
            "=LAMBDA(a,b,a+b)(A1,B2)",
            "=SUM({1,2;3,4}*A1:B2)",
            "=-A1%",
            "=NoSuchFunction(A1,B1:B3)+Missing",
            "=sumif(A1:A5,\"x\",B1)",
            "=1+2",
        ] {
            let plan_of = |whole: bool| {
                let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
                let sheet = engine.graph.sheet_id_mut("Sheet1");
                engine.graph.sheet_id_mut("Sheet2");
                let placement = CellRef::new(sheet, Coord::from_excel(20, 8, true, true));
                let input = FormulaAstInput::Tree(parse(formula).unwrap());
                let mut pipeline = engine.ingest_pipeline();
                let (at, id, plan) = if whole {
                    let it = pipeline.ingest_formula(input, placement, None).unwrap();
                    (it.placement, it.ast_id, it.dep_plan)
                } else {
                    let it = pipeline.plan_formula(input, placement).unwrap();
                    (it.placement, it.ast_id, it.dep_plan)
                };
                assert_eq!(at, placement);
                format!("{id:?} {plan:?}")
            };
            assert_eq!(plan_of(false), plan_of(true), "{formula}");
        }
    }

    #[test]
    fn engine_constructs_and_runs_ingest_pipeline() {
        let mut engine = Engine::new(TestWorkbook::new(), EvalConfig::default());
        let sheet = engine.graph.sheet_id_mut("Sheet1");
        let placement = CellRef::new(sheet, Coord::from_excel(1, 1, true, true));
        let ast = parse("=A1+1").unwrap();
        let mut pipeline = engine.ingest_pipeline();
        let ingested = pipeline
            .ingest_formula(FormulaAstInput::Tree(ast), placement, None)
            .unwrap();
        assert_eq!(ingested.placement, placement);
        assert_ne!(ingested.canonical_hash, 0);
    }
}
