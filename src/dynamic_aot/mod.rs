use crate::aot_inference::{self, Fact, Facts, Intrinsics, Signatures, VecMode};

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write,
    ops::ControlFlow,
};

use boa_ast::{
    Declaration, Expression, Script, Spanned, Statement, StatementListItem,
    declaration::{Binding, LexicalDeclaration, VarDeclaration},
    expression::{
        Identifier, NewTarget, Optional, OptionalOperationKind, This,
        access::{PropertyAccess, PropertyAccessField},
        ImportPhase,
        literal::{LiteralKind, PropertyDefinition},
        operator::{
            assign::{AssignOp, AssignTarget},
            binary::{ArithmeticOp, BinaryOp, LogicalOp, RelationalOp},
            unary::UnaryOp,
        },
    },
    function::{
        ArrowFunction, AsyncArrowFunction, AsyncFunctionDeclaration, AsyncFunctionExpression,
        ClassElement, ClassElementName, FormalParameterList, FunctionBody, FunctionDeclaration,
        FunctionExpression,
    },
    operations::{ContainsSymbol, bound_names, contains, lexically_declared_names, var_declared_names},
    pattern::{ArrayPatternElement, ObjectPatternElement, Pattern},
    property::{MethodDefinitionKind, PropertyName},
    scope::Scope,
    statement::{Block, Switch, Try, iteration::IterableLoopInitializer},
    visitor::{VisitWith, Visitor},
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

type Result<T> = std::result::Result<T, String>;
type Locals = HashMap<Sym, bool>;
pub const RUST_PREAMBLE: &str =
    "#![allow(unused_parens, unused_variables, unused_mut, unused_labels, unreachable_code, dead_code)]\nmod runtime;\nuse runtime::{JsResult, Value};\n";
pub const RUST_MAIN: &str =
    "fn main() -> std::process::ExitCode {\n match run() {\n Ok(_) => { runtime::promise::drain_jobs(); std::process::ExitCode::SUCCESS },\n Err(error) => { eprintln!(\"{error}\"); std::process::ExitCode::FAILURE }\n}\n}\n";

pub const TEST_MAIN: &str =
    "fn main() -> std::process::ExitCode {\n match run() {\n Ok(_) => { runtime::promise::drain_jobs(); std::process::ExitCode::SUCCESS },\n Err(error) => { runtime::report_test_error(&error); std::process::ExitCode::FAILURE }\n}\n}\n";

pub enum ModuleStatement {
    Item(StatementListItem),
    Default(Expression),
}

pub struct LoweredModuleBody {
    pub initialize: String,
    pub evaluate: String,
    pub uses_ferric_vm: bool,
    pub vm_needs_parser: bool,
}

#[allow(dead_code)]
pub fn lower_module_body(
    interner: &Interner,
    items: &[ModuleStatement],
    bindings: &[(Sym, usize, bool)],
    globals: Option<&[(Vec<u16>, bool)]>,
    has_await: bool,
    referrer: usize,
) -> Result<(String, String)> {
    let lowered = lower_module_body_with_vm(
        interner,
        items,
        bindings,
        globals,
        has_await,
        referrer,
        false,
        false,
        false,
    )?;
    Ok((lowered.initialize, lowered.evaluate))
}

pub fn lower_module_body_with_vm(
    interner: &Interner,
    items: &[ModuleStatement],
    bindings: &[(Sym, usize, bool)],
    globals: Option<&[(Vec<u16>, bool)]>,
    has_await: bool,
    referrer: usize,
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    specialize: bool,
) -> Result<LoweredModuleBody> {
    let mut compiler = Compiler::new(interner, specialize, true);
    compiler.strict = true;
    compiler.module_referrer = Some(referrer);
    compiler.asynchronous = has_await;
    compiler.receiver = "Value::Undefined";
    compiler.test_host = globals.is_some();
    compiler.allow_ferric_vm = allow_ferric_vm;
    compiler.uses_ferric_vm.set(force_ferric_vm);
    compiler.vm_needs_parser.set(force_ferric_vm);
    if specialize {
        let stmt_items: Vec<StatementListItem> = items
            .iter()
            .filter_map(|item| match item {
                ModuleStatement::Item(stmt) => Some(stmt.clone()),
                ModuleStatement::Default(_) => None,
            })
            .collect();
        let intrinsics = compiler.intrinsics;
        compiler.facts = Facts::infer(&stmt_items, std::iter::empty(), &compiler.signatures, intrinsics);
    }
    let mut locals = Locals::new();
    let mut initialize = String::new();
    for &(symbol, slot, mutable) in bindings {
        if symbol != Sym::DEFAULT_EXPORT
            && compiler.reserved(symbol)
            && compiler.name(symbol) != Some("readText")
        {
            return Err("module binding shadows a native built-in".into());
        }
        locals.insert(symbol, mutable);
        writeln!(initialize, "let v{} = bindings[{slot}].clone();", symbol.get()).unwrap();
    }
    for (index, (name, mutable)) in globals.unwrap_or_default().iter().enumerate() {
        if let Some(symbol) = interner.get(name.as_slice())
            && let std::collections::hash_map::Entry::Vacant(entry) = locals.entry(symbol)
        {
            entry.insert(*mutable);
            writeln!(initialize, "let v{} = globals[{index}].clone();", symbol.get()).unwrap();
        }
    }
    let has_using = items.iter().any(|item| {
        matches!(
            item,
            ModuleStatement::Item(StatementListItem::Declaration(d))
                if matches!(d.as_ref(), Declaration::Lexical(LexicalDeclaration::Using(_) | LexicalDeclaration::AwaitUsing(_)))
        )
    });
    let mut evaluate = initialize.clone();
    if has_using {
        writeln!(evaluate, "let mut _using_scope = runtime::extras::UsingScope::new();").unwrap();
        if has_await {
            writeln!(evaluate, "let _using_body_res: JsResult<()> = (async {{").unwrap();
        } else {
            writeln!(evaluate, "let _using_body_res: JsResult<()> = (|| -> JsResult<()> {{").unwrap();
        }
    }
    for item in items {
        match item {
            ModuleStatement::Item(item) => {
                if let Some((symbol, parameters, body, asynchronous, generator)) = general_function(item) {
                    let value = compiler.closure_gen(parameters, body, &locals, asynchronous, generator, FunctionKind::Ordinary, None)?;
                    let name = if symbol == Sym::DEFAULT_EXPORT {
                        "Value::static_text(&[100, 101, 102, 97, 117, 108, 116])".into()
                    } else {
                        compiler.text(symbol)
                    };
                    writeln!(initialize, "v{}.initialize(({value}).with_function_name({name}));", symbol.get()).unwrap();
                } else {
                    compiler.item(item, &mut locals, false, &mut evaluate)?;
                }
            }
            ModuleStatement::Default(expression) => {
                let mut value = compiler.expression(expression, &locals)?;
                if is_anonymous_function_def(expression) {
                    value = format!("({value}).with_function_name(Value::static_text(&[100, 101, 102, 97, 117, 108, 116]))");
                }
                writeln!(evaluate, "v{}.initialize({value});", Sym::DEFAULT_EXPORT.get()).unwrap();
            }
        }
    }
    if has_using {
        if has_await {
            writeln!(evaluate, "Ok(()) }}).await;").unwrap();
            writeln!(evaluate, "let _using_disp_res = _using_scope.dispose_async().await;").unwrap();
        } else {
            writeln!(evaluate, "Ok(()) }})();").unwrap();
            writeln!(evaluate, "let _using_disp_res = _using_scope.dispose();").unwrap();
        }
        writeln!(evaluate, "runtime::extras::UsingScope::finish(_using_body_res, _using_disp_res)?;").unwrap();
    }
    Ok(LoweredModuleBody {
        initialize,
        evaluate,
        uses_ferric_vm: compiler.uses_ferric_vm.get(),
        vm_needs_parser: compiler.vm_needs_parser.get(),
    })
}



pub struct LoweredScript {
    pub rust: String,
    pub uses_ferric_vm: bool,
    pub vm_needs_parser: bool,
}

#[allow(dead_code)]
pub fn lower(source: &str, specialize: bool) -> Result<String> {
    Ok(lower_with_vm(source, specialize, false, false)?.rust)
}

pub fn lower_with_vm(
    source: &str,
    specialize: bool,
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
) -> Result<LoweredScript> {
    lower_script_with_graph(source, specialize, allow_ferric_vm, force_ferric_vm, None)
}

pub fn lower_script_with_graph(
    source: &str,
    specialize: bool,
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    referrer: Option<usize>,
) -> Result<LoweredScript> {
    let preprocessed = ferricjs::preprocess_await_using(source);
    let source = preprocessed.as_ref();
    let mut interner = Interner::default();
    let script = Parser::new(Source::from_bytes(source))
        .parse_script(&Scope::new_global(), &mut interner)
        .map_err(|error| error.to_string())?;
    let items = script.statements().statements();
    let mut eval_finder = EvalOrDynamicFinder {
        eval: interner.get("eval"),
    };
    let has_direct_eval = allow_ferric_vm
        && items
            .iter()
            .any(|item| item.visit_with(&mut eval_finder).is_break());
    let has_global_this = force_ferric_vm
        && interner
            .get("globalThis")
            .is_some_and(|gt| items.iter().any(|item| {
                let mut f = EvalOrDynamicFinder { eval: Some(gt) };
                item.visit_with(&mut f).is_break()
            }));
    // Closures can mutate captured bindings, unwinding can bypass assignments,
    // and with can resolve identifiers to object properties at runtime.
    // Note: `new Function(...)` only accesses global scope, so it does not require shared_bindings.
    let shared_bindings = force_ferric_vm
        || has_direct_eval
        || items.iter().any(|item| {
            item.visit_with(&mut ClosureFinder).is_break() || item.visit_with(&mut SharedScopeFinder).is_break()
        });
    let lowered = lower_items(
        &script,
        &interner,
        specialize,
        shared_bindings,
        allow_ferric_vm,
        force_ferric_vm,
        has_global_this,
        referrer,
    );
    if shared_bindings {
        lowered
    } else {
        // Direct calls keep their specialized signatures. A function used as
        // a value requires the general calling convention and lexical slots.
        lowered.or_else(|original| {
            lower_items(&script, &interner, false, true, allow_ferric_vm, force_ferric_vm, has_global_this, referrer)
                .map_err(|_| original)
        })
    }
}

/// Compile separately parsed scripts into a shared native realm.
pub fn lower_test_scripts(preludes: &[String], entry: &str, referrer: Option<usize>) -> Result<String> {
    let (body, _) = lower_test_script_bodies(preludes.iter().map(String::as_str).chain([entry]), referrer)?;
    let install = script_module_setup(referrer);
    Ok(format!("{RUST_PREAMBLE}fn run() -> JsResult<Value> {{\n{install}{body}\nOk(Value::Undefined)\n}}\n{TEST_MAIN}"))
}

pub struct TestPrelude {
    pub rust: String,
    pub bindings: Vec<(Vec<u16>, bool)>,
}

pub fn lower_test_prelude(sources: &[String]) -> Result<TestPrelude> {
    let (mut body, bindings) = lower_test_script_bodies(sources.iter().map(String::as_str), None)?;
    let mut globals = Vec::with_capacity(bindings.len());
    body.push_str("Ok(vec![");
    for (symbol, name, mutable) in bindings {
        write!(body, "v{},", symbol.get()).unwrap();
        globals.push((name, mutable));
    }
    body.push_str("])\n");
    Ok(TestPrelude { rust: body, bindings: globals })
}

fn lower_test_script_bodies<'s>(sources: impl Iterator<Item = &'s str>, referrer: Option<usize>) -> Result<(String, Vec<(Sym, Vec<u16>, bool)>)> {
    let mut interner = Interner::default();
    let scripts = sources.map(|source| {
            let preprocessed = ferricjs::preprocess_await_using(source);
            Parser::new(Source::from_bytes(preprocessed.as_ref()))
                .parse_script(&Scope::new_global(), &mut interner)
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>>>()?;
    let mut compiler = Compiler::new(&interner, false, true);
    compiler.test_host = true;
    compiler.module_referrer = referrer;
    let mut locals = Locals::new();
    let mut out = String::new();
    // Allocate future global slots before emitting closures. The slots become
    // visible to JavaScript only when their own Script is instantiated.
    for script in &scripts {
        let mut declarations = Locals::new();
        for name in var_declared_names(script).into_iter().chain(lexically_declared_names(script)) {
            if !locals.contains_key(&name) {
                declarations.insert(name, true);
            }
        }
        for item in script.statements().statements() {
            if let StatementListItem::Declaration(declaration) = item
                && let Declaration::Lexical(LexicalDeclaration::Const(variables)) = declaration.as_ref()
            {
                for variable in variables.as_ref() {
                    if let Binding::Identifier(name) = variable.binding() {
                        declarations.insert(name.sym(), false);
                    }
                }
            }
        }
        for name in declarations.keys().copied().collect::<BTreeSet<_>>() {
            writeln!(out, "let v{} = runtime::Binding::pending_global();", name.get()).unwrap();
        }
        locals.extend(declarations);
    }
    for script in &scripts {
        compiler.strict = script.strict();
        let items = script.statements().statements();
        for name in var_declared_names(script).into_iter().collect::<BTreeSet<_>>() {
            writeln!(out, "v{}.initialize(Value::Undefined);", name.get()).unwrap();
            writeln!(out, "runtime::expose_global_binding({}, v{}.clone())?;", compiler.text(name), name.get()).unwrap();
        }
        for name in lexically_declared_names(script) {
            writeln!(out, "v{}.enter_tdz();", name.get()).unwrap();
        }
        compiler.initialize_functions(items, &locals, &mut out)?;
        for item in items {
            compiler.item(item, &mut locals, false, &mut out)?;
        }
    }
    let bindings = locals.into_iter().collect::<BTreeMap<_, _>>().into_iter()
        .map(|(symbol, mutable)| (symbol, interner.resolve_expect(symbol).utf16().to_vec(), mutable))
        .collect();
    Ok((out, bindings))
}

fn script_module_setup(referrer: Option<usize>) -> &'static str {
    if referrer.is_some() { "install_script_modules()?;\n" } else { "" }
}

fn lower_items(
    script: &Script,
    interner: &Interner,
    specialize: bool,
    shared_bindings: bool,
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    needs_global_eval: bool,
    referrer: Option<usize>,
) -> Result<LoweredScript> {
    let items = script.statements().statements();
    let specialize = specialize && !shared_bindings;
    let mut compiler = Compiler::new(interner, specialize, shared_bindings);
    compiler.allow_ferric_vm = allow_ferric_vm;
    compiler.force_ferric_vm = force_ferric_vm;
    compiler.uses_ferric_vm.set(force_ferric_vm);
    compiler.vm_needs_parser.set(needs_global_eval);
    compiler.strict = script.strict();
    compiler.module_referrer = referrer;
    let intrinsics = compiler.intrinsics;
    if !shared_bindings {
        for item in items {
            if let Some(function) = function(item) {
                let name = function.name().sym();
                if compiler.reserved(name)
                    || compiler
                        .functions
                        .insert(name, function.parameters().as_ref().len())
                        .is_some()
                {
                    return Err("direct functions require distinct non-host names".into());
                }
            }
        }
    }

    if specialize {
        let functions = items.iter().filter_map(function).collect::<Vec<_>>();
        compiler.signatures = aot_inference::signatures(items, &functions, intrinsics);
    }
    let mut body = String::new();
    if !shared_bindings {
        for item in items {
            if let Some(function) = function(item) {
                compiler.function(function, &mut body)?;
            }
        }
    }
    compiler.facts = if specialize {
        Facts::infer(items, std::iter::empty(), &compiler.signatures, intrinsics)
    } else {
        Facts::default()
    };
    body.push_str("fn run() -> JsResult<Value> {\n");
    if needs_global_eval {
        body.push_str("ferric_vm::install_globals()?;\n");
    }
    body.push_str(script_module_setup(referrer));
    let mut locals = Locals::new();
    if shared_bindings {
        compiler.declare_var_scope(var_declared_names(script), items, &Locals::new(), &mut locals, &mut body)?;
    }
    compiler.declare_shared_scope(items, &mut locals, &mut body)?;
    for item in items {
        if function(item).is_none() {
            compiler.item(item, &mut locals, false, &mut body)?;
        }
    }
    body.push_str("Ok(Value::Undefined)\n}\n");
    body.push_str(RUST_MAIN);
    let mut out = String::from(RUST_PREAMBLE);
    if compiler.uses_ferric_vm.get() {
        out.push_str("mod ferric_vm;\n");
    }
    out.push_str(&body);
    Ok(LoweredScript {
        rust: out,
        uses_ferric_vm: compiler.uses_ferric_vm.get(),
        vm_needs_parser: compiler.vm_needs_parser.get(),
    })
}

fn function(item: &StatementListItem) -> Option<&FunctionDeclaration> {
    if let StatementListItem::Declaration(declaration) = item
        && let Declaration::FunctionDeclaration(function) = declaration.as_ref()
    {
        return Some(function);
    }
    None
}

fn general_function(item: &StatementListItem) -> Option<(Sym, &FormalParameterList, &FunctionBody, bool, bool)> {
    let StatementListItem::Declaration(declaration) = item else {
        return None;
    };
    match declaration.as_ref() {
        Declaration::FunctionDeclaration(function) => {
            Some((function.name().sym(), function.parameters(), function.body(), false, false))
        }
        Declaration::AsyncFunctionDeclaration(function) => {
            Some((function.name().sym(), function.parameters(), function.body(), true, false))
        }
        Declaration::GeneratorDeclaration(function) => {
            Some((function.name().sym(), function.parameters(), function.body(), false, true))
        }
        Declaration::AsyncGeneratorDeclaration(function) => {
            Some((function.name().sym(), function.parameters(), function.body(), true, true))
        }
        _ => None,
    }
}


mod assign_targets;
mod assignments;
mod calls;
mod classes;
mod closures;
mod completion;
mod control_flow;
mod compiler;
mod destructuring;
mod expressions;
mod typed_expressions;
mod vec_expressions;
mod functions;
mod helpers;
mod literal_expressions;
mod loop_fast_paths;
mod loops;
mod named_calls;
mod number_expressions;
mod op_expressions;
mod statements;
mod visitors;
mod vm_precompile;

use assignments::{
    compound_assignment_code, compound_to_binary, int_compound_code, numeric_compound_code,
};
use compiler::{BindMode, Compiler, ControlTarget, FunctionKind, Transfer};
use helpers::{
    arithmetic, at, binary_code, bitwise_helper, dynamic_function_kind,
    is_anonymous_function_def, number, numeric_comparison, unwrap_parens_expr,
};
use loops::contains_assign_to;
use named_calls::{array_ctor_single_arg, math_call};
use visitors::{ClosureFinder, EvalOrDynamicFinder, ReferencedNames, SharedScopeFinder};
