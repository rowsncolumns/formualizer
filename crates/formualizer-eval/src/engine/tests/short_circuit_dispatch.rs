//! Regression tests for lazy dispatch of `FnCaps::SHORT_CIRCUIT` functions.
//!
//! `Function::dispatch` must not eagerly materialize arguments of
//! short-circuit functions: doing so executes reads (and arbitrary
//! subexpressions) in untaken branches, defeating the documented
//! short-circuit semantics and double-evaluating taken branches. This is
//! load-bearing for live-edge collection (RFC #112 Stage 1): untaken branches
//! must produce no observable reads.

use crate::test_workbook::TestWorkbook;
use formualizer_common::LiteralValue;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
struct CountFn(Arc<AtomicUsize>);
impl crate::function::Function for CountFn {
    fn caps(&self) -> crate::function::FnCaps {
        crate::function::FnCaps::PURE
    }
    fn name(&self) -> &'static str {
        "COUNTING"
    }
    fn min_args(&self) -> usize {
        0
    }
    fn eval<'a, 'b, 'c>(
        &self,
        _args: &'c [crate::traits::ArgumentHandle<'a, 'b>],
        _ctx: &dyn crate::traits::FunctionContext<'b>,
    ) -> Result<crate::traits::CalcValue<'b>, formualizer_common::ExcelError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(crate::traits::CalcValue::Scalar(LiteralValue::Int(7)))
    }
}

fn harness() -> (TestWorkbook, Arc<AtomicUsize>) {
    let counter = Arc::new(AtomicUsize::new(0));
    let wb = TestWorkbook::new()
        .with_function(Arc::new(crate::builtins::logical::IfFn))
        .with_function(Arc::new(CountFn(counter.clone())));
    (wb, counter)
}

fn eval(wb: &TestWorkbook, formula: &str) -> LiteralValue {
    let interp = wb.interpreter();
    let ast = formualizer_parse::parser::parse(formula).unwrap();
    interp.evaluate_ast(&ast).unwrap().into_literal()
}

#[test]
fn if_untaken_branch_is_not_evaluated_through_dispatch() {
    let (wb, counter) = harness();

    let v = eval(&wb, "=IF(TRUE,1,COUNTING())");
    assert_eq!(v, LiteralValue::Number(1.0));
    assert_eq!(
        counter.load(Ordering::SeqCst),
        0,
        "untaken IF branch must not be evaluated"
    );

    let v = eval(&wb, "=IF(FALSE,1,COUNTING())");
    assert_eq!(v, LiteralValue::Int(7));
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "taken IF branch must be evaluated exactly once"
    );
}

#[test]
fn if_arity_error_is_preserved_with_lazy_dispatch() {
    let (wb, counter) = harness();
    let v = eval(&wb, "=IF(COUNTING())");
    match v {
        LiteralValue::Error(e) => {
            assert_eq!(e.kind, formualizer_common::ExcelErrorKind::Na);
        }
        other => panic!("expected #N/A arity error, got {other:?}"),
    }
    assert_eq!(
        counter.load(Ordering::SeqCst),
        0,
        "arity failure must not evaluate arguments"
    );
}

/* ──────────── eager validation must not re-evaluate arguments ─────────── */

#[test]
fn non_short_circuit_dispatch_evaluates_each_argument_subtree_once() {
    // The eager-validation sibling of the SHORT_CIRCUIT bug: for
    // non-short-circuit functions, `Function::dispatch` runs
    // `validate_and_prepare`, which evaluates every argument — and then
    // discards the prepared args before `eval` evaluates them again. Without
    // the `ArgumentHandle::value` memo this compounded to 2^depth
    // evaluations of the innermost node for nested calls (measured: depth
    // 12 ⇒ 4096 evaluations of COUNTING() inside nested SUMs). Pin: exactly
    // one evaluation regardless of nesting depth.
    use crate::engine::{Engine, EvalConfig};
    use formualizer_parse::parser::parse;

    for depth in [1usize, 4, 12] {
        let counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(crate::builtins::math::SumFn))
            .with_function(Arc::new(CountFn(counter.clone())));
        let mut engine = Engine::new(wb, EvalConfig::default());
        let mut f = "COUNTING()".to_string();
        for _ in 0..depth {
            f = format!("SUM({f})");
        }
        engine
            .set_cell_formula("Sheet1", 1, 1, parse(format!("={f}").as_str()).unwrap())
            .unwrap();
        engine.evaluate_all().unwrap();
        assert_eq!(
            counter.load(Ordering::SeqCst),
            1,
            "depth {depth}: dispatch validation must not re-evaluate argument subtrees"
        );
    }
}

/// The same where an argument is asked again in what form it comes: a function that adds or tests
/// its arguments first takes the value, and of a text, a logical or nothing asks whether a cell
/// holds it; `LET` binds a name to the cell it stands for. Each level doubled the work under it: a
/// `LET` 22 deep took two seconds.
#[test]
fn a_nest_works_out_each_argument_once() {
    use crate::builtins::{lambda::LetFn, logical, logical_ext, lookup, math::SumFn};
    use crate::engine::{Engine, EvalConfig};
    use formualizer_parse::parser::parse;

    for (innermost, level) in [
        (r#"IF(COUNTING()=7,"a","b")"#, r#"LET(x,_,x&"c")"#),
        ("COUNTING()=7", "IF(AND(_),TRUE,FALSE)"),
        ("COUNTING()=7", "LET(x,1,IF(AND(_),TRUE,FALSE))"),
        ("COUNTING()=7", "LET(x,_,OR(x))"),
        ("COUNTING()", "SUM(IF(_>0,A1,A2))"),
        ("COUNTING()=7", "AND(CHOOSE(1,_))"),
        ("COUNTING()=7", "OR(SWITCH(1,1,_))"),
        ("COUNTING()=7", "OR(IFS(TRUE,_))"),
    ] {
        let counter = Arc::new(AtomicUsize::new(0));
        let wb = TestWorkbook::new()
            .with_function(Arc::new(LetFn))
            .with_function(Arc::new(logical::IfFn))
            .with_function(Arc::new(logical::AndFn))
            .with_function(Arc::new(logical::OrFn))
            .with_function(Arc::new(logical_ext::IfsFn))
            .with_function(Arc::new(logical_ext::SwitchFn))
            .with_function(Arc::new(lookup::ChooseFn))
            .with_function(Arc::new(SumFn))
            .with_function(Arc::new(CountFn(counter.clone())));
        let mut engine = Engine::new(wb, EvalConfig::default());
        for row in [1, 2] {
            engine
                .set_cell_value("Sheet1", row, 1, LiteralValue::Text("7".to_string()))
                .unwrap();
        }
        let formula = (0..12).fold(innermost.to_string(), |inner, _| level.replace('_', &inner));
        engine
            .set_cell_formula("Sheet1", 1, 2, parse(format!("={formula}")).unwrap())
            .unwrap();
        engine.evaluate_all().unwrap();
        let answer = engine.get_cell_value("Sheet1", 1, 2);
        assert!(
            !matches!(answer, None | Some(LiteralValue::Error(_))),
            "{level}: {answer:?}"
        );
        assert_eq!(counter.load(Ordering::SeqCst), 1, "{level}, 12 deep");
    }
}
