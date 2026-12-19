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
) -> Result<LoweredModuleBody> {
    let mut compiler = Compiler::new(interner, false, true);
    compiler.strict = true;
    compiler.module_referrer = Some(referrer);
    compiler.asynchronous = has_await;
    compiler.receiver = "Value::Undefined";
    compiler.test_host = globals.is_some();
    compiler.allow_ferric_vm = allow_ferric_vm;
    compiler.uses_ferric_vm.set(force_ferric_vm);
    compiler.vm_needs_parser.set(force_ferric_vm);
    let mut locals = Locals::new();
    let mut initialize = String::new();
    for &(symbol, slot, mutable) in bindings {
        if symbol != Sym::DEFAULT_EXPORT && compiler.reserved(symbol) {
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
    let mut evaluate = initialize.clone();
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
    Ok(LoweredModuleBody {
        initialize,
        evaluate,
        uses_ferric_vm: compiler.uses_ferric_vm.get(),
        vm_needs_parser: compiler.vm_needs_parser.get(),
    })
}


struct SharedScopeFinder;

impl Visitor<'_> for SharedScopeFinder {
    type BreakTy = ();

    fn visit_try(&mut self, _: &Try) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_with(&mut self, _: &boa_ast::statement::With) -> ControlFlow<()> {
        ControlFlow::Break(())
    }
}

struct ClosureFinder;

impl Visitor<'_> for ClosureFinder {
    type BreakTy = ();

    fn visit_arrow_function(&mut self, _: &ArrowFunction) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_function_expression(&mut self, _: &FunctionExpression) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_async_arrow_function(&mut self, _: &AsyncArrowFunction) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_async_function_expression(&mut self, _: &AsyncFunctionExpression) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_async_function_declaration(&mut self, _: &AsyncFunctionDeclaration) -> ControlFlow<()> {
        ControlFlow::Break(())
    }
}

#[derive(Default)]
struct ReferencedNames {
    bindings: BTreeSet<Sym>,
    receiver: bool,
    new_target: bool,
}

impl Visitor<'_> for ReferencedNames {
    type BreakTy = std::convert::Infallible;

    fn visit_this(&mut self, _: &This) -> ControlFlow<Self::BreakTy> {
        self.receiver = true;
        ControlFlow::Continue(())
    }

    fn visit_new_target(&mut self, _: &NewTarget) -> ControlFlow<Self::BreakTy> {
        self.new_target = true;
        ControlFlow::Continue(())
    }

    fn visit_identifier(&mut self, name: &Identifier) -> ControlFlow<Self::BreakTy> {
        self.bindings.insert(name.sym());
        ControlFlow::Continue(())
    }

    fn visit_super_property_access(
        &mut self,
        node: &boa_ast::expression::access::SuperPropertyAccess,
    ) -> ControlFlow<Self::BreakTy> {
        self.receiver = true;
        node.visit_with(self)
    }

    fn visit_super_call(
        &mut self,
        node: &boa_ast::expression::SuperCall,
    ) -> ControlFlow<Self::BreakTy> {
        self.receiver = true;
        self.new_target = true;
        node.visit_with(self)
    }
}

pub struct LoweredScript {
    pub rust: String,
    pub uses_ferric_vm: bool,
    pub vm_needs_parser: bool,
}

struct EvalOrDynamicFinder {
    eval: Option<Sym>,
}

impl Visitor<'_> for EvalOrDynamicFinder {
    type BreakTy = ();

    fn visit_identifier(&mut self, name: &Identifier) -> ControlFlow<()> {
        if Some(name.sym()) == self.eval {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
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
            Parser::new(Source::from_bytes(source))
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum FunctionKind {
    Ordinary,
    Arrow,
    Method,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BindMode {
    Initialize,
    AssignVar,
    AssignExpr,
}

struct Compiler<'a> {
    interner: &'a Interner,
    functions: HashMap<Sym, usize>,
    facts: Facts,
    intrinsics: Intrinsics,
    specialize: bool,
    signatures: Signatures,
    borrowed_arrays: std::collections::HashSet<Sym>,
    unboxed_vec_params: HashMap<Sym, VecMode>,
    int_overrides: std::collections::HashSet<Sym>,
    returns_int: bool,
    returns_number: bool,
    returns_number_opt: bool,
    returns_boolean: bool,
    control_targets: Vec<ControlTarget>,
    completion_boundary: Option<usize>,
    shared_bindings: bool,
    with_scopes: Vec<String>,
    with_binding_depths: HashMap<Sym, usize>,
    asynchronous: bool,
    in_async_generator: bool,
    strict: bool,
    receiver: &'static str,
    new_target: &'static str,
    home_object: Option<&'static str>,
    super_ctor: Option<&'static str>,
    pending_label: Option<Sym>,
    private_ids: HashMap<Sym, u64>,
    next_private_id: std::rc::Rc<std::cell::Cell<u64>>,
    test_host: bool,
    module_referrer: Option<usize>,
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    uses_ferric_vm: std::cell::Cell<bool>,
    vm_needs_parser: std::cell::Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlTarget {
    Loop(Option<Sym>),
    Switch,
    Label(Sym),
}

#[derive(Clone, Copy)]
enum Transfer {
    Break,
    Continue,
}

impl<'a> Compiler<'a> {
    fn new(interner: &'a Interner, specialize: bool, shared_bindings: bool) -> Self {
        let intrinsics = Intrinsics {
            length: interner.get("length"),
            number: interner.get("Number"),
            infinity: interner.get("Infinity"),
            nan: interner.get("NaN"),
            undefined: interner.get("undefined"),
            array: interner.get("Array"),
            fill: interner.get("fill"),
            slice: interner.get("slice"),
            split: interner.get("split"),
            push: interner.get("push"),
            pop: interner.get("pop"),
            parse_int: interner.get("parseInt"),
            math: interner.get("Math"),
            object: interner.get("Object"),
            keys: interner.get("keys"),
            char_code_at: interner.get("charCodeAt"),
            trim: interner.get("trim"),
            char_at: interner.get("charAt"),
            index_of: interner.get("indexOf"),
            last_index_of: interner.get("lastIndexOf"),
            substring: interner.get("substring"),
            string: interner.get("String"),
        };
        Self {
            intrinsics,
            interner,
            functions: HashMap::new(),
            facts: Facts::default(),
            signatures: Signatures::default(),
            borrowed_arrays: std::collections::HashSet::new(),
            unboxed_vec_params: HashMap::new(),
            int_overrides: std::collections::HashSet::new(),
            returns_int: false,
            returns_number: false,
            returns_number_opt: false,
            returns_boolean: false,
            control_targets: Vec::new(),
            completion_boundary: None,
            shared_bindings,
            with_scopes: Vec::new(),
            with_binding_depths: HashMap::new(),
            asynchronous: false,
            in_async_generator: false,
            strict: false,
            receiver: "runtime::global_this()",
            new_target: "Value::Undefined",
            home_object: None,
            super_ctor: None,
            pending_label: None,
            private_ids: HashMap::new(),
            next_private_id: std::rc::Rc::new(std::cell::Cell::new(1)),
            test_host: false,
            module_referrer: None,
            specialize,
            allow_ferric_vm: false,
            force_ferric_vm: false,
            uses_ferric_vm: std::cell::Cell::new(false),
            vm_needs_parser: std::cell::Cell::new(false),
        }
    }

    fn name(&self, symbol: Sym) -> Option<&str> {
        self.interner.resolve_expect(symbol).utf8()
    }

    fn error_name(&self, symbol: Sym) -> Option<&str> {
        self.name(symbol).filter(|name| matches!(*name,
            "Error" | "EvalError" | "RangeError" | "ReferenceError" | "SyntaxError" | "TypeError" | "URIError"
        ))
    }

    fn reserved(&self, symbol: Sym) -> bool {
        matches!(
            self.name(symbol),
            Some(
                "console"
                    | "Number"
                    | "String"
                    | "Array"
                    | "Object"
                    | "Math"
                    | "parseInt"
                    | "readText"
                    | "undefined"
                    | "Infinity"
                    | "NaN"
                    | "Error"
                    | "performance"
                    | "Promise"
                    | "JSON"
            )
        )
    }

    fn can_resolve_global_property(&self, symbol: Sym) -> bool {
        // Keep unavailable standard and harness bindings visible as lowering
        // gaps. Treating them as absent would give misleading negative passes.
        self.shared_bindings && !self.reserved(symbol) && self.error_name(symbol).is_none()
            && !matches!(self.name(symbol), Some(
                "Intl" | "eval" | "globalThis" |
                "escape" | "unescape" | "$262" | "$DONE" | "print"
            ))
    }

    fn binding(&self, locals: &mut Locals, name: Sym, mutable: bool) -> Result<()> {
        if !self.shared_bindings
            && (self.reserved(name) || self.functions.contains_key(&name) || locals.contains_key(&name))
        {
            return Err("shadowed or reserved binding is outside the native subset".into());
        }
        locals.insert(name, mutable);
        Ok(())
    }

    fn function(&mut self, function: &FunctionDeclaration, out: &mut String) -> Result<()> {
        let mut locals = Locals::new();
        let mut parameters = Vec::new();
        for parameter in function.parameters().as_ref() {
            if parameter.init().is_some() || parameter.is_rest_param() {
                return Err("default and rest parameters are outside the native subset".into());
            }
            let Binding::Identifier(name) = parameter.variable().binding() else {
                return Err("destructured parameters are outside the native subset".into());
            };
            self.binding(&mut locals, name.sym(), true)?;
            parameters.push(name.sym());
        }
        let symbol = function.name().sym();
        let signature = self.signatures.get(&symbol);
        let parameter_facts = parameters
            .iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    *name,
                    signature.map_or(Fact::Generic, |signature| signature.parameters[index]),
                )
            })
            .collect::<Vec<_>>();
        self.returns_int = signature.is_some_and(|signature| signature.returns == Fact::Int);
        self.returns_number = signature.is_some_and(|signature| signature.returns == Fact::Number);
        self.returns_number_opt =
            signature.is_some_and(|signature| signature.returns == Fact::NumberOrUndefined);
        self.returns_boolean =
            signature.is_some_and(|signature| signature.returns == Fact::Boolean);
        self.facts = if self.specialize {
            let param_tuples = parameters.iter().enumerate().filter_map(|(index, name)| {
                signature
                    .and_then(|s| s.parameter_tuples.get(index))
                    .and_then(|t| t.as_ref().map(|tup| (*name, tup.clone())))
            });
            Facts::infer_with_tuples(
                function.body().statements(),
                parameter_facts.iter().copied(),
                param_tuples,
                &self.signatures,
                self.intrinsics,
            )
        } else {
            Facts::default()
        };
        self.borrowed_arrays.clear();
        self.unboxed_vec_params.clear();
        self.int_overrides.clear();
        let mut setup = String::new();
        let args = parameter_facts
            .iter()
            .enumerate()
            .map(|(index, (sym, fact))| {
                let name = sym.get();
                if self.shared_bindings {
                    writeln!(setup, "let v{name} = runtime::Binding::new(p{name});").unwrap();
                    return format!("p{name}: Value");
                }
                let vec_mode = signature
                    .and_then(|s| s.param_vec_mode.get(index).copied())
                    .unwrap_or(VecMode::None);
                if vec_mode == VecMode::Ref {
                    self.unboxed_vec_params.insert(*sym, VecMode::Ref);
                    return format!("v{name}: &[f64]");
                }
                if vec_mode == VecMode::MutRef {
                    self.unboxed_vec_params.insert(*sym, VecMode::MutRef);
                    return format!("v{name}: &mut Vec<f64>");
                }
                if vec_mode == VecMode::U8Ref {
                    self.unboxed_vec_params.insert(*sym, VecMode::U8Ref);
                    return format!("v{name}: &[u8]");
                }
                if vec_mode == VecMode::U8MutRef {
                    self.unboxed_vec_params.insert(*sym, VecMode::U8MutRef);
                    return format!("v{name}: &mut Vec<u8>");
                }
                if vec_mode == VecMode::I32MutRef {
                    self.unboxed_vec_params.insert(*sym, VecMode::I32MutRef);
                    return format!("v{name}: &mut Vec<i32>");
                }
                let reassigned = signature
                    .and_then(|s| s.parameter_reassigned.get(index).copied())
                    .unwrap_or(true);
                if fact.is_array() && self.facts.binding(*sym).is_array() && !reassigned {
                    self.borrowed_arrays.insert(*sym);
                    return format!("v{name}: &runtime::ArrayHandle");
                }
                let (representation, variant) = match fact {
                    Fact::Int => ("i64", "Int"),
                    Fact::Number => ("f64", "Number"),
                    Fact::NumberOrUndefined => ("Option<f64>", "NumberOpt"),
                    Fact::Boolean => ("bool", "Bool"),
                    Fact::Array | Fact::U8Array | Fact::NumberArray | Fact::NumberMatrix => {
                        ("runtime::ArrayHandle", "Array")
                    }
                    _ => return format!("mut v{name}: Value"),
                };
                if self.facts.binding(*sym) == *fact
                    || (fact.is_array() && self.facts.binding(*sym).is_array())
                {
                    format!("mut v{name}: {representation}")
                } else {
                    if *fact == Fact::Int {
                        writeln!(setup, "let mut v{name} = Value::Number(p{name} as f64);").unwrap();
                    } else if *fact == Fact::NumberOrUndefined {
                        writeln!(
                            setup,
                            "let mut v{name} = p{name}.map_or(Value::Undefined, Value::Number);"
                        )
                        .unwrap();
                    } else {
                        writeln!(setup, "let mut v{name} = Value::{variant}(p{name});").unwrap();
                    }
                    format!("p{name}: {representation}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let return_type = if self.returns_int {
            "i64"
        } else if self.returns_number {
            "f64"
        } else if self.returns_number_opt {
            "Option<f64>"
        } else if self.returns_boolean {
            "bool"
        } else {
            "Value"
        };
        writeln!(
            out,
            "#[inline]\nfn f{}({args}) -> JsResult<{return_type}> {{",
            symbol.get()
        )
        .unwrap();
        out.push_str(&setup);
        let enclosing_strict = self.strict;
        self.strict |= function.body().strict();
        self.try_emit_u31_mod_fast_path(
            function.body().statements(),
            &parameter_facts,
            &locals,
            out,
        )?;
        let body = self.statement_list(function.body().statements(), &mut locals, true, out);
        self.strict = enclosing_strict;
        body?;
        if self.returns_boolean {
            out.push_str("Ok(false)\n");
        } else if !self.returns_int && !self.returns_number && !self.returns_number_opt {
            out.push_str("Ok(Value::Undefined)\n");
        }
        out.push_str("}\n");
        self.borrowed_arrays.clear();
        self.unboxed_vec_params.clear();
        self.int_overrides.clear();
        Ok(())
    }

    fn extract_cond_alias(item: &StatementListItem) -> Option<(Sym, &Expression, Sym, Sym, bool)> {
        let StatementListItem::Declaration(declaration) = item else {
            return None;
        };
        let Declaration::Lexical(lex) = declaration.as_ref() else {
            return None;
        };
        let (variables, mutable) = match lex {
            LexicalDeclaration::Let(v) => (v.as_ref(), true),
            LexicalDeclaration::Const(v) => (v.as_ref(), false),
            _ => return None,
        };
        let [variable] = variables else {
            return None;
        };
        let Binding::Identifier(name) = variable.binding() else {
            return None;
        };
        let init = variable.init()?;
        let Expression::Conditional(cond) = unwrap_parens_expr(init) else {
            return None;
        };
        let Expression::Identifier(a) = unwrap_parens_expr(cond.if_true()) else {
            return None;
        };
        let Expression::Identifier(b) = unwrap_parens_expr(cond.if_false()) else {
            return None;
        };
        Some((name.sym(), cond.condition(), a.sym(), b.sym(), mutable))
    }

    fn statement_list(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        self.statement_list_with_parameters(items, locals, in_function, out, &Locals::new())
    }

    fn statement_list_with_parameters(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
        parameters: &Locals,
    ) -> Result<()> {
        self.declare_shared_scope_with_parameters(items, locals, out, parameters)?;
        let has_using = items.iter().any(|item| {
            matches!(
                item,
                StatementListItem::Declaration(d)
                    if matches!(d.as_ref(), Declaration::Lexical(LexicalDeclaration::Using(_) | LexicalDeclaration::AwaitUsing(_)))
            )
        });
        if has_using {
            writeln!(out, "let mut _using_scope = runtime::extras::UsingScope::new();").unwrap();
        }
        let mut idx = 0;
        while idx < items.len() {
            if self.specialize
                && idx + 1 < items.len()
                && let Some((x, c1, a1, b1, m1)) = Self::extract_cond_alias(&items[idx])
                && let Some((y, c2, a2, b2, m2)) = Self::extract_cond_alias(&items[idx + 1])
                && a1 == b2
                && b1 == a2
                && ((self.facts.is_cond_ref_alias(x) && self.facts.is_cond_mut_alias(y))
                    || (self.facts.is_cond_mut_alias(x) && self.facts.is_cond_ref_alias(y)))
            {
                let cond = if self.facts.expression(c1) == Fact::Boolean {
                    self.boolean_expression(c1, locals)?
                } else {
                    format!("({}).truthy()", self.expression(c1, locals)?)
                };
                let cond2 = if self.facts.expression(c2) == Fact::Boolean {
                    self.boolean_expression(c2, locals)?
                } else {
                    format!("({}).truthy()", self.expression(c2, locals)?)
                };
                if cond == cond2 {
                    let is_u8 = self.facts.is_unboxed_u8_vec(a1);
                    let (ref_ty, mut_ty, ref_mode, mut_mode) = if is_u8 {
                        ("&[u8]", "&mut Vec<u8>", VecMode::U8Ref, VecMode::U8MutRef)
                    } else {
                        ("&[f64]", "&mut Vec<f64>", VecMode::Ref, VecMode::MutRef)
                    };
                    if self.facts.is_cond_ref_alias(x) {
                        writeln!(
                            out,
                            "let (v{}, v{}): ({ref_ty}, {mut_ty}) = if {cond} {{ (&v{}, &mut v{}) }} else {{ (&v{}, &mut v{}) }};",
                            x.get(),
                            y.get(),
                            a1.get(),
                            b1.get(),
                            b1.get(),
                            a1.get()
                        )
                        .unwrap();
                        self.unboxed_vec_params.insert(x, ref_mode);
                        self.unboxed_vec_params.insert(y, mut_mode);
                    } else {
                        writeln!(
                            out,
                            "let (v{}, v{}): ({mut_ty}, {ref_ty}) = if {cond} {{ (&mut v{}, &v{}) }} else {{ (&mut v{}, &v{}) }};",
                            x.get(),
                            y.get(),
                            a1.get(),
                            b1.get(),
                            b1.get(),
                            a1.get()
                        )
                        .unwrap();
                        self.unboxed_vec_params.insert(x, mut_mode);
                        self.unboxed_vec_params.insert(y, ref_mode);
                    }
                    self.binding(locals, x, m1)?;
                    self.binding(locals, y, m2)?;
                    idx += 2;
                    continue;
                }
            }
            self.item(&items[idx], locals, in_function, out)?;
            idx += 1;
        }
        if has_using {
            if self.asynchronous {
                writeln!(out, "_using_scope.dispose_async().await?;").unwrap();
            } else {
                writeln!(out, "_using_scope.dispose()?;").unwrap();
            }
        }
        Ok(())
    }

    fn declare_shared_scope(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        out: &mut String,
    ) -> Result<()> {
        self.declare_shared_scope_with_parameters(items, locals, out, &Locals::new())
    }

    fn declare_shared_scope_with_parameters(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        out: &mut String,
        parameters: &Locals,
    ) -> Result<()> {
        if !self.shared_bindings {
            return Ok(());
        }
        let mut declarations = Locals::new();
        for item in items {
            if let Some((symbol, _, _, _, _)) = general_function(item) {
                if !parameters.contains_key(&symbol) && !declarations.contains_key(&symbol) {
                    self.binding(&mut declarations, symbol, true)?;
                    writeln!(out, "let v{} = runtime::Binding::uninitialized();", symbol.get())
                        .unwrap();
                }
                continue;
            }
            let StatementListItem::Declaration(declaration) = item else {
                continue;
            };
            if let Declaration::ClassDeclaration(class) = declaration.as_ref() {
                let sym = class.name().sym();
                self.binding(&mut declarations, sym, true)?;
                writeln!(out, "let mut v{} = runtime::Binding::uninitialized();", sym.get())
                    .unwrap();
                continue;
            }
            let Declaration::Lexical(lexical) = declaration.as_ref() else {
                continue;
            };
            let (variables, mutable) = match lexical {
                LexicalDeclaration::Let(variables) => (variables, true),
                LexicalDeclaration::Const(variables)
                | LexicalDeclaration::Using(variables)
                | LexicalDeclaration::AwaitUsing(variables) => (variables, false),
            };
            for variable in variables.as_ref() {
                for name in bound_names(variable.binding()) {
                    self.binding(&mut declarations, name, mutable)?;
                    writeln!(out, "let mut v{} = runtime::Binding::uninitialized();", name.get())
                        .unwrap();
                }
            }
        }
        self.record_with_bindings(declarations.keys().copied());
        locals.extend(declarations);
        self.initialize_functions(items, locals, out)
    }

    fn initialize_functions(&self, items: &[StatementListItem], locals: &Locals, out: &mut String) -> Result<()> {
        for (symbol, parameters, body, asynchronous, generator) in items.iter().filter_map(general_function) {
            let value = self.closure_gen(parameters, body, locals, asynchronous, generator, FunctionKind::Ordinary, None)?;
            let name = self.text(symbol);
            writeln!(out, "v{}.initialize(({value}).with_function_name({name}));", symbol.get()).unwrap();
        }
        Ok(())
    }

    fn declare_var_scope(
        &self,
        names: impl IntoIterator<Item = Sym>,
        items: &[StatementListItem],
        parameters: &Locals,
        locals: &mut Locals,
        out: &mut String,
    ) -> Result<()> {
        let functions: BTreeSet<_> = items.iter().filter_map(general_function)
            .map(|(symbol, _, _, _, _)| symbol).collect();
        for symbol in names.into_iter().collect::<BTreeSet<_>>() {
            if parameters.contains_key(&symbol) || functions.contains(&symbol) {
                continue;
            }
            locals.insert(symbol, true);
            writeln!(out, "let v{} = runtime::Binding::new(Value::Undefined);", symbol.get())
                .unwrap();
        }
        Ok(())
    }

    fn variable_statement(&self, declaration: &VarDeclaration, locals: &Locals, out: &mut String) -> Result<()> {
        for variable in declaration.0.as_ref() {
            match variable.binding() {
                Binding::Identifier(name) => {
                    if let Some(initializer) = variable.init() {
                        let value = self.expression(initializer, locals)?;
                        self.emit_bind_identifier(name.sym(), &value, locals, BindMode::AssignVar, out)?;
                    }
                }
                Binding::Pattern(pattern) => {
                    let initializer = variable.init().ok_or("var destructuring requires an initializer")?;
                    let value = self.expression(initializer, locals)?;
                    self.emit_bind_pattern(pattern, &value, locals, BindMode::AssignVar, out)?;
                }
            }
        }
        Ok(())
    }

    fn item(
        &mut self,
        item: &StatementListItem,
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match item {
            StatementListItem::Statement(statement) => {
                self.statement(statement, locals, in_function, out)
            }
            StatementListItem::Declaration(declaration) => {
                if self.shared_bindings && general_function(item).is_some() {
                    return Ok(());
                }
                if let Declaration::ClassDeclaration(class) = declaration.as_ref() {
                    let sym = class.name().sym();
                    let val = self.compile_class(
                        Some(sym),
                        None,
                        class.super_ref(),
                        class.constructor(),
                        class.elements(),
                        locals,
                    )?;
                    if self.shared_bindings {
                        writeln!(out, "v{}.initialize({val});", sym.get()).unwrap();
                    } else {
                        writeln!(out, "let v{} = {val};", sym.get()).unwrap();
                        self.binding(locals, sym, true)?;
                    }
                    return Ok(());
                }
                let Declaration::Lexical(declaration) = declaration.as_ref() else {
                    return Err(
                        "only top-level functions and lexical declarations can compile directly"
                            .into(),
                    );
                };
                let (variables, mutable, using_async) = match declaration {
                    LexicalDeclaration::Let(variables) => (variables, true, None),
                    LexicalDeclaration::Const(variables) => (variables, false, None),
                    LexicalDeclaration::Using(variables) => (variables, false, Some(false)),
                    LexicalDeclaration::AwaitUsing(variables) => (variables, false, Some(true)),
                };
                for variable in variables.as_ref() {
                    let Binding::Identifier(name) = variable.binding() else {
                        let init = variable.init().ok_or("destructuring declaration needs an initializer")?;
                        let rhs = self.expression(init, locals)?;
                        let Binding::Pattern(pattern) = variable.binding() else { unreachable!() };
                        if !self.shared_bindings {
                            for sym in bound_names(pattern) {
                                let modifier = if mutable { "mut " } else { "" };
                                writeln!(out, "let {modifier}v{};", sym.get()).unwrap();
                            }
                        }
                        self.emit_bind_pattern(pattern, &rhs, locals, BindMode::Initialize, out)?;
                        if !self.shared_bindings {
                            for sym in bound_names(pattern) {
                                self.binding(locals, sym, mutable)?;
                            }
                        }
                        continue;
                    };
                    let sym = name.sym();
                    let modifier = if mutable { "mut " } else { "" };
                    let fact = self.facts.binding(sym);
                    if self.specialize {
                        let explanation = match fact {
                            Fact::Number => "all inferred writes are numeric",
                            Fact::NumberOrUndefined => "all inferred writes are numeric or undefined",
                            Fact::Boolean => "all inferred writes are Boolean",
                            Fact::U8Array | Fact::NumberArray => "all inferred writes are numeric arrays",
                            Fact::NumberMatrix => "all inferred writes are 2D numeric arrays",
                            Fact::Array => {
                                "all inferred writes are arrays; the shared storage can change layout"
                            }
                            Fact::Mixed => "multiple types reach this binding",
                            _ => "no specialized representation proved",
                        };
                        writeln!(out, "// v{}: {explanation}", sym.get()).unwrap();
                    }
                    if fact == Fact::Int
                        || (!self.int_overrides.is_empty()
                            && fact == Fact::Number
                            && variable
                                .init()
                                .is_some_and(|init| self.expr_fact(init) == Fact::Int))
                    {
                        if !self.int_overrides.is_empty() && fact == Fact::Number {
                            self.int_overrides.insert(sym);
                        }
                        let init = variable
                            .init()
                            .ok_or("integer binding needs an initializer")?;
                        let rhs = self.int_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: i64 = {rhs};", sym.get()).unwrap();
                    } else if fact == Fact::Number {
                        let init = variable
                            .init()
                            .ok_or("numeric binding needs an initializer")?;
                        let rhs = self.number_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: f64 = {rhs};", sym.get()).unwrap();
                    } else if fact == Fact::NumberOrUndefined {
                        let rhs = variable
                            .init()
                            .map(|init| self.number_opt_expression(init, locals))
                            .transpose()?
                            .unwrap_or_else(|| "None".into());
                        writeln!(out, "let {modifier}v{}: Option<f64> = {rhs};", sym.get())
                            .unwrap();
                    } else if fact == Fact::Boolean {
                        let init = variable
                            .init()
                            .ok_or("Boolean binding needs an initializer")?;
                        let rhs = self.boolean_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: bool = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_u8_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_typed_vec_init(init, locals, "u8")?;
                        writeln!(out, "let mut v{}: Vec<u8> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_i64_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_typed_vec_init(init, locals, "i64")?;
                        writeln!(out, "let mut v{}: Vec<i64> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_i32_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_typed_vec_init(init, locals, "i32")?;
                        writeln!(out, "let mut v{}: Vec<i32> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_vec_init(init, locals)?;
                        writeln!(out, "let mut v{}: Vec<f64> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize
                        && self.facts.is_cond_ref_alias(sym)
                        && let Some(init) = variable.init()
                        && let Expression::Conditional(cond) = unwrap_parens_expr(init)
                        && let Expression::Identifier(a) = unwrap_parens_expr(cond.if_true())
                        && let Expression::Identifier(b) = unwrap_parens_expr(cond.if_false())
                    {
                        let c = if self.facts.expression(cond.condition()) == Fact::Boolean {
                            self.boolean_expression(cond.condition(), locals)?
                        } else {
                            format!("({}).truthy()", self.expression(cond.condition(), locals)?)
                        };
                        let is_u8 = self.facts.is_unboxed_u8_vec(a.sym());
                        let slice_ty = if is_u8 { "&[u8]" } else { "&[f64]" };
                        writeln!(
                            out,
                            "let v{}: {slice_ty} = if {c} {{ &v{} }} else {{ &v{} }};",
                            sym.get(),
                            a.sym().get(),
                            b.sym().get()
                        )
                        .unwrap();
                        if is_u8 {
                            self.unboxed_vec_params.insert(sym, VecMode::U8Ref);
                        } else {
                            self.unboxed_vec_params.insert(sym, VecMode::Ref);
                        }
                    } else if fact.is_array() {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.array_expression(init, locals)?;
                        writeln!(
                            out,
                            "let {modifier}v{}: runtime::ArrayHandle = {rhs};",
                            sym.get()
                        )
                        .unwrap();
                    } else {
                        let init = variable
                            .init()
                            .map(|expr| self.expression(expr, locals))
                            .transpose()?
                            .unwrap_or_else(|| "Value::Undefined".into());
                        let init = if let Some(is_async) = using_async {
                            format!("_using_scope.push({init}, {is_async})?")
                        } else {
                            init
                        };
                        if self.shared_bindings {
                            writeln!(out, "v{}.initialize({init});", sym.get())
                                .unwrap();
                        } else {
                            writeln!(out, "let {modifier}v{} = {init};", sym.get()).unwrap();
                        }
                    }
                    if !self.shared_bindings {
                        self.binding(locals, sym, mutable)?;
                    }
                }
                Ok(())
            }
        }
    }

    fn statement(
        &mut self,
        statement: &Statement,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        let saved_depths = (!self.with_scopes.is_empty()).then(|| self.with_binding_depths.clone());
        let result = self.statement_inner(statement, locals, in_function, out);
        if let Some(depths) = saved_depths {
            self.with_binding_depths = depths;
        }
        result
    }

    fn statement_inner(
        &mut self,
        statement: &Statement,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match statement {
            Statement::Empty => {}
            Statement::With(with_stmt) if self.shared_bindings => {
                let object = self.expression(with_stmt.expression(), locals)?;
                let name = format!("__with_{}", self.with_scopes.len());
                writeln!(out, "{{\nlet {name} = runtime::to_with_object({object})?;").unwrap();
                self.with_scopes.push(name);
                let result = self.statement(with_stmt.statement(), locals, in_function, out);
                self.with_scopes.pop();
                result?;
                out.push_str("}\n");
            }
            Statement::Var(declaration) if self.shared_bindings => {
                self.variable_statement(declaration, locals, out)?;
            }
            Statement::Expression(expr) => {
                if self.specialize && let Expression::Assign(assign) = expr {
                    if assign.op() == AssignOp::Assign
                        && let Some(stmt_code) = self.assign_statement(assign, locals)?
                    {
                        writeln!(out, "{stmt_code}").unwrap();
                        return Ok(());
                    }
                    if assign.op() == AssignOp::Add
                        && let AssignTarget::Identifier(name) = assign.lhs()
                        && locals.get(&name.sym()) == Some(&true)
                        && self.facts.binding(name.sym()) == Fact::String
                    {
                        let parts = self
                            .string_concat_parts_min(assign.rhs(), 2)
                            .unwrap_or_else(|| vec![assign.rhs()]);
                        let rendered = parts
                            .into_iter()
                            .map(|part| self.expression(part, locals))
                            .collect::<Result<Vec<_>>>()?;
                        writeln!(
                            out,
                            "runtime::text_append_parts(&mut v{}, &[{}])?;",
                            name.sym().get(),
                            rendered.join(", ")
                        )
                        .unwrap();
                        return Ok(());
                    }
                    if matches!(assign.op(), AssignOp::Add | AssignOp::Sub | AssignOp::Mul)
                        && let AssignTarget::Identifier(name) = assign.lhs()
                        && locals.get(&name.sym()) == Some(&true)
                        && matches!(self.binding_fact(name.sym()), Fact::Int | Fact::Number)
                    {
                        let op = match assign.op() {
                            AssignOp::Add => "+=",
                            AssignOp::Sub => "-=",
                            AssignOp::Mul => "*=",
                            _ => unreachable!(),
                        };
                        let rhs = if self.binding_fact(name.sym()) == Fact::Int {
                            self.int_expression(assign.rhs(), locals)?
                        } else {
                            self.number_expression(assign.rhs(), locals)?
                        };
                        writeln!(out, "v{} {op} {rhs};", name.sym().get()).unwrap();
                        return Ok(());
                    }
                }
                writeln!(out, "let _ = {};", self.expression(expr, locals)?).unwrap()
            }
            Statement::WhileLoop(loop_) => {
                if self.specialize
                    && aot_inference::literal_condition(loop_.condition()) == Some(false)
                {
                    return Ok(());
                }
                let cond_code = if self.specialize
                    && self.facts.expression(loop_.condition()) == Fact::Boolean
                {
                    self.boolean_expression(loop_.condition(), locals)?
                } else {
                    format!("({}).truthy()", self.expression(loop_.condition(), locals)?)
                };
                writeln!(out, "'js_target{}: while {cond_code} {{", self.control_targets.len())
                    .unwrap();
                self.loop_body(loop_.body(), locals, in_function, out)?;
                out.push_str("}\n");
            }
            Statement::DoWhileLoop(loop_) => {
                let condition = self.expression(loop_.cond(), locals)?;
                writeln!(
                    out,
                    "{{\nlet mut first = true;\n'js_target{}: loop {{\nif !first && !({condition}).truthy() {{ break; }}\nfirst = false;",
                    self.control_targets.len(),
                )
                .unwrap();
                self.loop_body(loop_.body(), locals, in_function, out)?;
                out.push_str("}\n}\n");
            }
            Statement::ForLoop(loop_) => {
                if self.specialize
                    && !self.shared_bindings
                    && self.int_overrides.is_empty()
                    && self.try_emit_for_int_fast_path(loop_, locals, in_function, out)?
                {
                    return Ok(());
                }
                self.for_loop_inner(loop_, locals, in_function, out)?;
            }
            Statement::Break(brk) => {
                out.push_str(&self.transfer(Transfer::Break, brk.label()).ok_or("break needs a target")?);
            }
            Statement::Continue(cont) => {
                out.push_str(&self.transfer(Transfer::Continue, cont.label()).ok_or("continue needs a loop")?);
            }
            Statement::Labelled(labelled) => {
                let label = labelled.label();
                let is_loop = matches!(
                    labelled.item(),
                    boa_ast::statement::LabelledItem::Statement(
                        Statement::WhileLoop(_) | Statement::DoWhileLoop(_) | Statement::ForLoop(_) | Statement::ForInLoop(_) | Statement::ForOfLoop(_)
                    )
                );
                if is_loop {
                    let prev = self.pending_label.replace(label);
                    let boa_ast::statement::LabelledItem::Statement(stmt) = labelled.item() else { unreachable!() };
                    self.statement(stmt, locals, in_function, out)?;
                    self.pending_label = prev;
                } else {
                    let target_id = self.control_targets.len();
                    writeln!(out, "'js_target{target_id}: {{").unwrap();
                    self.control_targets.push(ControlTarget::Label(label));
                    let res = match labelled.item() {
                        boa_ast::statement::LabelledItem::Statement(stmt) => self.statement(stmt, locals, in_function, out),
                        boa_ast::statement::LabelledItem::FunctionDeclaration(_) => Err("labelled function declaration is outside the native subset".into()),
                    };
                    self.control_targets.pop();
                    res?;
                    out.push_str("}\n");
                }
            }
            Statement::Switch(switch) if self.shared_bindings => {
                self.switch_statement(switch, locals, in_function, out)?;
            }
            Statement::Try(try_) => {
                self.try_statement(try_, locals, in_function, out)?;
            }
            Statement::Block(block) => {
                out.push_str("{\n");
                let mut scope = locals.clone();
                if self.shared_bindings {
                    self.declare_shared_scope(block.statement_list().statements(), &mut scope, out)?;
                }
                self.statement_list(block.statement_list().statements(), &mut scope, in_function, out)?;
                out.push_str("}\n");
            }
            Statement::If(branch) => {
                if self.specialize
                    && aot_inference::literal_condition(branch.cond()) == Some(false)
                {
                    return branch.else_node().map_or(Ok(()), |body| {
                        self.statement(body, locals, in_function, out)
                    });
                }
                if self.specialize
                    && let Some(condition) = aot_inference::literal_condition(branch.cond())
                {
                    let taken = if condition {
                        Some(branch.body())
                    } else {
                        branch.else_node()
                    };
                    return taken.map_or(Ok(()), |body| {
                        self.statement(body, locals, in_function, out)
                    });
                }
                let cond_code =
                    if self.specialize && self.facts.expression(branch.cond()) == Fact::Boolean {
                        self.boolean_expression(branch.cond(), locals)?
                    } else {
                        format!("({}).truthy()", self.expression(branch.cond(), locals)?)
                    };
                writeln!(out, "if {cond_code} {{").unwrap();
                if self.specialize
                    && let Some(sym) = aot_inference::narrow_defined(branch.cond(), self.intrinsics)
                    && self.facts.binding(sym) == Fact::NumberOrUndefined
                    && locals.contains_key(&sym)
                    && !contains_assign_to(branch.body(), sym)
                {
                    let next_facts = self.facts.with_narrowed(sym, Fact::Number);
                    let saved = std::mem::replace(&mut self.facts, next_facts);
                    writeln!(out, "let v{} = v{}.unwrap();", sym.get(), sym.get()).unwrap();
                    let res = self.statement(branch.body(), locals, in_function, out);
                    self.facts = saved;
                    res?;
                } else {
                    self.statement(branch.body(), locals, in_function, out)?;
                }
                if let Some(otherwise) = branch.else_node() {
                    out.push_str("} else {\n");
                    self.statement(otherwise, locals, in_function, out)?;
                }
                out.push_str("}\n");
            }
            Statement::Return(return_) if in_function => {
                if self.returns_int {
                    let value = return_.target().ok_or("integer return requires a value")?;
                    writeln!(
                        out,
                        "return Ok({});",
                        self.int_expression(value, locals)?
                    )
                    .unwrap();
                    return Ok(());
                }
                if self.returns_number {
                    let value = return_.target().ok_or("numeric return requires a value")?;
                    writeln!(
                        out,
                        "return Ok({});",
                        self.number_expression(value, locals)?
                    )
                    .unwrap();
                    return Ok(());
                }
                if self.returns_number_opt {
                    let value = return_
                        .target()
                        .map(|expr| self.number_opt_expression(expr, locals))
                        .transpose()?
                        .unwrap_or_else(|| "None".into());
                    writeln!(out, "return Ok({value});").unwrap();
                    return Ok(());
                }
                if self.returns_boolean {
                    let value = return_
                        .target()
                        .map(|expr| self.boolean_expression(expr, locals))
                        .transpose()?
                        .unwrap_or_else(|| "false".into());
                    writeln!(out, "return Ok({value});").unwrap();
                    return Ok(());
                }
                let value = return_
                    .target()
                    .map(|expr| self.expression(expr, locals))
                    .transpose()?
                    .unwrap_or_else(|| "Value::Undefined".into());
                let value = if self.in_async_generator && return_.target().is_some() {
                    format!("runtime::promise::await_value({value}).await?")
                } else {
                    value
                };
                if self.completion_boundary.is_some() {
                    writeln!(out, "return Ok(runtime::Completion::Return({value}));").unwrap();
                } else {
                    writeln!(out, "return Ok({value});").unwrap();
                }
            }
            Statement::Throw(throw_) => {
                let value = self.expression(throw_.target(), locals)?;
                writeln!(out, "return Err(runtime::JsError::Thrown({value}));").unwrap();
            }
            Statement::ForInLoop(loop_) => {
                self.for_in_loop(loop_, locals, in_function, out)?;
            }
            Statement::ForOfLoop(loop_) => {
                self.for_of_loop(loop_, locals, in_function, out)?;
            }
            _ => return Err("statement is outside the native subset".into()),
        }
        Ok(())
    }

    fn loop_body(
        &mut self,
        body: &Statement,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        let label = self.pending_label.take();
        self.control_targets.push(ControlTarget::Loop(label));
        let result = self.statement(body, locals, in_function, out);
        self.control_targets.pop();
        result
    }

    fn transfer(&self, transfer: Transfer, label: Option<Sym>) -> Option<String> {
        let (index, _) = self.control_targets.iter().enumerate().rev().find(|(_, target)| {
            match (transfer, label, target) {
                (_, Some(l), ControlTarget::Loop(Some(tl))) => l == *tl,
                (Transfer::Break, Some(l), ControlTarget::Label(tl)) => l == *tl,
                (Transfer::Break, None, ControlTarget::Loop(_) | ControlTarget::Switch) => true,
                (Transfer::Continue, None, ControlTarget::Loop(_)) => true,
                _ => false,
            }
        })?;
        let (variant, keyword) = match transfer {
            Transfer::Break => ("Break", "break"),
            Transfer::Continue => ("Continue", "continue"),
        };
        if self.completion_boundary.is_some_and(|boundary| index < boundary) {
            Some(format!("return Ok(runtime::Completion::{variant}({index}));\n"))
        } else {
            Some(format!("{keyword} 'js_target{index};\n"))
        }
    }

    fn switch_statement(
        &mut self,
        switch: &Switch,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        let value = self.expression(switch.val(), locals)?;
        let label = self.control_targets.len();
        writeln!(out, "{{\nlet switch_value = {value};").unwrap();
        let items = switch.cases().iter().flat_map(|case| case.body().statements())
            .cloned().collect::<Vec<_>>();
        let mut scope = locals.clone();
        self.declare_shared_scope(&items, &mut scope, out)?;
        out.push_str("let mut selected = None;\n");
        let mut default = switch.cases().len();
        for (index, case) in switch.cases().iter().enumerate() {
            if let Some(condition) = case.condition() {
                let condition = self.expression(condition, &scope)?;
                writeln!(
                    out,
                    "if selected.is_none() && switch_value.equals(&({condition})) {{ selected = Some({index}); }}"
                )
                .unwrap();
            } else {
                default = index;
            }
        }
        writeln!(out, "let selected = selected.unwrap_or({default});\n'js_target{label}: {{")
            .unwrap();
        self.control_targets.push(ControlTarget::Switch);
        for (index, case) in switch.cases().iter().enumerate() {
            writeln!(out, "if selected <= {index} {{").unwrap();
            for item in case.body().statements() {
                self.item(item, &mut scope, in_function, out)?;
            }
            out.push_str("}\n");
        }
        self.control_targets.pop();
        out.push_str("}\n}\n");
        Ok(())
    }

    fn completion_block(
        &mut self,
        block: &Block,
        locals: &Locals,
        in_function: bool,
        parameter: Option<&Binding>,
        out: &mut String,
    ) -> Result<()> {
        let saved_depths = self.with_binding_depths.clone();
        let result = self.completion_block_inner(block, locals, in_function, parameter, out);
        self.with_binding_depths = saved_depths;
        result
    }

    fn completion_block_inner(
        &mut self,
        block: &Block,
        locals: &Locals,
        in_function: bool,
        parameter: Option<&Binding>,
        out: &mut String,
    ) -> Result<()> {
        if self.asynchronous {
            out.push_str("(async {\n");
        } else {
            out.push_str("(|| -> JsResult<runtime::Completion> {\n");
        }
        let mut scope = locals.clone();
        if self.shared_bindings {
            self.declare_shared_scope(block.statement_list().statements(), &mut scope, out)?;
        }
        if let Some(parameter) = parameter {
            self.record_with_bindings(bound_names(parameter));
            for symbol in bound_names(parameter) {
                if !self.shared_bindings && (self.reserved(symbol) || self.functions.contains_key(&symbol)) {
                    return Err("catch binding shadows a native function or built-in".into());
                }
                scope.insert(symbol, true);
                if self.shared_bindings {
                    writeln!(out, "let v{} = runtime::Binding::uninitialized();", symbol.get()).unwrap();
                } else {
                    writeln!(out, "let mut v{} = Value::Undefined;", symbol.get()).unwrap();
                }
            }
            self.emit_bind(parameter, "thrown", &scope, BindMode::Initialize, out)?;
        }
        let boundary = self.completion_boundary.replace(self.control_targets.len());
        let result = self.statement_list(
            block.statement_list().statements(),
            &mut scope,
            in_function,
            out,
        );
        self.completion_boundary = boundary;
        result?;
        if self.asynchronous {
            out.push_str("Ok::<_, runtime::JsError>(runtime::Completion::Normal)\n}).await");
        } else {
            out.push_str("Ok(runtime::Completion::Normal)\n})()");
        }
        Ok(())
    }

    fn try_statement(
        &mut self,
        statement: &Try,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        out.push_str("{\nlet mut completion = ");
        self.completion_block(statement.block(), locals, in_function, None, out)?;
        out.push_str(";\n");
        if let Some(catch) = statement.catch() {
            out.push_str(
                "if let Err(runtime::JsError::Thrown(thrown)) = completion {\ncompletion = ",
            );
            self.completion_block(catch.block(), locals, in_function, catch.parameter(), out)?;
            out.push_str(";\n}\n");
        }
        if let Some(finally) = statement.finally() {
            out.push_str("let cleanup = ");
            self.completion_block(finally.block(), locals, in_function, None, out)?;
            out.push_str(
                ";\nif !matches!(cleanup, Ok(runtime::Completion::Normal)) { completion = cleanup; }\n",
            );
        }
        self.emit_completion_dispatch(in_function, out);
        out.push_str("}\n");
        Ok(())
    }

    fn emit_completion_dispatch(&self, in_function: bool, out: &mut String) {
        out.push_str("match completion? {\nruntime::Completion::Normal => {},\n");
        let return_code = if self.completion_boundary.is_some() {
            "return Ok(runtime::Completion::Return(value))"
        } else if in_function {
            "return Ok(value)"
        } else {
            "unreachable!()"
        };
        writeln!(out, "runtime::Completion::Return(value) => {return_code},").unwrap();
        for (variant, keyword, is_continue) in [("Break", "break", false), ("Continue", "continue", true)] {
            writeln!(out, "runtime::Completion::{variant}(idx) => match idx {{").unwrap();
            for (idx, target) in self.control_targets.iter().enumerate() {
                if is_continue && !matches!(target, ControlTarget::Loop(_)) {
                    continue;
                }
                let action = if self.completion_boundary.is_some_and(|b| idx < b) {
                    format!("return Ok(runtime::Completion::{variant}({idx}))")
                } else {
                    format!("{keyword} 'js_target{idx}")
                };
                writeln!(out, "{idx} => {action},").unwrap();
            }
            out.push_str("_ => unreachable!(),\n},\n");
        }
        out.push_str("}\n");
    }

    fn text(&self, symbol: Sym) -> String {
        format!(
            "Value::static_text(&{:?})",
            self.interner.resolve_expect(symbol).utf16()
        )
    }

    fn private_method_name(&self, symbol: Sym, kind: MethodDefinitionKind) -> String {
        let prefix = match kind {
            MethodDefinitionKind::Get => "get #",
            MethodDefinitionKind::Set => "set #",
            _ => "#",
        };
        let units = prefix.encode_utf16()
            .chain(self.interner.resolve_expect(symbol).utf16().iter().copied())
            .collect::<Vec<_>>();
        format!("Value::static_text(&{units:?})")
    }

    fn value_ref_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        let u = unwrap_parens_expr(expr);
        if let Expression::Identifier(name) = u {
            let symbol = name.sym();
            if locals.contains_key(&symbol) {
                let fact = self.facts.binding(symbol);
                if !self.shared_bindings && !matches!(
                    fact,
                    Fact::Int
                        | Fact::Number
                        | Fact::NumberOrUndefined
                        | Fact::Boolean
                        | Fact::Array
                        | Fact::U8Array
                        | Fact::NumberArray
                        | Fact::NumberMatrix
                ) {
                    return Ok(format!("&v{}", symbol.get()));
                }
            }
        }
        Ok(format!("&({})", self.expression(expr, locals)?))
    }

    // Prepare a read/write reference before either the read or the RHS.
    fn property_assignment_reference(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<(String, String, String)> {
        let strict = self.strict;
        Ok(match property {
            PropertyAccess::Private(access) => {
                let id = self.private_ids.get(&access.field().description())
                    .ok_or("undeclared private field")?;
                let target = self.expression(access.target(), locals)?;
                (
                    format!("let _target = {target};"),
                    format!("runtime::get_private_field(&_target, private_id{id})?"),
                    format!("runtime::set_private_field(&_target, private_id{id}, _value)?"),
                )
            }
            PropertyAccess::Super(access) => {
                let home = self.home_object.ok_or("super property write outside method")?;
                let key = match access.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(expr) => self.expression(expr, locals)?,
                };
                (
                    format!("let _receiver = {}; let _key = runtime::property_key({key})?; let _target = runtime::get_prototype_of({home}.clone())?;", self.receiver),
                    "runtime::get_property_key_with_receiver(&_target, &_key, &_receiver)?".into(),
                    format!("runtime::set_property_key_with_receiver(&_target, _key, _value, &_receiver, {strict})?"),
                )
            }
            PropertyAccess::Simple(access) => {
                // Reading an unboxed vector as a Value creates a copy, which
                // cannot serve as the target of a property write.
                if self.vec_mode(access.target()).is_some() {
                    return Err("property write requires a boxed array".into());
                }
                let (target, key) = self.property(property, locals)?;
                (
                    format!("let _target = {target}; let _raw_key = {key};
                        let _target = runtime::require_object_coercible(_target)?;
                        let _key = runtime::property_key(_raw_key)?;"),
                    "runtime::get_property_key_with_receiver(&_target, &_key, &_target)?".into(),
                    format!("runtime::set_property_key_with_receiver(&_target, _key, _value, &_target, {strict})?"),
                )
            }
        })
    }

    fn property_ref(&self, property: &PropertyAccess, locals: &Locals) -> Result<(String, String)> {
        let PropertyAccess::Simple(property) = property else {
            return Err("unsupported property access".into());
        };
        let target = self.value_ref_expression(property.target(), locals)?;
        let key = match property.field() {
            PropertyAccessField::Const(name) => format!("&{}", self.text(name.sym())),
            PropertyAccessField::Expr(expression) => self.value_ref_expression(expression, locals)?,
        };
        Ok((target, key))
    }

    fn property(&self, property: &PropertyAccess, locals: &Locals) -> Result<(String, String)> {
        let PropertyAccess::Simple(property) = property else {
            return Err("unsupported property access".into());
        };
        let target = self.expression(property.target(), locals)?;
        let key = match property.field() {
            PropertyAccessField::Const(name) => self.text(name.sym()),
            PropertyAccessField::Expr(expression) => self.expression(expression, locals)?,
        };
        Ok((target, key))
    }

    fn vec_mode(&self, expr: &Expression) -> Option<(Sym, VecMode)> {
        if let Expression::Identifier(id) = unwrap_parens_expr(expr) {
            let sym = id.sym();
            if let Some(&mode) = self.unboxed_vec_params.get(&sym) {
                return Some((sym, mode));
            }
            if self.facts.is_cond_ref_alias(sym) {
                return Some((sym, VecMode::Ref));
            }
            if self.facts.is_cond_mut_alias(sym) {
                return Some((sym, VecMode::MutRef));
            }
            if self.facts.is_unboxed_u8_vec(sym) {
                return Some((sym, VecMode::U8MutRef));
            }
            if self.facts.is_unboxed_i64_vec(sym) {
                return Some((sym, VecMode::I64MutRef));
            }
            if self.facts.is_unboxed_i32_vec(sym) {
                return Some((sym, VecMode::I32MutRef));
            }
            if self.facts.is_unboxed_vec(sym) {
                return Some((sym, VecMode::MutRef));
            }
        }
        None
    }

    fn binding_fact(&self, sym: Sym) -> Fact {
        if self.int_overrides.contains(&sym) {
            Fact::Int
        } else {
            self.facts.binding(sym)
        }
    }

    fn is_floor_halving_expr<'b>(&self, expr: &'b Expression) -> Option<&'b Expression> {
        if let Expression::Call(call) = unwrap_parens_expr(expr)
            && let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
            && let Expression::Identifier(obj) = unwrap_parens_expr(prop.target())
            && Some(obj.sym()) == self.intrinsics.math
            && let PropertyAccessField::Const(method) = prop.field()
            && self.interner.resolve_expect(method.sym()).utf8() == Some("floor")
            && let [arg] = call.args()
            && let Expression::Binary(div) = unwrap_parens_expr(arg)
            && div.op() == BinaryOp::Arithmetic(ArithmeticOp::Div)
            && matches!(
                unwrap_parens_expr(div.rhs()),
                Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::Int(2))
            )
            && self.expr_fact(div.lhs()) == Fact::Int
        {
            return Some(div.lhs());
        }
        None
    }

    fn expr_fact(&self, expr: &Expression) -> Fact {
        if self.int_overrides.is_empty() {
            return self.facts.expression(expr);
        }
        match expr {
            Expression::Identifier(id) if self.int_overrides.contains(&id.sym()) => Fact::Int,
            Expression::Parenthesized(inner) => self.expr_fact(inner.expression()),
            Expression::Unary(unary)
                if matches!(unary.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Tilde)
                    && self.expr_fact(unary.target()) == Fact::Int =>
            {
                Fact::Int
            }
            Expression::Binary(bin) => match bin.op() {
                BinaryOp::Arithmetic(
                    ArithmeticOp::Add | ArithmeticOp::Sub | ArithmeticOp::Mul | ArithmeticOp::Mod,
                ) if self.expr_fact(bin.lhs()) == Fact::Int
                    && self.expr_fact(bin.rhs()) == Fact::Int =>
                {
                    Fact::Int
                }
                BinaryOp::Bitwise(_) => Fact::Int,
                BinaryOp::Relational(_)
                    if self.expr_fact(bin.lhs()) == Fact::Int
                        && self.expr_fact(bin.rhs()) == Fact::Int =>
                {
                    Fact::Boolean
                }
                _ => self.facts.expression(expr),
            },
            Expression::Conditional(cond)
                if self.expr_fact(cond.if_true()) == Fact::Int
                    && self.expr_fact(cond.if_false()) == Fact::Int =>
            {
                Fact::Int
            }
            Expression::Update(update) => {
                use boa_ast::expression::operator::update::UpdateTarget;
                if let UpdateTarget::Identifier(id) = update.target()
                    && self.int_overrides.contains(&id.sym())
                {
                    Fact::Int
                } else {
                    self.facts.expression(expr)
                }
            }
            Expression::Call(_) if self.is_floor_halving_expr(expr).is_some() => Fact::Int,
            _ => self.facts.expression(expr),
        }
    }

    fn is_u31_mod_pure_expr(&self, expr: &Expression, in_mod_lhs: bool) -> bool {
        match unwrap_parens_expr(expr) {
            Expression::Identifier(_) => true,
            Expression::Literal(lit) => {
                matches!(lit.kind(), LiteralKind::Int(v) if *v >= 0 && i32::try_from(*v).is_ok())
            }
            Expression::Call(_) => self.is_floor_halving_expr(expr).is_some_and(|_| true) || {
                // Allow Math.floor(lhs / 2) where lhs is pure
                if let Expression::Call(call) = unwrap_parens_expr(expr)
                    && let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let Expression::Identifier(obj) = unwrap_parens_expr(prop.target())
                    && Some(obj.sym()) == self.intrinsics.math
                    && let PropertyAccessField::Const(method) = prop.field()
                    && self.interner.resolve_expect(method.sym()).utf8() == Some("floor")
                    && let [arg] = call.args()
                    && let Expression::Binary(div) = unwrap_parens_expr(arg)
                    && div.op() == BinaryOp::Arithmetic(ArithmeticOp::Div)
                    && matches!(
                        unwrap_parens_expr(div.rhs()),
                        Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::Int(2))
                    )
                {
                    self.is_u31_mod_pure_expr(div.lhs(), false)
                } else {
                    false
                }
            },
            Expression::Binary(bin) => match bin.op() {
                BinaryOp::Arithmetic(ArithmeticOp::Mod) => {
                    self.is_u31_mod_pure_expr(bin.lhs(), true)
                        && self.is_u31_mod_pure_expr(bin.rhs(), false)
                }
                BinaryOp::Arithmetic(ArithmeticOp::Mul) => {
                    in_mod_lhs
                        && self.is_u31_mod_pure_expr(bin.lhs(), false)
                        && self.is_u31_mod_pure_expr(bin.rhs(), false)
                }
                BinaryOp::Arithmetic(ArithmeticOp::Add | ArithmeticOp::Sub)
                | BinaryOp::Bitwise(
                    boa_ast::expression::operator::binary::BitwiseOp::And
                        | boa_ast::expression::operator::binary::BitwiseOp::Or
                        | boa_ast::expression::operator::binary::BitwiseOp::Xor,
                )
                | BinaryOp::Relational(_) => {
                    self.is_u31_mod_pure_expr(bin.lhs(), false)
                        && self.is_u31_mod_pure_expr(bin.rhs(), false)
                }
                _ => false,
            },
            Expression::Assign(assign) => {
                matches!(assign.lhs(), AssignTarget::Identifier(_))
                    && assign.op() == AssignOp::Assign
                    && self.is_u31_mod_pure_expr(assign.rhs(), false)
            }
            _ => false,
        }
    }

    fn is_u31_mod_pure_stmt(&self, stmt: &Statement) -> bool {
        match stmt {
            Statement::Block(b) => self.is_u31_mod_pure_items(b.statement_list().statements()),
            Statement::If(branch) => {
                self.is_u31_mod_pure_expr(branch.cond(), false)
                    && self.is_u31_mod_pure_stmt(branch.body())
                    && branch
                        .else_node()
                        .is_none_or(|e| self.is_u31_mod_pure_stmt(e))
            }
            Statement::WhileLoop(w) => {
                self.is_u31_mod_pure_expr(w.condition(), false)
                    && self.is_u31_mod_pure_stmt(w.body())
            }
            Statement::Return(r) => r
                .target()
                .is_some_and(|e| self.is_u31_mod_pure_expr(e, false)),
            Statement::Expression(e) => self.is_u31_mod_pure_expr(e, false),
            _ => false,
        }
    }

    fn is_u31_mod_pure_items(&self, items: &[StatementListItem]) -> bool {
        items.iter().all(|item| match item {
            StatementListItem::Statement(s) => self.is_u31_mod_pure_stmt(s),
            StatementListItem::Declaration(decl) => match decl.as_ref() {
                boa_ast::Declaration::Lexical(lex) => lex.variable_list().as_ref().iter().all(|v| {
                    matches!(v.binding(), Binding::Identifier(id) if matches!(self.facts.binding(id.sym()), Fact::Int | Fact::Number))
                        && v.init().is_some_and(|e| self.is_u31_mod_pure_expr(e, false))
                }),
                _ => false,
            },
        })
    }

    fn try_emit_u31_mod_fast_path(
        &mut self,
        items: &[StatementListItem],
        param_facts: &[(Sym, Fact)],
        locals: &Locals,
        out: &mut String,
    ) -> Result<()> {
        if !self.specialize
            || self.shared_bindings
            || self.asynchronous
            || !self.returns_number
            || param_facts.is_empty()
            || !param_facts.iter().all(|(_, f)| *f == Fact::Number)
            || !self.is_u31_mod_pure_items(items)
        {
            return Ok(());
        }
        let pats: Vec<String> = (0..param_facts.len()).map(|i| format!("Some(_p{i})")).collect();
        let checks: Vec<String> = param_facts
            .iter()
            .map(|(sym, _)| format!("runtime::as_u31_int(v{})", sym.get()))
            .collect();
        writeln!(
            out,
            "if let ({}) = ({}) {{",
            pats.join(", "),
            checks.join(", ")
        )
        .unwrap();
        let saved = self.int_overrides.clone();
        for (i, (sym, _)) in param_facts.iter().enumerate() {
            let mut_kw = if locals.get(sym) == Some(&true) {
                "mut "
            } else {
                ""
            };
            writeln!(out, "let {mut_kw}v{}: i64 = _p{i};", sym.get()).unwrap();
            self.int_overrides.insert(*sym);
        }
        let mut fast_locals = locals.clone();
        self.statement_list(items, &mut fast_locals, true, out)?;
        self.int_overrides = saved;
        out.push_str("}\n");
        Ok(())
    }

    fn try_emit_for_int_fast_path(
        &mut self,
        loop_: &boa_ast::statement::iteration::ForLoop,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<bool> {
        use boa_ast::statement::iteration::ForLoopInitializer;
        let Some(ForLoopInitializer::Lexical(lex)) = loop_.init() else {
            return Ok(false);
        };
        let vars = lex.declaration().variable_list().as_ref();
        if vars.len() != 1 {
            return Ok(false);
        }
        let Binding::Identifier(loop_id) = vars[0].binding() else {
            return Ok(false);
        };
        let loop_sym = loop_id.sym();
        let loop_fact = self.facts.binding(loop_sym);
        if !matches!(loop_fact, Fact::Int | Fact::Number) {
            return Ok(false);
        }
        if loop_fact == Fact::Number {
            let Some(Expression::Update(upd)) = loop_.final_expr() else {
                return Ok(false);
            };
            if !matches!(
                upd.target(),
                boa_ast::expression::operator::update::UpdateTarget::Identifier(id) if id.sym() == loop_sym
            ) {
                return Ok(false);
            }
        }
        let Some(init_expr) = vars[0].init() else {
            return Ok(false);
        };

        // Collect immutable Number / NumberOrUndefined identifiers referenced in cond/final/body
        // and verify only integer-safe operations appear.
        let mut candidates: Vec<Sym> = Vec::new();
        let mut has_mul = false;
        let mut ok = true;

        fn scan_expr(
            expr: &Expression,
            loop_sym: Sym,
            facts: &Facts,
            locals: &Locals,
            candidates: &mut Vec<Sym>,
            has_mul: &mut bool,
            ok: &mut bool,
        ) {
            if !*ok {
                return;
            }
            match expr {
                Expression::Identifier(id) => {
                    let s = id.sym();
                    if s != loop_sym
                        && locals.get(&s) == Some(&false)
                        && matches!(facts.binding(s), Fact::Number | Fact::NumberOrUndefined)
                        && !candidates.contains(&s)
                    {
                        candidates.push(s);
                    }
                }
                Expression::Literal(lit) => {
                    if !matches!(lit.kind(), LiteralKind::Int(_) | LiteralKind::Bool(_)) {
                        *ok = false;
                    }
                }
                Expression::Parenthesized(p) => {
                    scan_expr(p.expression(), loop_sym, facts, locals, candidates, has_mul, ok)
                }
                Expression::Unary(u) => {
                    if !matches!(u.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Not | UnaryOp::Tilde) {
                        *ok = false;
                    }
                    scan_expr(u.target(), loop_sym, facts, locals, candidates, has_mul, ok);
                }
                Expression::Binary(b) => {
                    match b.op() {
                        BinaryOp::Arithmetic(ArithmeticOp::Add | ArithmeticOp::Sub | ArithmeticOp::Mod)
                        | BinaryOp::Relational(_)
                        | BinaryOp::Logical(
                            boa_ast::expression::operator::binary::LogicalOp::And
                                | boa_ast::expression::operator::binary::LogicalOp::Or,
                        )
                        | BinaryOp::Bitwise(_) => {}
                        BinaryOp::Arithmetic(ArithmeticOp::Mul) => {
                            *has_mul = true;
                        }
                        _ => *ok = false,
                    }
                    scan_expr(b.lhs(), loop_sym, facts, locals, candidates, has_mul, ok);
                    scan_expr(b.rhs(), loop_sym, facts, locals, candidates, has_mul, ok);
                }
                Expression::Conditional(c) => {
                    scan_expr(c.condition(), loop_sym, facts, locals, candidates, has_mul, ok);
                    scan_expr(c.if_true(), loop_sym, facts, locals, candidates, has_mul, ok);
                    scan_expr(c.if_false(), loop_sym, facts, locals, candidates, has_mul, ok);
                }
                Expression::PropertyAccess(PropertyAccess::Simple(prop)) => {
                    if let PropertyAccessField::Expr(k) = prop.field() {
                        scan_expr(k, loop_sym, facts, locals, candidates, has_mul, ok);
                    }
                }
                Expression::Assign(a) => {
                    if let AssignTarget::Identifier(id) = a.lhs()
                        && id.sym() == loop_sym
                    {
                        *ok = false;
                    }
                    if let AssignTarget::Access(PropertyAccess::Simple(prop)) = a.lhs()
                        && let PropertyAccessField::Expr(k) = prop.field()
                    {
                        scan_expr(k, loop_sym, facts, locals, candidates, has_mul, ok);
                    }
                    scan_expr(a.rhs(), loop_sym, facts, locals, candidates, has_mul, ok);
                }
                Expression::Update(u) => {
                    if let boa_ast::expression::operator::update::UpdateTarget::Identifier(id) = u.target()
                        && candidates.contains(&id.sym())
                    {
                        *ok = false;
                    }
                }
                _ => *ok = false,
            }
        }

        fn scan_stmt(
            stmt: &Statement,
            loop_sym: Sym,
            facts: &Facts,
            locals: &Locals,
            candidates: &mut Vec<Sym>,
            has_mul: &mut bool,
            ok: &mut bool,
        ) {
            if !*ok {
                return;
            }
            match stmt {
                Statement::Block(b) => {
                    for item in b.statement_list().statements() {
                        match item {
                            StatementListItem::Statement(s) => {
                                scan_stmt(s, loop_sym, facts, locals, candidates, has_mul, ok)
                            }
                            StatementListItem::Declaration(d) => {
                                if let boa_ast::Declaration::Lexical(l) = d.as_ref() {
                                    for v in l.variable_list().as_ref() {
                                        if let Some(init) = v.init() {
                                            scan_expr(init, loop_sym, facts, locals, candidates, has_mul, ok);
                                        }
                                    }
                                } else {
                                    *ok = false;
                                }
                            }
                        }
                    }
                }
                Statement::If(i) => {
                    scan_expr(i.cond(), loop_sym, facts, locals, candidates, has_mul, ok);
                    scan_stmt(i.body(), loop_sym, facts, locals, candidates, has_mul, ok);
                    if let Some(e) = i.else_node() {
                        scan_stmt(e, loop_sym, facts, locals, candidates, has_mul, ok);
                    }
                }
                Statement::ForLoop(inner) => {
                    if let Some(ForLoopInitializer::Lexical(l)) = inner.init() {
                        for v in l.declaration().variable_list().as_ref() {
                            if let Some(init) = v.init() {
                                scan_expr(init, loop_sym, facts, locals, candidates, has_mul, ok);
                            }
                        }
                    }
                    if let Some(c) = inner.condition() {
                        scan_expr(c, loop_sym, facts, locals, candidates, has_mul, ok);
                    }
                    if let Some(f) = inner.final_expr() {
                        scan_expr(f, loop_sym, facts, locals, candidates, has_mul, ok);
                    }
                    scan_stmt(inner.body(), loop_sym, facts, locals, candidates, has_mul, ok);
                }
                Statement::Expression(e) => {
                    scan_expr(e, loop_sym, facts, locals, candidates, has_mul, ok)
                }
                Statement::Empty => {}
                _ => *ok = false,
            }
        }

        if loop_fact == Fact::Number {
            scan_expr(init_expr, loop_sym, &self.facts, locals, &mut candidates, &mut has_mul, &mut ok);
        }
        if let Some(c) = loop_.condition() {
            scan_expr(c, loop_sym, &self.facts, locals, &mut candidates, &mut has_mul, &mut ok);
        }
        scan_stmt(loop_.body(), loop_sym, &self.facts, locals, &mut candidates, &mut has_mul, &mut ok);

        if !ok || (loop_fact == Fact::Int && candidates.is_empty()) || (has_mul && candidates.len() > 2) {
            return Ok(false);
        }
        if has_mul && loop_fact == Fact::Number {
            // Avoid overflow if the narrowed loop variable itself is multiplied.
            return Ok(false);
        }

        let mut checks = Vec::new();
        let mut pats = Vec::new();
        for (i, &sym) in candidates.iter().enumerate() {
            pats.push(format!("Some(_c{i})"));
            if self.facts.binding(sym) == Fact::NumberOrUndefined {
                checks.push(format!("v{}.and_then(runtime::as_i32_int)", sym.get()));
            } else {
                checks.push(format!("runtime::as_i32_int(v{})", sym.get()));
            }
        }
        let product_guard = if has_mul && candidates.len() == 2 {
            " && _c0.checked_mul(_c1).and_then(|n| i32::try_from(n).ok()).is_some()".to_owned()
        } else {
            String::new()
        };
        writeln!(
            out,
            "if let ({}) = ({}){product_guard} {{",
            pats.join(", "),
            checks.join(", ")
        )
        .unwrap();

        let saved = self.int_overrides.clone();
        for (i, &sym) in candidates.iter().enumerate() {
            writeln!(out, "let v{}: i64 = _c{i};", sym.get()).unwrap();
            self.int_overrides.insert(sym);
        }
        if loop_fact == Fact::Number {
            self.int_overrides.insert(loop_sym);
        }
        self.for_loop_inner(loop_, locals, in_function, out)?;
        self.int_overrides = saved;
        out.push_str("} else {\n");
        self.for_loop_inner(loop_, locals, in_function, out)?;
        out.push_str("}\n");
        Ok(true)
    }

    fn for_loop_inner(
        &mut self,
        loop_: &boa_ast::statement::iteration::ForLoop,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        use boa_ast::statement::iteration::ForLoopInitializer;
        out.push_str("{\n");
        let mut scope = locals.clone();
        let mut per_iteration = Vec::new();
        if let Some(init) = loop_.init() {
            match init {
                ForLoopInitializer::Lexical(lex) => {
                    if self.shared_bindings
                        && let LexicalDeclaration::Let(variables) = lex.declaration()
                    {
                        for variable in variables.as_ref() {
                            if let Binding::Identifier(name) = variable.binding() {
                                per_iteration.push(name.sym().get());
                            }
                        }
                    }
                    let item = StatementListItem::Declaration(
                        boa_ast::Declaration::Lexical(lex.declaration().clone()).into(),
                    );
                    self.declare_shared_scope(std::slice::from_ref(&item), &mut scope, out)?;
                    self.item(&item, &mut scope, in_function, out)?;
                }
                ForLoopInitializer::Expression(expr) => {
                    writeln!(out, "let _ = {};", self.expression(expr, &scope)?).unwrap();
                }
                ForLoopInitializer::Var(declaration) if self.shared_bindings => {
                    self.variable_statement(declaration, &scope, out)?;
                }
                ForLoopInitializer::Var(_) => {
                    return Err("var in for-loop is outside the native subset".into());
                }
            }
        }
        let cond_code = match loop_.condition() {
            None => "true".to_owned(),
            Some(cond) if self.specialize && self.expr_fact(cond) == Fact::Boolean => {
                self.boolean_expression(cond, &scope)?
            }
            Some(cond) => format!("({}).truthy()", self.expression(cond, &scope)?),
        };
        writeln!(
            out,
            "let mut _for_first = true;\n'js_target{}: loop {{",
            self.control_targets.len(),
        )
        .unwrap();
        for name in per_iteration {
            writeln!(out, "v{name} = runtime::Binding::new(v{name}.get()?);").unwrap();
        }
        if let Some(final_expr) = loop_.final_expr() {
            if self.specialize {
                if let Expression::Assign(assign) = final_expr
                    && assign.op() == AssignOp::Assign
                    && let Some(stmt_code) = self.assign_statement(assign, &scope)?
                {
                    writeln!(out, "if !_for_first {{ {stmt_code} }}").unwrap();
                } else if matches!(final_expr, Expression::Update(_))
                    && self.expr_fact(final_expr) == Fact::Int
                {
                    writeln!(
                        out,
                        "if !_for_first {{ let _ = {}; }}",
                        self.int_expression(final_expr, &scope)?
                    )
                    .unwrap();
                } else if matches!(final_expr, Expression::Update(_))
                    && self.expr_fact(final_expr) == Fact::Number
                {
                    writeln!(
                        out,
                        "if !_for_first {{ let _ = {}; }}",
                        self.number_expression(final_expr, &scope)?
                    )
                    .unwrap();
                } else {
                    writeln!(
                        out,
                        "if !_for_first {{ let _ = {}; }}",
                        self.expression(final_expr, &scope)?
                    )
                    .unwrap();
                }
            } else {
                writeln!(
                    out,
                    "if !_for_first {{ let _ = {}; }}",
                    self.expression(final_expr, &scope)?
                )
                .unwrap();
            }
        }
        out.push_str("_for_first = false;\n");
        writeln!(out, "if !({cond_code}) {{ break; }}").unwrap();
        self.loop_body(loop_.body(), &scope, in_function, out)?;
        out.push_str("}\n}\n");
        Ok(())
    }

    fn unboxed_typed_vec_init(
        &self,
        expr: &Expression,
        locals: &Locals,
        elem_ty: &str,
    ) -> Result<String> {
        let cast = |code: String| -> String {
            if elem_ty == "i64" {
                code
            } else {
                format!("({code} as {elem_ty})")
            }
        };
        match unwrap_parens_expr(expr) {
            Expression::ArrayLiteral(arr) => {
                let values = arr
                    .as_ref()
                    .iter()
                    .flatten()
                    .map(|e| Ok(cast(self.int_expression(e, locals)?)))
                    .collect::<Result<Vec<_>>>()?;
                Ok(format!("vec![{}]", values.join(", ")))
            }
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let [val_arg] = call.args()
                    && let Some(len_arg) = array_ctor_single_arg(prop.target(), self.intrinsics)
                {
                    let len_code = self.number_expression(len_arg, locals)?;
                    let val_code = cast(self.int_expression(val_arg, locals)?);
                    return Ok(format!(
                        "vec![{val_code}; runtime::to_u32({len_code}) as usize]"
                    ));
                }
                Err(format!("unsupported unboxed {elem_ty} vec initializer").into())
            }
            _ => Err(format!("unsupported unboxed {elem_ty} vec initializer").into()),
        }
    }

    fn try_i64_vec_expr(&self, expr: &Expression, locals: &Locals) -> Result<Option<String>> {
        let u = unwrap_parens_expr(expr);
        if self.expr_fact(u) == Fact::Int {
            return Ok(Some(self.int_expression(u, locals)?));
        }
        match u {
            Expression::PropertyAccess(PropertyAccess::Simple(prop))
                if let PropertyAccessField::Expr(key) = prop.field()
                    && let Some((sym, VecMode::I64MutRef)) = self.vec_mode(prop.target())
                    && self.expr_fact(key).is_numeric_or_undef() =>
            {
                let ref_code = format!("&v{}", sym.get());
                if self.expr_fact(key) == Fact::Int {
                    let idx = self.int_expression(key, locals)?;
                    return Ok(Some(format!(
                        "runtime::vec_i64_get_int({ref_code}, {idx}).unwrap_or(0)"
                    )));
                }
                let idx = self.number_expression(key, locals)?;
                return Ok(Some(format!(
                    "runtime::vec_i64_get({ref_code}, {idx}).unwrap_or(0)"
                )));
            }
            Expression::Binary(bin) => {
                if let BinaryOp::Arithmetic(op) = bin.op()
                    && matches!(
                        op,
                        ArithmeticOp::Add | ArithmeticOp::Sub | ArithmeticOp::Mod
                    )
                    && let Some(l) = self.try_i64_vec_expr(bin.lhs(), locals)?
                    && let Some(r) = self.try_i64_vec_expr(bin.rhs(), locals)?
                {
                    let code = match op {
                        ArithmeticOp::Add => format!("({l}.wrapping_add({r}))"),
                        ArithmeticOp::Sub => format!("({l}.wrapping_sub({r}))"),
                        ArithmeticOp::Mod => format!("(if {r} == 0 {{ 0 }} else {{ {l} % {r} }})"),
                        _ => unreachable!(),
                    };
                    return Ok(Some(code));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn unboxed_vec_init(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match unwrap_parens_expr(expr) {
            Expression::ArrayLiteral(arr) => {
                let values = arr
                    .as_ref()
                    .iter()
                    .flatten()
                    .map(|e| self.number_expression(e, locals))
                    .collect::<Result<Vec<_>>>()?;
                Ok(format!("vec![{}]", values.join(", ")))
            }
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let [val_arg] = call.args()
                    && let Some(len_arg) = array_ctor_single_arg(prop.target(), self.intrinsics)
                {
                    let len_code = self.number_expression(len_arg, locals)?;
                    let val_code = self.number_expression(val_arg, locals)?;
                    return Ok(format!(
                        "vec![{val_code}; runtime::to_u32({len_code}) as usize]"
                    ));
                }
                Err("unsupported unboxed vec initializer".into())
            }
            _ => Err("unsupported unboxed vec initializer".into()),
        }
    }

    fn named_call(
        &self,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<Option<(String, Fact)>> {
        let Expression::Identifier(name) = call.function() else {
            return Ok(None);
        };
        if call.args().iter().any(|arg| matches!(arg, Expression::Spread(_))) {
            return Ok(None);
        }
        let symbol = name.sym();
        let Some(&arity) = self.functions.get(&symbol) else {
            return Ok(None);
        };
        let signature = self.signatures.get(&symbol);
        let mut code = String::from("{");
        let mut vec_binds = Vec::new();
        for (index, arg) in call.args().iter().enumerate() {
            let vec_mode = signature
                .and_then(|s| s.param_vec_mode.get(index).copied())
                .unwrap_or(VecMode::None);
            if vec_mode != VecMode::None
                && let Some((sym, local_mode)) = self.vec_mode(arg)
            {
                let arg_code = match (vec_mode, local_mode) {
                    (VecMode::Ref, _) | (VecMode::U8Ref, VecMode::U8Ref | VecMode::U8MutRef) => {
                        if self.unboxed_vec_params.contains_key(&sym) {
                            format!("&*v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        }
                    }
                    (VecMode::MutRef, VecMode::MutRef)
                    | (VecMode::U8MutRef, VecMode::U8MutRef)
                    | (VecMode::I32MutRef, VecMode::I32MutRef) => {
                        if self.unboxed_vec_params.contains_key(&sym) {
                            format!("&mut *v{}", sym.get())
                        } else {
                            format!("&mut v{}", sym.get())
                        }
                    }
                    _ => unreachable!(),
                };
                vec_binds.push(format!("let _arg{index} = {arg_code};"));
                continue;
            }
            let fact = signature.and_then(|signature| signature.parameters.get(index));
            let reassigned = signature
                .and_then(|s| s.parameter_reassigned.get(index).copied())
                .unwrap_or(true);
            let arg = match fact {
                Some(Fact::Int) => self.int_expression(arg, locals)?,
                Some(Fact::Number) => self.number_expression(arg, locals)?,
                Some(Fact::NumberOrUndefined) => self.number_opt_expression(arg, locals)?,
                Some(Fact::Boolean) => self.boolean_expression(arg, locals)?,
                Some(f) if f.is_array() => {
                    if !reassigned {
                        self.array_ref_expression(arg, locals)?
                    } else {
                        self.array_expression(arg, locals)?
                    }
                }
                _ => self.expression(arg, locals)?,
            };
            write!(code, "let _arg{index} = {arg};").unwrap();
        }
        for bind in vec_binds {
            code.push_str(&bind);
        }
        let arguments = (0..arity)
            .map(|index| {
                if index < call.args().len() {
                    format!("_arg{index}")
                } else {
                    "Value::Undefined".into()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        write!(code, "f{}({arguments})? }}", symbol.get()).unwrap();
        let ret = signature.map_or(Fact::Generic, |s| s.returns);
        Ok(Some((code, ret)))
    }

    fn boolean_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()) == Fact::Boolean =>
            {
                return Ok(format!("v{}", name.sym().get()));
            }
            Expression::Literal(literal) => {
                if let LiteralKind::Bool(value) = literal.kind() {
                    return Ok(value.to_string());
                }
            }
            Expression::Parenthesized(inner) => {
                return self.boolean_expression(inner.expression(), locals);
            }
            Expression::Unary(unary) if unary.op() == UnaryOp::Not => {
                if self.specialize && self.facts.expression(unary.target()) == Fact::Boolean {
                    return Ok(format!(
                        "!({})",
                        self.boolean_expression(unary.target(), locals)?
                    ));
                }
            }
            Expression::Binary(binary) if self.specialize => {
                let lf = self.expr_fact(binary.lhs());
                let rf = self.expr_fact(binary.rhs());
                match binary.op() {
                    BinaryOp::Relational(op) if lf == Fact::Int && rf == Fact::Int => {
                        if let Some(cmp) = numeric_comparison(op) {
                            let l = self.int_expression(binary.lhs(), locals)?;
                            let r = self.int_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} {cmp} {r})"));
                        }
                    }
                    BinaryOp::Relational(op) if lf.is_number() && rf.is_number() => {
                        if let Some(cmp) = numeric_comparison(op) {
                            let l = self.number_expression(binary.lhs(), locals)?;
                            let r = self.number_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} {cmp} {r})"));
                        }
                    }
                    BinaryOp::Relational(op)
                        if lf.is_numeric_or_undef() && rf.is_numeric_or_undef() =>
                    {
                        if let Some(sym) = aot_inference::narrow_defined(expr, self.intrinsics)
                            && locals.contains_key(&sym)
                            && self.facts.binding(sym) == Fact::NumberOrUndefined
                        {
                            return Ok(format!("v{}.is_some()", sym.get()));
                        }
                        if matches!(
                            op,
                            RelationalOp::LessThan
                                | RelationalOp::LessThanOrEqual
                                | RelationalOp::GreaterThan
                                | RelationalOp::GreaterThanOrEqual
                        ) && let Some(cmp) = numeric_comparison(op)
                        {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(format!(
                                "matches!(({l}, {r}), (Some(a), Some(b)) if a {cmp} b)"
                            ));
                        }
                        if op == RelationalOp::StrictEqual {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} == {r})"));
                        }
                        if op == RelationalOp::StrictNotEqual {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} != {r})"));
                        }
                    }
                    BinaryOp::Logical(LogicalOp::And)
                        if lf == Fact::Boolean && rf == Fact::Boolean =>
                    {
                        let l = self.boolean_expression(binary.lhs(), locals)?;
                        let r = self.boolean_expression(binary.rhs(), locals)?;
                        return Ok(format!("({l} && {r})"));
                    }
                    BinaryOp::Logical(LogicalOp::Or)
                        if lf == Fact::Boolean && rf == Fact::Boolean =>
                    {
                        let l = self.boolean_expression(binary.lhs(), locals)?;
                        let r = self.boolean_expression(binary.rhs(), locals)?;
                        return Ok(format!("({l} || {r})"));
                    }
                    _ => {}
                }
            }
            Expression::Call(call) if self.specialize => {
                if let Some((generated, Fact::Boolean)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
            }
            _ => {}
        }
        Ok(format!("({}).truthy()", self.expression(expr, locals)?))
    }

    fn array_ref_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()).is_array() =>
            {
                let sym = name.sym();
                if self.borrowed_arrays.contains(&sym) {
                    return Ok(format!("v{}", sym.get()));
                }
                return Ok(format!("&v{}", sym.get()));
            }
            Expression::Parenthesized(inner) => {
                return self.array_ref_expression(inner.expression(), locals);
            }
            _ => {}
        }
        Ok(format!("&({})", self.array_expression(expr, locals)?))
    }

    fn array_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if let Some((sym, mode)) = self.vec_mode(expr) {
            return Ok(match mode {
                VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                    "runtime::ArrayHandle::packed(v{}.iter().map(|&x| f64::from(x)).collect())",
                    sym.get()
                ),
                VecMode::I64MutRef => format!(
                    "runtime::ArrayHandle::packed(v{}.iter().map(|&x| x as f64).collect())",
                    sym.get()
                ),
                _ => format!("runtime::ArrayHandle::packed(v{}.to_vec())", sym.get()),
            });
        }
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()).is_array() =>
            {
                return Ok(format!("v{}.clone()", name.sym().get()));
            }
            Expression::Parenthesized(inner) => {
                return self.array_expression(inner.expression(), locals);
            }
            _ => {}
        }
        Ok(format!(
            "({}).array_handle()?",
            self.expression(expr, locals)?
        ))
    }

    fn numeric_array_access(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<Option<(String, String)>> {
        if let PropertyAccess::Simple(property) = property
            && self.facts.expression(property.target()).is_array()
            && let PropertyAccessField::Expr(key) = property.field()
            && self.facts.expression(key).is_numeric_or_undef()
        {
            let receiver = self.array_ref_expression(property.target(), locals)?;
            let index = self.number_expression(key, locals)?;
            return Ok(Some((receiver, index)));
        }
        Ok(None)
    }

    fn matrix_number_access(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<Option<(String, String, String)>> {
        if let PropertyAccess::Simple(outer) = property
            && let PropertyAccessField::Expr(col_expr) = outer.field()
            && self.facts.expression(col_expr).is_numeric_or_undef()
            && let Expression::PropertyAccess(PropertyAccess::Simple(inner)) =
                unwrap_parens_expr(outer.target())
            && self.facts.expression(inner.target()) == Fact::NumberMatrix
            && let PropertyAccessField::Expr(row_expr) = inner.field()
            && self.facts.expression(row_expr).is_numeric_or_undef()
        {
            let receiver = self.array_ref_expression(inner.target(), locals)?;
            let row = self.number_expression(row_expr, locals)?;
            let col = self.number_expression(col_expr, locals)?;
            return Ok(Some((receiver, row, col)));
        }
        Ok(None)
    }

    fn number_opt_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name) => {
                let sym = name.sym();
                if locals.contains_key(&sym) {
                    let fact = self.binding_fact(sym);
                    if fact == Fact::NumberOrUndefined {
                        return Ok(format!("v{}", sym.get()));
                    }
                    if fact == Fact::Int {
                        return Ok(format!("Some(v{} as f64)", sym.get()));
                    } else if fact == Fact::Number {
                        return Ok(format!("Some(v{})", sym.get()));
                    }
                } else if self.name(sym) == Some("undefined") {
                    return Ok("None".into());
                }
            }
            Expression::Parenthesized(inner) => {
                return self.number_opt_expression(inner.expression(), locals);
            }
            Expression::PropertyAccess(property) if self.specialize => {
                if let Some((receiver, row, col)) = self.matrix_number_access(property, locals)? {
                    return Ok(format!("({receiver}).get_nested_number({row}, {col})?"));
                }
                if let PropertyAccess::Simple(prop) = property
                    && self.facts.expression(prop.target()).is_number_array()
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && self.expr_fact(key).is_numeric_or_undef()
                {
                    let target = unwrap_parens_expr(prop.target());
                    let key_is_int = self.expr_fact(key) == Fact::Int;
                    if let Some((sym, mode)) = self.vec_mode(target) {
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        };
                        if mode == VecMode::I64MutRef {
                            if key_is_int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(format!(
                                    "runtime::vec_i64_get_int({ref_code}, {idx}).map(|x| x as f64)"
                                ));
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(format!(
                                "runtime::vec_i64_get({ref_code}, {idx}).map(|x| x as f64)"
                            ));
                        }
                        if matches!(mode, VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef) {
                            if key_is_int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(format!(
                                    "runtime::vec_elem_get_int({ref_code}, {idx}).map(f64::from)"
                                ));
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(format!(
                                "runtime::vec_elem_get({ref_code}, {idx}).map(f64::from)"
                            ));
                        }
                        if key_is_int {
                            let idx = self.int_expression(key, locals)?;
                            return Ok(format!("runtime::vec_get_int({ref_code}, {idx})"));
                        }
                        let idx = self.number_expression(key, locals)?;
                        return Ok(format!("runtime::vec_get({ref_code}, {idx})"));
                    }
                    let receiver = self.array_ref_expression(target, locals)?;
                    if key_is_int {
                        let idx = self.int_expression(key, locals)?;
                        return Ok(format!("({receiver}).get_number_int({idx})?"));
                    }
                    let idx = self.number_expression(key, locals)?;
                    return Ok(format!("({receiver}).get_number({idx})?"));
                }
            }
            Expression::Call(call) if self.specialize => {
                if let Some((generated, Fact::NumberOrUndefined)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
                if let Some((generated, Fact::Number)) = self.named_call(call, locals)? {
                    return Ok(format!("Some({generated})"));
                }
            }
            _ => {}
        }
        if self.facts.expression(expr).is_number() {
            return Ok(format!("Some({})", self.number_expression(expr, locals)?));
        }
        Ok(format!(
            "{{ let _v = {}; match _v {{ Value::Undefined => None, _ => Some(_v.number()?) }} }}",
            self.expression(expr, locals)?
        ))
    }

    fn int_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.binding_fact(name.sym()) == Fact::Int =>
            {
                return Ok(format!("v{}", name.sym().get()));
            }
            Expression::Literal(literal) => {
                if let LiteralKind::Int(value) = literal.kind() {
                    return Ok(format!("({}i64)", *value));
                }
            }
            Expression::Parenthesized(inner) => {
                return self.int_expression(inner.expression(), locals);
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()).is_array() =>
            {
                if let Some((sym, _)) = self.vec_mode(property.target()) {
                    return Ok(format!("(v{}.len() as i64)", sym.get()));
                }
                let receiver = self.array_ref_expression(property.target(), locals)?;
                return Ok(format!("({receiver}).len_int()"));
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if self.specialize
                    && let PropertyAccessField::Expr(key) = property.field()
                    && let Some((sym, mode)) = self.vec_mode(property.target())
                    && matches!(mode, VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef)
                    && self.facts.expression(key).is_numeric_or_undef() =>
            {
                let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                    format!("v{}", sym.get())
                } else {
                    format!("&v{}", sym.get())
                };
                if self.expr_fact(key) == Fact::Int {
                    let idx = self.int_expression(key, locals)?;
                    return Ok(format!(
                        "(runtime::vec_elem_get_int({ref_code}, {idx}).unwrap_or(0) as i64)"
                    ));
                }
                let idx = self.number_expression(key, locals)?;
                return Ok(format!(
                    "(runtime::vec_elem_get({ref_code}, {idx}).unwrap_or(0) as i64)"
                ));
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()) == Fact::String =>
            {
                let receiver = self.value_ref_expression(property.target(), locals)?;
                return Ok(format!("runtime::str_len_int({receiver})?"));
            }
            Expression::Call(_) if !self.int_overrides.is_empty() && self.is_floor_halving_expr(expr).is_some() => {
                let lhs = self.is_floor_halving_expr(expr).unwrap();
                return Ok(format!("(({}) >> 1)", self.int_expression(lhs, locals)?));
            }
            Expression::Call(call) if self.facts.expression(expr) == Fact::Int => {
                if let Some((generated, Fact::Int)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
            }
            Expression::Unary(unary)
                if matches!(unary.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Tilde) =>
            {
                if unary.op() == UnaryOp::Tilde {
                    let inner = self.int_expression(unary.target(), locals)?;
                    return Ok(format!("(!({inner} as i32) as i64)"));
                }
                if self.expr_fact(unary.target()) == Fact::Int {
                    let inner = self.int_expression(unary.target(), locals)?;
                    return Ok(match unary.op() {
                        UnaryOp::Plus => inner,
                        UnaryOp::Minus => format!("({inner}).wrapping_neg()"),
                        _ => unreachable!(),
                    });
                }
            }
            Expression::Conditional(cond)
                if self.specialize
                    && self.expr_fact(cond.condition()) == Fact::Boolean
                    && self.expr_fact(cond.if_true()) == Fact::Int
                    && self.expr_fact(cond.if_false()) == Fact::Int =>
            {
                let c = self.boolean_expression(cond.condition(), locals)?;
                let t = self.int_expression(cond.if_true(), locals)?;
                let f = self.int_expression(cond.if_false(), locals)?;
                return Ok(format!("(if {c} {{ {t} }} else {{ {f} }})"));
            }
            Expression::Update(update) => {
                use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
                if let UpdateTarget::Identifier(name) = update.target()
                    && locals.get(&name.sym()) == Some(&true)
                    && self.binding_fact(name.sym()) == Fact::Int
                {
                    let id = name.sym().get();
                    return Ok(match update.op() {
                        UpdateOp::IncrementPost => {
                            format!("{{ let _old = v{id}; v{id} = _old.wrapping_add(1); _old }}")
                        }
                        UpdateOp::DecrementPost => {
                            format!("{{ let _old = v{id}; v{id} = _old.wrapping_sub(1); _old }}")
                        }
                        UpdateOp::IncrementPre => {
                            format!("{{ v{id} = v{id}.wrapping_add(1); v{id} }}")
                        }
                        UpdateOp::DecrementPre => {
                            format!("{{ v{id} = v{id}.wrapping_sub(1); v{id} }}")
                        }
                    });
                }
            }
            Expression::Binary(binary) => {
                let lf = self.expr_fact(binary.lhs());
                let rf = self.expr_fact(binary.rhs());
                match binary.op() {
                    BinaryOp::Arithmetic(op) if lf == Fact::Int && rf == Fact::Int => {
                        let l = self.int_expression(binary.lhs(), locals)?;
                        let r = self.int_expression(binary.rhs(), locals)?;
                        match op {
                            ArithmeticOp::Add => return Ok(format!("({l}.wrapping_add({r}))")),
                            ArithmeticOp::Sub => return Ok(format!("({l}.wrapping_sub({r}))")),
                            ArithmeticOp::Mul => return Ok(format!("({l}.wrapping_mul({r}))")),
                            ArithmeticOp::Mod => return Ok(format!("(if {r} == 0 {{ 0 }} else {{ {l} % {r} }})")),
                            _ => {}
                        }
                    }
                    BinaryOp::Bitwise(bit_op) => {
                        use boa_ast::expression::operator::binary::BitwiseOp;
                        let l = self.int_expression(binary.lhs(), locals)?;
                        let r = self.int_expression(binary.rhs(), locals)?;
                        let expr = match bit_op {
                            BitwiseOp::And => format!("((({l} as i32) & ({r} as i32)) as i64)"),
                            BitwiseOp::Or => format!("((({l} as i32) | ({r} as i32)) as i64)"),
                            BitwiseOp::Xor => format!("((({l} as i32) ^ ({r} as i32)) as i64)"),
                            BitwiseOp::Shl => format!("((({l} as i32).wrapping_shl(({r} as u32) & 31)) as i64)"),
                            BitwiseOp::Shr => format!("((({l} as i32).wrapping_shr(({r} as u32) & 31)) as i64)"),
                            BitwiseOp::UShr => format!("((({l} as u32).wrapping_shr(({r} as u32) & 31)) as i64)"),
                        };
                        return Ok(expr);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if self.specialize {
            match self.facts.expression(expr) {
                Fact::Number => {
                    return Ok(format!(
                        "(runtime::to_i32({}) as i64)",
                        self.number_expression(expr, locals)?
                    ));
                }
                Fact::NumberOrUndefined => {
                    return Ok(format!(
                        "(runtime::to_i32(({}).unwrap_or(0.0)) as i64)",
                        self.number_opt_expression(expr, locals)?
                    ));
                }
                _ => {}
            }
        }
        Ok(format!(
            "(runtime::to_i32(({}).number()?) as i64)",
            self.expression(expr, locals)?
        ))
    }

    fn number_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if self.specialize && self.expr_fact(expr) == Fact::Int {
            return Ok(format!("({} as f64)", self.int_expression(expr, locals)?));
        }
        match expr {
            Expression::Identifier(name) if locals.contains_key(&name.sym()) => {
                let fact = self.facts.binding(name.sym());
                if fact == Fact::Number {
                    return Ok(format!("v{}", name.sym().get()));
                }
                if fact == Fact::NumberOrUndefined {
                    return Ok(format!("v{}.unwrap_or(f64::NAN)", name.sym().get()));
                }
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if self.facts.expression(expr) == Fact::Number =>
            {
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()).is_array()
                {
                    if let Some((sym, _)) = self.vec_mode(property.target()) {
                        return Ok(format!("(v{}.len() as f64)", sym.get()));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(format!("({receiver}).len()"));
                }
                if let PropertyAccessField::Expr(key) = property.field()
                    && self.facts.expression(property.target()).is_array()
                    && self.facts.tuple_element(property.target(), key) == Some(Fact::Number)
                {
                    let idx = self.number_expression(key, locals)?;
                    if let Some((sym, _)) = self.vec_mode(property.target()) {
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        };
                        return Ok(format!("runtime::vec_get({ref_code}, {idx}).unwrap_or(f64::NAN)"));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(format!("({receiver}).get_number({idx})?.unwrap_or(f64::NAN)"));
                }
            }
            Expression::Call(call) if self.facts.expression(expr).is_number() => {
                if let Some((generated, Fact::Number)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
                if let Some((generated, Fact::Int)) = self.named_call(call, locals)? {
                    return Ok(format!("({generated} as f64)"));
                }
                if self.specialize
                    && let Expression::PropertyAccess(PropertyAccess::Simple(property)) =
                        call.function()
                    && let PropertyAccessField::Const(name) = property.field()
                    && Some(name.sym()) == self.intrinsics.char_code_at
                    && let [arg] = call.args()
                    && self.facts.expression(arg) == Fact::Int
                {
                    let receiver = self.value_ref_expression(property.target(), locals)?;
                    let idx = self.int_expression(arg, locals)?;
                    return Ok(format!("runtime::str_char_code_at({receiver}, {idx})?"));
                }
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let Expression::Identifier(obj) = prop.target()
                    && Some(obj.sym()) == self.intrinsics.math
                    && let PropertyAccessField::Const(method) = prop.field()
                    && let Some(mname) = self.name(method.sym())
                {
                    match (mname, call.args()) {
                        ("abs", [a]) => {
                            return Ok(format!("({}).abs()", self.number_expression(a, locals)?));
                        }
                        ("floor", [a]) => {
                            if let Expression::Binary(bin) = unwrap_parens_expr(a)
                                && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Div)
                                && let Expression::Literal(lit) = unwrap_parens_expr(bin.rhs())
                                && let LiteralKind::Int(k) = lit.kind()
                                && *k > 0
                                && !(*k as u64).is_power_of_two()
                            {
                                return Ok(format!(
                                    "runtime::floor_div_const({}, {k}i64)",
                                    self.number_expression(bin.lhs(), locals)?
                                ));
                            }
                            return Ok(format!("({}).floor()", self.number_expression(a, locals)?));
                        }
                        ("ceil", [a]) => {
                            return Ok(format!("({}).ceil()", self.number_expression(a, locals)?));
                        }
                        ("trunc", [a]) => {
                            return Ok(format!("({}).trunc()", self.number_expression(a, locals)?));
                        }
                        ("sqrt", [a]) => {
                            return Ok(format!("({}).sqrt()", self.number_expression(a, locals)?));
                        }
                        _ => {}
                    }
                }
            }
            Expression::Literal(literal) => {
                let value = match literal.kind() {
                    LiteralKind::Int(value) => Some(f64::from(*value)),
                    LiteralKind::Num(value) => Some(*value),
                    _ => None,
                };
                if let Some(value) = value {
                    return Ok(format!("f64::from_bits({})", value.to_bits()));
                }
            }
            Expression::Parenthesized(inner) => {
                return self.number_expression(inner.expression(), locals);
            }
            Expression::Unary(unary)
                if matches!(unary.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Tilde) =>
            {
                let inner = self.number_expression(unary.target(), locals)?;
                return Ok(match unary.op() {
                    UnaryOp::Plus => inner,
                    UnaryOp::Minus => format!("(-({inner}))"),
                    UnaryOp::Tilde => format!("runtime::bit_not({inner})"),
                    _ => unreachable!(),
                });
            }
            Expression::Conditional(cond)
                if self.specialize && self.facts.expression(cond.condition()) == Fact::Boolean =>
            {
                let c = self.boolean_expression(cond.condition(), locals)?;
                let t = self.number_expression(cond.if_true(), locals)?;
                let f = self.number_expression(cond.if_false(), locals)?;
                return Ok(format!("(if {c} {{ {t} }} else {{ {f} }})"));
            }
            Expression::Update(update) => {
                use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
                let delta = match update.op() {
                    UpdateOp::IncrementPre | UpdateOp::IncrementPost => "1.0",
                    UpdateOp::DecrementPre | UpdateOp::DecrementPost => "-1.0",
                };
                let is_post = matches!(
                    update.op(),
                    UpdateOp::IncrementPost | UpdateOp::DecrementPost
                );
                match update.target() {
                    UpdateTarget::Identifier(name)
                        if locals.get(&name.sym()) == Some(&true)
                            && self.facts.binding(name.sym()) == Fact::Number =>
                    {
                        let id = name.sym().get();
                        return Ok(if is_post {
                            format!("{{ let _old = v{id}; v{id} = _old + {delta}; _old }}")
                        } else {
                            format!("{{ v{id} = v{id} + {delta}; v{id} }}")
                        });
                    }
                    UpdateTarget::PropertyAccess(PropertyAccess::Simple(prop)) => {
                        if let PropertyAccessField::Expr(key) = prop.field()
                            && let Some((sym, VecMode::MutRef)) = self.vec_mode(prop.target())
                            && self.facts.expression(key).is_numeric_or_undef()
                        {
                            let id = sym.get();
                            let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                                format!("v{id}")
                            } else {
                                format!("&mut v{id}")
                            };
                            if self.facts.expression(key) == Fact::Int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(if is_post {
                                    format!(
                                        "{{ let _idx = {idx}; let _old = runtime::vec_get_int({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set_int({ref_code}, _idx, _old + {delta})?; _old }}"
                                    )
                                } else {
                                    format!(
                                        "{{ let _idx = {idx}; let _new = runtime::vec_get_int({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; runtime::vec_set_int({ref_code}, _idx, _new)? }}"
                                    )
                                });
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(if is_post {
                                format!(
                                    "{{ let _idx = {idx}; let _old = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set({ref_code}, _idx, _old + {delta})?; _old }}"
                                )
                            } else {
                                format!(
                                    "{{ let _idx = {idx}; let _new = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; runtime::vec_set({ref_code}, _idx, _new)? }}"
                                )
                            });
                        }
                    }
                    _ => {}
                }
            }
            Expression::Binary(binary)
                if let BinaryOp::Arithmetic(operation) = binary.op()
                    && self.facts.expression(binary.lhs()).is_numeric_or_undef()
                    && self.facts.expression(binary.rhs()).is_numeric_or_undef() =>
            {
                if operation == ArithmeticOp::Exp {
                    let left = self.number_expression(binary.lhs(), locals)?;
                    let right = self.number_expression(binary.rhs(), locals)?;
                    return Ok(format!("runtime::number_pow({left}, {right})"));
                }
                if operation == ArithmeticOp::Mod {
                    let left = self.number_expression(binary.lhs(), locals)?;
                    if self.facts.expression(binary.rhs()) == Fact::Int {
                        let right = self.int_expression(binary.rhs(), locals)?;
                        return Ok(format!("runtime::fmod_fast_int({left}, {right})"));
                    }
                    let right = self.number_expression(binary.rhs(), locals)?;
                    return Ok(format!("runtime::fmod_fast({left}, {right})"));
                }
                if let Some(operator) = arithmetic(operation) {
                    let left = self.number_expression(binary.lhs(), locals)?;
                    let right = self.number_expression(binary.rhs(), locals)?;
                    return Ok(format!("({left} {operator} {right})"));
                }
            }
            Expression::Binary(binary) if let BinaryOp::Bitwise(bit_op) = binary.op() => {
                let left = self.number_expression(binary.lhs(), locals)?;
                let right = self.number_expression(binary.rhs(), locals)?;
                let helper = bitwise_helper(bit_op);
                return Ok(format!("runtime::{helper}({left}, {right})"));
            }
            Expression::Call(call)
                if self.specialize
                    && let Expression::PropertyAccess(PropertyAccess::Simple(property)) =
                        call.function()
                    && let PropertyAccessField::Const(name) = property.field()
                    && Some(name.sym()) == self.intrinsics.char_code_at
                    && let [arg] = call.args()
                    && self.facts.expression(arg) == Fact::Int =>
            {
                let receiver = self.expression(property.target(), locals)?;
                let idx = self.int_expression(arg, locals)?;
                return Ok(format!("runtime::str_char_code_at(&({receiver}), {idx})?"));
            }
            _ => {}
        }
        if self.facts.expression(expr) == Fact::NumberOrUndefined {
            return Ok(format!(
                "({}).unwrap_or(f64::NAN)",
                self.number_opt_expression(expr, locals)?
            ));
        }
        Ok(format!("({}).number()?", self.expression(expr, locals)?))
    }

    fn assign_statement(
        &self,
        assign: &boa_ast::expression::operator::assign::Assign,
        locals: &Locals,
    ) -> Result<Option<String>> {
        match assign.lhs() {
            AssignTarget::Identifier(name) if locals.get(&name.sym()) == Some(&true) => {
                let sym = name.sym();
                let id = sym.get();
                match self.binding_fact(sym) {
                    Fact::Int => {
                        let rhs = self.int_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    Fact::Number => {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    Fact::NumberOrUndefined => {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    Fact::Boolean => {
                        let rhs = self.boolean_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    _ => {}
                }
            }
            AssignTarget::Access(property) => {
                if let Some((receiver, row, col)) = self.matrix_number_access(property, locals)? {
                    let rhs_fact = self.facts.expression(assign.rhs());
                    if rhs_fact.is_number() {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!(
                            "({receiver}).set_nested_number({row}, {col}, {rhs}, {})?;", self.strict
                        )));
                    }
                    if rhs_fact.is_numeric_or_undef() {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!(
                            "({receiver}).set_nested_number_opt({row}, {col}, {rhs}, {})?;", self.strict
                        )));
                    }
                }
                if let PropertyAccess::Simple(prop) = property
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && let Some((sym, mode)) = self.vec_mode(prop.target())
                    && matches!(
                        mode,
                        VecMode::MutRef | VecMode::U8MutRef | VecMode::I32MutRef | VecMode::I64MutRef
                    )
                    && self.facts.expression(assign.rhs()).is_numeric_or_undef()
                {
                    let mut_code = if self.unboxed_vec_params.contains_key(&sym) {
                        format!("v{}", sym.get())
                    } else {
                        format!("&mut v{}", sym.get())
                    };
                    if mode == VecMode::I64MutRef {
                        let rhs = if let Some(m) = self.facts.i64_vec_mod_bound(sym)
                            && let Expression::Binary(bin) = unwrap_parens_expr(assign.rhs())
                            && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
                            && let Expression::Binary(add_bin) = unwrap_parens_expr(bin.lhs())
                            && add_bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
                            && let Some(l) = self.try_i64_vec_expr(add_bin.lhs(), locals)?
                            && let Some(r) = self.try_i64_vec_expr(add_bin.rhs(), locals)?
                        {
                            format!(
                                "{{ let _s = ({l}).wrapping_add({r}); if _s >= {m}i64 {{ _s - {m}i64 }} else {{ _s }} }}"
                            )
                        } else {
                            self.try_i64_vec_expr(assign.rhs(), locals)?
                                .ok_or("expected integer expression for i64 vec")?
                        };
                        if self.expr_fact(key) == Fact::Int {
                            let idx = self.int_expression(key, locals)?;
                            return Ok(Some(format!(
                                "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_i64_set_int({mut_code}, _idx, _val)?; }}"
                            )));
                        }
                        let idx = self.number_expression(key, locals)?;
                        return Ok(Some(format!(
                            "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_i64_set({mut_code}, _idx, _val)?; }}"
                        )));
                    }
                    if matches!(mode, VecMode::U8MutRef | VecMode::I32MutRef) {
                        let elem_ty = if mode == VecMode::U8MutRef { "u8" } else { "i32" };
                        let rhs = if self.expr_fact(assign.rhs()) == Fact::Int {
                            format!("({}) as {elem_ty}", self.int_expression(assign.rhs(), locals)?)
                        } else {
                            format!(
                                "runtime::to_i32({}) as {elem_ty}",
                                self.number_expression(assign.rhs(), locals)?
                            )
                        };
                        if self.expr_fact(key) == Fact::Int {
                            let idx = self.int_expression(key, locals)?;
                            return Ok(Some(format!(
                                "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_elem_set_int({mut_code}, _idx, _val)?; }}"
                            )));
                        }
                        let idx = self.number_expression(key, locals)?;
                        return Ok(Some(format!(
                            "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_elem_set({mut_code}, _idx, _val)?; }}"
                        )));
                    }
                    let rhs = self.number_expression(assign.rhs(), locals)?;
                    if self.facts.expression(key) == Fact::Int {
                        let idx = self.int_expression(key, locals)?;
                        return Ok(Some(format!(
                            "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_set_int({mut_code}, _idx, _val)?; }}"
                        )));
                    }
                    let idx = self.number_expression(key, locals)?;
                    return Ok(Some(format!(
                        "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_set({mut_code}, _idx, _val)?; }}"
                    )));
                }
                if let PropertyAccess::Simple(prop) = property
                    && self.facts.expression(prop.target()).is_number_array()
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && self.facts.expression(key).is_numeric_or_undef()
                {
                    let idx = self.number_expression(key, locals)?;
                    let rhs_fact = self.facts.expression(assign.rhs());
                    let receiver = self.array_ref_expression(prop.target(), locals)?;
                    if rhs_fact.is_number() {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("({receiver}).set_number({idx}, {rhs}, {})?;", self.strict)));
                    }
                    if rhs_fact.is_numeric_or_undef() {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("({receiver}).set_number_opt({idx}, {rhs}, {})?;", self.strict)));
                    }
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn record_with_bindings(&mut self, names: impl IntoIterator<Item = Sym>) {
        if !self.with_scopes.is_empty() {
            let depth = self.with_scopes.len();
            self.with_binding_depths.extend(names.into_iter().map(|name| (name, depth)));
        }
    }

    fn with_objects(&self, sym: Sym) -> &[String] {
        &self.with_scopes[self.with_binding_depths.get(&sym).copied().unwrap_or(0)..]
    }

    fn with_lookup(&self, sym: Sym) -> Option<String> {
        let objects = self.with_objects(sym);
        if objects.is_empty() {
            return None;
        }
        let objects = objects.iter().rev().map(|name| format!("&{name}")).collect::<Vec<_>>();
        Some(format!(
            "let __key = {}; let __object = runtime::resolve_with(&__key, &[{}])?;",
            self.text(sym), objects.join(", ")
        ))
    }

    fn with_read(&self, name: Identifier, locals: &Locals) -> String {
        self.expression_inner(&Expression::Identifier(name), locals)
            .unwrap_or_else(|_| format!("runtime::read_global({}, false)?", self.text(name.sym())))
    }

    fn with_write(&self, sym: Sym, locals: &Locals, value: &str) -> String {
        let fallback = match locals.get(&sym) {
            Some(mutable) => format!("v{}.set(__value, {mutable})?", sym.get()),
            None => format!("runtime::write_global(__key.clone(), __value, {})?", self.strict),
        };
        format!(
            "{{ let __value = {value}; if let Some(__target) = __object {{
                runtime::write_with_binding(__target, &__key, __value, {})?
            }} else {{ {fallback} }} }}", self.strict
        )
    }

    fn expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if let Expression::Identifier(name) = expr
            && let Some(lookup) = self.with_lookup(name.sym())
        {
            let fallback = self.with_read(*name, locals);
            return Ok(format!("{{ {lookup} if let Some(__target) = __object {{
                runtime::get(__target, &__key)?
            }} else {{ {fallback} }} }}"));
        }
        if let Expression::Call(call) = expr
            && let Expression::Identifier(name) = unwrap_parens_expr(call.function())
            && let Some(lookup) = self.with_lookup(name.sym())
        {
            let args = self.build_spread_args(call.args(), locals)?;
            let fallback = self.expression_inner(expr, locals).unwrap_or_else(|_| {
                let callee = self.with_read(*name, locals);
                format!("({callee}).call(&({args}))?")
            });
            return Ok(format!("{{ {lookup} if let Some(__target) = __object {{
                let __callee = runtime::get(__target, &__key)?;
                __callee.call_with_receiver(__target.clone(), &({args}))?
            }} else {{ {fallback} }} }}"));
        }
        self.expression_inner(expr, locals)
    }

    fn optional_chain(&self, chain: &Optional, locals: &Locals) -> Result<String> {
        let (target, receiver) = match unwrap_parens_expr(chain.target()) {
            Expression::PropertyAccess(PropertyAccess::Simple(access)) => {
                let target = self.expression(access.target(), locals)?;
                let key = match access.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                };
                (format!("runtime::get(&chain_receiver, &({key}))?"), target)
            }
            Expression::PropertyAccess(PropertyAccess::Private(access)) => {
                let target = self.expression(access.target(), locals)?;
                let id = self.private_ids.get(&access.field().description()).ok_or("undeclared private field")?;
                (format!("runtime::get_private_field(&chain_receiver, private_id{id})?"), target)
            }
            Expression::PropertyAccess(PropertyAccess::Super(access)) => {
                let home = self.home_object.ok_or("super property access outside method")?;
                let key = match access.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                };
                (format!("runtime::super_get(&{home}, &({key}), &chain_receiver)?"), self.receiver.into())
            }
            target => (self.expression(target, locals)?, "Value::Undefined".into()),
        };
        let mut code = format!("{{ let chain_receiver = {receiver}; let mut chain_value = {target}; 'optional: {{");
        for operation in chain.chain() {
            if operation.shorted() {
                code.push_str("if matches!(chain_value, Value::Null | Value::Undefined) { break 'optional (Value::Undefined, Value::Undefined); }");
            }
            match operation.kind() {
                OptionalOperationKind::SimplePropertyAccess { field } => {
                    let key = match field {
                        PropertyAccessField::Const(name) => self.text(name.sym()),
                        PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                    };
                    write!(code, "let chain_receiver = chain_value; chain_value = runtime::get(&chain_receiver, &({key}))?;").unwrap();
                }
                OptionalOperationKind::PrivatePropertyAccess { field } => {
                    let id = self.private_ids.get(&field.description()).ok_or("undeclared private field")?;
                    write!(code, "let chain_receiver = chain_value; chain_value = runtime::get_private_field(&chain_receiver, private_id{id})?;").unwrap();
                }
                OptionalOperationKind::Call { args } => {
                    let args = self.build_spread_args(args, locals)?;
                    write!(code, "let chain_args = {args}; chain_value = chain_value.call_with_receiver(chain_receiver, &chain_args)?; let chain_receiver = Value::Undefined;").unwrap();
                }
            }
        }
        code.push_str("(chain_value, chain_receiver) } }");
        Ok(code)
    }

    fn expression_inner(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok(match expr {
            Expression::Literal(literal) => match literal.kind() {
                LiteralKind::Int(value) => number(f64::from(*value)),
                LiteralKind::Num(value) => number(*value),
                LiteralKind::BigInt(value) => format!("runtime::bigint_str({:?})", value.to_string()),
                LiteralKind::Bool(value) => format!("Value::Bool({value})"),
                LiteralKind::String(symbol) => self.text(*symbol),
                LiteralKind::Null => "Value::Null".into(),
                _ => return Err(unsupported()),
            },
            Expression::Identifier(name) => {
                let symbol = name.sym();
                if locals.contains_key(&symbol) {
                    if self.shared_bindings {
                        return Ok(format!("v{}.get()?", symbol.get()));
                    }
                    let fact = self.facts.binding(symbol);
                    if fact == Fact::Int {
                        format!("Value::Number(v{} as f64)", symbol.get())
                    } else if fact == Fact::Number {
                        format!("Value::Number(v{})", symbol.get())
                    } else if fact == Fact::NumberOrUndefined {
                        format!(
                            "v{}.map_or(Value::Undefined, Value::Number)",
                            symbol.get()
                        )
                    } else if fact == Fact::Boolean {
                        format!("Value::Bool(v{})", symbol.get())
                    } else if self.specialize && let Some((_, mode)) = self.vec_mode(expr) {
                        match mode {
                            VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                                "Value::Array(runtime::ArrayHandle::packed(v{}.iter().map(|&x| f64::from(x)).collect()))",
                                symbol.get()
                            ),
                            VecMode::I64MutRef => format!(
                                "Value::Array(runtime::ArrayHandle::packed(v{}.iter().map(|&x| x as f64).collect()))",
                                symbol.get()
                            ),
                            _ => format!(
                                "Value::Array(runtime::ArrayHandle::packed(v{}.to_vec()))",
                                symbol.get()
                            ),
                        }
                    } else if fact.is_array() {
                        format!("Value::Array(v{}.clone())", symbol.get())
                    } else {
                        format!("v{}.clone()", symbol.get())
                    }
                } else {
                    if let Some(name) = self.error_name(symbol) {
                        return Ok(format!("runtime::error_constructor({name:?})"));
                    }
                    match self.name(symbol) {
                        Some("undefined") => "Value::Undefined".into(),
                        Some("Infinity") => number(f64::INFINITY),
                        Some("NaN") => number(f64::NAN),
                        Some("globalThis") if self.shared_bindings => "runtime::global_this()".into(),
                        Some("$262") if self.shared_bindings => "runtime::test262_object()".into(),
                        Some("JSON") => "runtime::json_object()".into(),
                        Some("Symbol") => "runtime::symbol_function()".into(),
                        Some("Reflect") => "runtime::reflect_object()".into(),
                        Some("Proxy") => "runtime::proxy_function()".into(),
                        Some("Map") => "runtime::collections::map_function()".into(),
                        Some("Set") => "runtime::collections::set_function()".into(),
                        Some("WeakMap") => "runtime::collections::weakmap_function()".into(),
                        Some("WeakSet") => "runtime::collections::weakset_function()".into(),
                        Some("WeakRef") => "runtime::collections::weakref_function()".into(),
                        Some("FinalizationRegistry") => "runtime::collections::finalization_registry_function()".into(),
                        Some("RegExp") => "runtime::regexp::regexp_function()".into(),
                        Some("Date") => "runtime::date::date_function()".into(),
                        Some("Promise") => "runtime::promise::promise_function()".into(),
                        Some("Atomics") => "runtime::typed_array::atomics_object()".into(),
                        Some("Temporal") => "runtime::temporal::temporal_object()".into(),
                        Some("Iterator") => "runtime::extras::iterator_function()".into(),
                        Some("DisposableStack") => "runtime::extras::disposable_stack_function()".into(),
                        Some("AsyncDisposableStack") => "runtime::extras::async_disposable_stack_function()".into(),
                        Some("AggregateError") => "runtime::date::aggregate_error_constructor()".into(),
                        Some("SuppressedError") => "runtime::date::suppressed_error_constructor()".into(),
                        Some("parseInt" | "parseFloat" | "isNaN" | "isFinite"
                            | "decodeURI" | "decodeURIComponent" | "encodeURI" | "encodeURIComponent") => {
                            format!("runtime::read_global({}, false)?", self.text(symbol))
                        }
                        Some("ArrayBuffer") => "runtime::typed_array::array_buffer_function()".into(),
                        Some("SharedArrayBuffer") => "runtime::typed_array::shared_array_buffer_function()".into(),
                        Some("DataView") => "runtime::typed_array::data_view_function()".into(),
                        Some("Int8Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Int8)".into(),
                        Some("Uint8Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint8)".into(),
                        Some("Uint8ClampedArray") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint8Clamped)".into(),
                        Some("Int16Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Int16)".into(),
                        Some("Uint16Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint16)".into(),
                        Some("Int32Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Int32)".into(),
                        Some("Uint32Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint32)".into(),
                        Some("Float16Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Float16)".into(),
                        Some("Float32Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Float32)".into(),
                        Some("Float64Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Float64)".into(),
                        Some("BigInt64Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::BigInt64)".into(),
                        Some("BigUint64Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::BigUint64)".into(),
                        Some("Object") => "runtime::object_function()".into(),
                        Some("String") => "runtime::string_function()".into(),
                        Some("Number") => "runtime::number_function()".into(),
                        Some("Array") => "runtime::array_function()".into(),
                        Some("Math") => "runtime::math_object()".into(),
                        Some("BigInt") => "runtime::bigint_function()".into(),
                        Some("Boolean") => "runtime::boolean_function()".into(),
                        Some("eval") if self.allow_ferric_vm => {
                            self.uses_ferric_vm.set(true);
                            self.vm_needs_parser.set(true);
                            "Value::compiled_function(false, |_, _, args| ferric_vm::indirect_eval(args))".into()
                        }
                        Some("eval") if self.shared_bindings => {
                            "Value::compiled_function(false, |_, _, _| Err(\"runtime-created JavaScript source is outside the native subset\".into()))".into()
                        }
                        Some(ctor_name) if self.allow_ferric_vm && dynamic_function_kind(ctor_name).is_some() => {
                            let kind = dynamic_function_kind(ctor_name).unwrap();
                            self.uses_ferric_vm.set(true);
                            self.vm_needs_parser.set(true);
                            format!("Value::compiled_function(true, |_, _, args| ferric_vm::dynamic_function({kind}, args))")
                        }
                        Some("Function") => "runtime::function_constructor()".into(),
                        _ if self.can_resolve_global_property(symbol) => {
                            format!("runtime::read_global({}, false)?", self.text(symbol))
                        }
                        _ => return Err(at(expr, "unbound identifier or unsupported capture")),
                    }
                }
            }
            Expression::This(_) if self.shared_bindings => self.receiver.into(),
            Expression::NewTarget(_) if self.shared_bindings => self.new_target.into(),
            Expression::ArrowFunction(function) => {
                self.closure(function.parameters(), function.body(), locals, false, FunctionKind::Arrow)?
            }
            Expression::FunctionExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, false, false,
                )?
            }
            Expression::AsyncArrowFunction(function) => {
                self.closure(function.parameters(), function.body(), locals, true, FunctionKind::Arrow)?
            }
            Expression::AsyncFunctionExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, true, false,
                )?
            }
            Expression::GeneratorExpression(function)
                if self.force_ferric_vm && self.with_scopes.is_empty() && !function.has_binding_identifier() =>
            {
                self.uses_ferric_vm.set(true);
                self.precompile_vm_fn(
                    function.parameters(),
                    function.body(),
                    locals,
                    "ferric_vm::FunctionKind::Generator",
                )?
            }
            Expression::AsyncGeneratorExpression(function)
                if self.force_ferric_vm && self.with_scopes.is_empty() && !function.has_binding_identifier() =>
            {
                self.uses_ferric_vm.set(true);
                self.precompile_vm_fn(
                    function.parameters(),
                    function.body(),
                    locals,
                    "ferric_vm::FunctionKind::AsyncGenerator",
                )?
            }
            Expression::GeneratorExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, false, true,
                )?
            }
            Expression::AsyncGeneratorExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, true, true,
                )?
            }
            Expression::Optional(chain) if self.shared_bindings => format!("({}).0", self.optional_chain(chain, locals)?),
            Expression::BinaryInPrivate(b) => {
                let id = self.private_ids.get(&b.lhs().description())
                    .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                let rhs = self.expression(b.rhs(), locals)?;
                format!("Value::Bool(runtime::has_private_field(&({rhs}), private_id{id})?)")
            }
            Expression::TemplateLiteral(tmpl) => {
                let mut parts = Vec::new();
                for elem in tmpl.elements() {
                    match elem {
                        boa_ast::expression::literal::TemplateElement::String(sym) => {
                            let s = self.text(*sym);
                            if !s.is_empty() {
                                parts.push(s);
                            }
                        }
                        boa_ast::expression::literal::TemplateElement::Expr(e) => {
                            let ev = self.expression(e, locals)?;
                            parts.push(format!("runtime::to_string({ev})?"));
                        }
                    }
                }
                if parts.is_empty() {
                    "Value::static_text(&[])".into()
                } else if parts.len() == 1 {
                    parts.into_iter().next().unwrap()
                } else {
                    format!("runtime::concat_strings(&[{}])?", parts.join(", "))
                }
            }
            Expression::TaggedTemplate(tagged) => {
                let mut cooked_parts = Vec::new();
                for c in tagged.cookeds() {
                    match c {
                        Some(sym) => cooked_parts.push(self.text(*sym)),
                        None => cooked_parts.push("Value::Undefined".into()),
                    }
                }
                let mut raw_parts = Vec::new();
                for r in tagged.raws() {
                    raw_parts.push(self.text(*r));
                }
                let mut arg_exprs = Vec::new();
                for e in tagged.exprs() {
                    arg_exprs.push(self.expression(e, locals)?);
                }
                let tag_call = match unwrap_parens_expr(tagged.tag()) {
                    Expression::PropertyAccess(prop) => {
                        let (recv, key) = self.property(prop, locals)?;
                        format!("{{ let _recv = {recv}; let _key = {key}; let _fn = runtime::get(&_recv, &_key)?; _fn.call_with_receiver(_recv, &_targs)? }}")
                    }
                    other => {
                        let callee = self.expression(other, locals)?;
                        format!("({callee}).call(&_targs)?")
                    }
                };
                format!(
                    "{{ let _raw = Value::array(vec![{}]); runtime::freeze_array(&_raw)?; let _tmpl = Value::array(vec![{}]); runtime::set_template_raw(&_tmpl, _raw)?; let mut _targs = vec![_tmpl]; _targs.extend([{}]); {tag_call} }}",
                    raw_parts.join(", "),
                    cooked_parts.join(", "),
                    arg_exprs.join(", "),
                )
            }
            Expression::Yield(yield_expr) => {
                let target = yield_expr.target()
                    .map(|e| self.expression(e, locals))
                    .transpose()?
                    .unwrap_or_else(|| "Value::Undefined".into());
                let suspension = if yield_expr.delegate() {
                    format!(
                        "runtime::generator::yield_delegate(__gen_ch_body.clone(), {target}, {}).await?",
                        self.in_async_generator
                    )
                } else if self.in_async_generator {
                    format!("runtime::generator::yield_async_value(__gen_ch_body.clone(), {target}).await?")
                } else {
                    format!("runtime::generator::yield_value(__gen_ch_body.clone(), {target}).await?")
                };
                let completion = if self.completion_boundary.is_some() {
                    "runtime::Completion::Return(value)"
                } else {
                    "value"
                };
                format!("match {suspension} {{ runtime::generator::Resume::Next(value) => value, runtime::generator::Resume::Return(value) => return Ok({completion}), }}")
            }
            Expression::ImportCall(call) if call.phase() == ImportPhase::Evaluation => {
                let referrer = self.module_referrer;
                if referrer.is_some() && self.allow_ferric_vm
                    && !matches!(
                        unwrap_parens_expr(call.specifier()),
                        Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::String(_))
                    )
                {
                    self.uses_ferric_vm.set(true);
                    self.vm_needs_parser.set(true);
                }
                let has_operand = |symbol| {
                    contains(call.specifier(), symbol)
                        || call.options().is_some_and(|options| contains(options, symbol))
                };
                let yields = has_operand(ContainsSymbol::YieldExpression);
                let suspends = yields || has_operand(ContainsSymbol::AwaitExpression);
                let specifier = self.expression(call.specifier(), locals)?;
                let options = call.options().map(|options| self.expression(options, locals))
                    .transpose()?.unwrap_or_else(|| "Value::Undefined".into());
                let operands = format!("let specifier = {specifier}; let options = {options};");
                if yields {
                    // A generator return resumes at the yield and must leave
                    // the generator instead of becoming an import rejection.
                    let (outcome, normal) = if self.completion_boundary.is_some() {
                        ("runtime::Completion", "runtime::Completion::Normal")
                    } else {
                        ("Value", "Value::Undefined")
                    };
                    format!(
                        "{{ let mut operands = None; let outcome: JsResult<{outcome}> = async {{
                            {operands} operands = Some((specifier, options)); Ok({normal})
                        }}.await; match outcome {{
                            Ok(value) => match operands {{
                                Some(values) => runtime::modules::import({referrer:?}, Ok(values)),
                                None => return Ok(value),
                            }},
                            Err(error) => runtime::modules::import({referrer:?}, Err(error)),
                        }} }}"
                    )
                } else {
                    let evaluate = if suspends {
                        format!("async {{ {operands} Ok((specifier, options)) }}.await")
                    } else {
                        format!("(|| {{ {operands} Ok((specifier, options)) }})()")
                    };
                    format!("runtime::modules::import({referrer:?}, {evaluate})")
                }
            }
            Expression::ImportMeta(_) => {
                let referrer = self.module_referrer.ok_or_else(unsupported)?;
                format!("runtime::modules::import_meta({referrer})?")
            }
            Expression::Await(await_) if self.asynchronous => {
                let operand = self.expression(await_.target(), locals)?;
                format!("runtime::promise::await_value({operand}).await?")
            }
            Expression::Parenthesized(inner) => self.expression(inner.expression(), locals)?,
            Expression::ArrayLiteral(array) => {
                if array.as_ref().iter().any(|element| matches!(element, Some(Expression::Spread(_)))) {
                    let mut code = String::from("{ let mut items = Vec::new();");
                    for element in array.as_ref() {
                        match element {
                            Some(Expression::Spread(spread)) => {
                                let target = self.expression(spread.target(), locals)?;
                                write!(code, "let mut iter = runtime::get_iterator(&({target}))?; while let Some(v) = iter.step()? {{ items.push(v); }}").unwrap();
                            }
                            Some(element) => {
                                let val = self.expression(element, locals)?;
                                write!(code, "items.push({val});").unwrap();
                            }
                            None => code.push_str("items.push(Value::Hole);"),
                        }
                    }
                    code.push_str("Value::array(items) }");
                    return Ok(code);
                }
                if self.specialize
                    && array.as_ref().iter().all(|element| {
                        element
                            .as_ref()
                            .is_some_and(|expr| self.facts.expression(expr).is_number())
                    })
                {
                    let values = array
                        .as_ref()
                        .iter()
                        .flatten()
                        .map(|expr| self.number_expression(expr, locals))
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(format!(
                        "Value::Array(runtime::ArrayHandle::packed(vec![{}]))",
                        values.join(", ")
                    ));
                }
                let values = array
                    .as_ref()
                    .iter()
                    .map(|element| match element {
                        Some(element) => self.expression(element, locals),
                        None => Ok("Value::Hole".into()),
                    })
                    .collect::<Result<Vec<_>>>()?;
                format!("Value::array(vec![{}])", values.join(", "))
            }
            Expression::ObjectLiteral(object) => {
                let mut code = String::from("{ let object = Value::object();");
                for property in object.properties() {
                    if let PropertyDefinition::SpreadObject(spread) = property {
                        let source = self.expression(spread, locals)?;
                        write!(code, "runtime::copy_data_properties(&object, &({source}), &[])?;").unwrap();
                        continue;
                    }
                    if let PropertyDefinition::IdentifierReference(ident) = property {
                        let key = self.text(ident.sym());
                        let id_expr = Expression::Identifier(*ident);
                        let value = self.expression(&id_expr, locals)?;
                        write!(code, "runtime::define_literal_property(&object, runtime::property_key({key})?, {value}, false)?;").unwrap();
                        continue;
                    }
                    let (name, value, prototype_setter, accessor, is_method) = match property {
                        PropertyDefinition::Property(name, value) => {
                            (name, self.expression(value, locals)?,
                                matches!(name, PropertyName::Literal(name) if self.name(name.sym()) == Some("__proto__")), None, false)
                        }
                        PropertyDefinition::MethodDefinition(method)
                            if self.shared_bindings && matches!(
                                method.kind(), MethodDefinitionKind::Ordinary | MethodDefinitionKind::Async
                                    | MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator
                                    | MethodDefinitionKind::Get | MethodDefinitionKind::Set
                            ) =>
                        {
                            let mc = self.clone_for_body(self.receiver, Some("home_object"), self.super_ctor);
                            let value = mc.closure_gen(
                                method.parameters(),
                                method.body(),
                                locals,
                                matches!(method.kind(), MethodDefinitionKind::Async | MethodDefinitionKind::AsyncGenerator),
                                matches!(method.kind(), MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator),
                                FunctionKind::Method,
                                None,
                            )?;
                            let value = format!("{{ let home_object = object.clone(); {value} }}");
                            let accessor = match method.kind() {
                                MethodDefinitionKind::Get => Some(true),
                                MethodDefinitionKind::Set => Some(false),
                                _ => None,
                            };
                            (method.name(), value, false, accessor, true)
                        }
                        _ => return Err(at(expr, "object literal requires data properties or ordinary methods")),
                    };
                    let key = match name {
                        PropertyName::Literal(name) => self.text(name.sym()),
                        PropertyName::Computed(key) => self.expression(key, locals)?,
                    };
                    if let Some(getter) = accessor {
                        let prefix = if getter { "Some(\"get \")" } else { "Some(\"set \")" };
                        write!(code, "{{ let __k = runtime::property_key({key})?; let __v = ({value}).with_function_name_for_key(&__k, {prefix}); runtime::define_literal_accessor(&object, __k, __v, {getter}); }}").unwrap();
                    } else if is_method {
                        write!(code, "{{ let __k = runtime::property_key({key})?; let __v = ({value}).with_function_name_for_key(&__k, None); runtime::define_literal_property(&object, __k, __v, {prototype_setter})?; }}").unwrap();
                    } else {
                        write!(code, "runtime::define_literal_property(&object, runtime::property_key({key})?, {value}, {prototype_setter})?;").unwrap();
                    }
                }
                code.push_str("object }");
                code
            }
            Expression::RegExpLiteral(re) => {
                let pat = self.name(re.pattern()).unwrap_or("");
                let flags = self.name(re.flags()).unwrap_or("");
                format!("runtime::regexp::make_regexp({pat:?}, {flags:?})?")
            }
            Expression::ClassExpression(class) => {
                let name = class.name().map(|name| name.sym());
                let (binding_name, inferred_name) = if class.name_scope().is_some() {
                    (name, None)
                } else {
                    (None, name)
                };
                self.compile_class(
                    binding_name,
                    inferred_name.map(|sym| self.text(sym)),
                    class.super_ref(),
                    class.constructor(),
                    class.elements(),
                    locals,
                )?
            }
            Expression::SuperCall(call) => {
                let super_ctor = self.super_ctor.ok_or_else(|| at(expr, "super() call outside derived constructor"))?;
                let args = if call.arguments().iter().any(|a| matches!(a, Expression::Spread(_))) {
                    self.build_spread_args(call.arguments(), locals)?
                } else {
                    let list = call.arguments().iter().map(|a| self.expression(a, locals)).collect::<Result<Vec<_>>>()?;
                    format!("vec![{}]", list.join(", "))
                };
                format!(
                    "{{ let super_constructor = {super_ctor}.super_constructor()?; let super_args = {args}; {super_ctor}.construct(super_constructor, &super_args)? }}"
                )
            }
            Expression::PropertyAccess(property) => {
                match property {
                    PropertyAccess::Private(priv_acc) => {
                        let id = self.private_ids.get(&priv_acc.field().description())
                            .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                        let target = self.expression(priv_acc.target(), locals)?;
                        return Ok(format!("runtime::get_private_field(&({target}), private_id{id})?"));
                    }
                    PropertyAccess::Super(super_acc) => {
                        let home = self.home_object.ok_or_else(|| at(expr, "super property access outside method"))?;
                        let key = match super_acc.field() {
                            PropertyAccessField::Const(name) => self.text(name.sym()),
                            PropertyAccessField::Expr(e) => self.expression(e, locals)?,
                        };
                        return Ok(format!("runtime::super_get(&{home}, &({key}), &({}))?", self.receiver));
                    }
                    PropertyAccess::Simple(_) => {}
                }
                if let PropertyAccess::Simple(property) = property
                    && let Expression::Identifier(object) = property.target()
                    && self.with_objects(object.sym()).is_empty()
                    && matches!(self.name(object.sym()), Some("Object" | "Array"))
                    && let PropertyAccessField::Const(name) = property.field()
                    && self.name(name.sym()) == Some("prototype")
                {
                    return Ok(if self.name(object.sym()) == Some("Object") {
                        "runtime::object_prototype()".into()
                    } else {
                        "runtime::array_prototype()".into()
                    });
                }
                if self.specialize
                    && let Some((receiver, row, col)) = self.matrix_number_access(property, locals)?
                {
                    return Ok(format!(
                        "({receiver}).get_nested_number({row}, {col})?.map_or(Value::Undefined, Value::Number)"
                    ));
                }
                if self.specialize
                    && let PropertyAccess::Simple(prop) = property
                    && self.facts.expression(prop.target()).is_array()
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && self.facts.expression(key) == Fact::Int
                {
                    let idx = self.int_expression(key, locals)?;
                    if let Some((sym, mode)) = self.vec_mode(prop.target()) {
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        };
                        return Ok(match mode {
                            VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                                "runtime::vec_elem_get_int({ref_code}, {idx}).map_or(Value::Undefined, |x| Value::Number(f64::from(x)))"
                            ),
                            VecMode::I64MutRef => format!(
                                "runtime::vec_i64_get_int({ref_code}, {idx}).map_or(Value::Undefined, |x| Value::Number(x as f64))"
                            ),
                            _ => format!(
                                "runtime::vec_get_int({ref_code}, {idx}).map_or(Value::Undefined, Value::Number)"
                            ),
                        });
                    }
                    let receiver = self.array_ref_expression(prop.target(), locals)?;
                    return Ok(format!("({receiver}).get_numeric_int({idx})?"));
                }
                if let Some((receiver, index)) = self.numeric_array_access(property, locals)? {
                    if let PropertyAccess::Simple(prop) = property
                        && let Some((sym, mode)) = self.vec_mode(prop.target())
                    {
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        };
                        return Ok(match mode {
                            VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                                "runtime::vec_elem_get({ref_code}, {index}).map_or(Value::Undefined, |x| Value::Number(f64::from(x)))"
                            ),
                            VecMode::I64MutRef => format!(
                                "runtime::vec_i64_get({ref_code}, {index}).map_or(Value::Undefined, |x| Value::Number(x as f64))"
                            ),
                            _ => format!(
                                "runtime::vec_get({ref_code}, {index}).map_or(Value::Undefined, Value::Number)"
                            ),
                        });
                    }
                    return Ok(format!("({receiver}).get_numeric({index})?"));
                }
                if let PropertyAccess::Simple(property) = property
                    && self.facts.expression(property.target()).is_array()
                    && matches!(property.field(), PropertyAccessField::Const(name) if self.name(name.sym()) == Some("length"))
                {
                    if let Some((sym, _)) = self.vec_mode(property.target()) {
                        return Ok(format!("Value::Number(v{}.len() as f64)", sym.get()));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(format!("Value::Number(({receiver}).len())"));
                }
                let (target, key) = self
                    .property_ref(property, locals)
                    .map_err(|reason| at(expr, &reason))?;
                format!("runtime::get({target}, {key})?")
            }
            Expression::Assign(assign) => {
                let rhs = || -> Result<String> {
                    if let AssignTarget::Identifier(name) = assign.lhs()
                        && matches!(assign.op(), AssignOp::Assign | AssignOp::BoolAnd | AssignOp::BoolOr | AssignOp::Coalesce)
                    {
                        if let Expression::ClassExpression(class) = unwrap_parens_expr(assign.rhs())
                            && class.name_scope().is_none()
                        {
                            return self.compile_class(
                                None, Some(self.text(name.sym())), class.super_ref(), class.constructor(),
                                class.elements(), locals,
                            );
                        }
                        if is_anonymous_function_def(assign.rhs()) {
                            let value = self.expression(assign.rhs(), locals)?;
                            return Ok(format!("({value}).with_function_name({})", self.text(name.sym())));
                        }
                    }
                    self.expression(assign.rhs(), locals)
                };
                if let AssignTarget::Identifier(name) = assign.lhs()
                    && let Some(lookup) = self.with_lookup(name.sym())
                {
                    let sym = name.sym();
                    let rhs = rhs()?;
                    let operation = match assign.op() {
                        AssignOp::Assign => self.with_write(sym, locals, &rhs),
                        op => {
                            let fallback = self.with_read(*name, locals);
                            let read = format!("if let Some(__target) = __object {{
                                runtime::get(__target, &__key)?
                            }} else {{ {fallback} }}");
                            let binary = compound_to_binary(op).ok_or_else(unsupported)?;
                            let result = if matches!(binary, BinaryOp::Logical(_)) {
                                let write = self.with_write(sym, locals, &rhs);
                                binary_code(binary, "__old", &write).ok_or_else(unsupported)?
                            } else {
                                let value = binary_code(binary, "__old", &rhs).ok_or_else(unsupported)?;
                                self.with_write(sym, locals, &value)
                            };
                            format!("let __old = {read}; {result}")
                        }
                    };
                    return Ok(format!("{{ {lookup} {operation} }}"));
                }
                if assign.op() == AssignOp::Assign {
                    match assign.lhs() {
                        AssignTarget::Identifier(name)
                            if self.can_assign_binding(locals, name.sym()) =>
                        {
                            let sym = name.sym();
                            let name = sym.get();
                            if self.shared_bindings {
                                let rhs = rhs()?;
                                let mutable = locals[&sym];
                                return Ok(format!("v{name}.set({rhs}, {mutable})?"));
                            }
                            let fact = self.facts.binding(sym);
                            if fact == Fact::Int {
                                let rhs = self.int_expression(assign.rhs(), locals)?;
                                format!(
                                    "{{ let value = {rhs}; v{name} = value; Value::Number(value as f64) }}"
                                )
                            } else if fact == Fact::Number {
                                let rhs = self.number_expression(assign.rhs(), locals)?;
                                format!(
                                    "{{ let value = {rhs}; v{name} = value; Value::Number(value) }}"
                                )
                            } else if fact == Fact::NumberOrUndefined {
                                let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                                format!(
                                    "{{ let value = {rhs}; v{name} = value; value.map_or(Value::Undefined, Value::Number) }}"
                                )
                            } else if fact == Fact::Boolean {
                                let rhs = self.boolean_expression(assign.rhs(), locals)?;
                                format!(
                                    "{{ let value = {rhs}; v{name} = value; Value::Bool(value) }}"
                                )
                            } else if fact.is_array() {
                                let rhs = self.array_expression(assign.rhs(), locals)?;
                                format!(
                                    "{{ let value = {rhs}; v{name} = value.clone(); Value::Array(value) }}"
                                )
                            } else {
                                let value = rhs()?;
                                format!(
                                    "{{ let value = {value}; v{name} = value.clone(); value }}"
                                )
                            }
                        }
                        AssignTarget::Identifier(name) if !locals.contains_key(&name.sym())
                            && self.can_resolve_global_property(name.sym()) =>
                        {
                            let key = self.text(name.sym());
                            let value = rhs()?;
                            format!("runtime::write_global({key}, {value}, {})?", self.strict)
                        }
                        AssignTarget::Access(PropertyAccess::Private(priv_acc)) => {
                            let id = self.private_ids.get(&priv_acc.field().description())
                                .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                            let target = self.expression(priv_acc.target(), locals)?;
                            let value = rhs()?;
                            format!("runtime::set_private_field(&({target}), private_id{id}, {value})?")
                        }
                        AssignTarget::Access(PropertyAccess::Super(super_acc)) => {
                            let home = self.home_object.ok_or_else(|| at(expr, "super property write outside method"))?;
                            let key = match super_acc.field() {
                                PropertyAccessField::Const(name) => self.text(name.sym()),
                                PropertyAccessField::Expr(e) => self.expression(e, locals)?,
                            };
                            let value = rhs()?;
                            format!("runtime::super_set(&{home}, &({key}), {value}, &({}), {})?", self.receiver, self.strict)
                        }
                        AssignTarget::Access(property) => {
                            if let PropertyAccess::Simple(prop) = property
                                && let PropertyAccessField::Expr(key) = prop.field()
                                && let Some((sym, mode)) = self.vec_mode(prop.target())
                                && matches!(mode, VecMode::MutRef | VecMode::U8MutRef | VecMode::I32MutRef)
                            {
                                let mut_code = if self.unboxed_vec_params.contains_key(&sym) {
                                    format!("v{}", sym.get())
                                } else {
                                    format!("&mut v{}", sym.get())
                                };
                                if matches!(mode, VecMode::U8MutRef | VecMode::I32MutRef) {
                                    let elem_ty = if mode == VecMode::U8MutRef { "u8" } else { "i32" };
                                    let idx = self.number_expression(key, locals)?;
                                    let rhs = if self.facts.expression(assign.rhs()) == Fact::Int {
                                        format!("({}) as {elem_ty}", self.int_expression(assign.rhs(), locals)?)
                                    } else {
                                        format!(
                                            "runtime::to_i32({}) as {elem_ty}",
                                            self.number_expression(assign.rhs(), locals)?
                                        )
                                    };
                                    return Ok(format!(
                                        "{{ let _idx = {idx}; let _val = {rhs}; Value::Number(f64::from(runtime::vec_elem_set({mut_code}, _idx, _val)?)) }}"
                                    ));
                                }
                                let idx = self.number_expression(key, locals)?;
                                let rhs = self.number_expression(assign.rhs(), locals)?;
                                return Ok(format!(
                                    "{{ let _idx = {idx}; let _val = {rhs}; Value::Number(runtime::vec_set({mut_code}, _idx, _val)?) }}"
                                ));
                            }
                            let value = rhs()?;
                            if let Some((receiver, index)) =
                                self.numeric_array_access(property, locals)?
                            {
                                return Ok(format!("({receiver}).set_numeric({index}, {value}, {})?", self.strict));
                            }
                            let (target, key) = self.property_ref(property, locals)?;
                            format!("runtime::set_property({target}, {key}, {value}, {})?", self.strict)
                        }
                        AssignTarget::Pattern(pattern) => {
                            let rhs = rhs()?;
                            let mut code = format!("{{ let rhs_val = {rhs};\n");
                            self.emit_bind_pattern(pattern, "rhs_val.clone()", locals, BindMode::AssignExpr, &mut code)?;
                            code.push_str("rhs_val }");
                            code
                        }
                        _ => {
                            return Err(at(
                                expr,
                                "assignment requires a mutable binding or a supported property",
                            ));
                        }
                    }
                } else {
                    let bin_op = compound_to_binary(assign.op()).ok_or_else(unsupported)?;
                    match assign.lhs() {
                        AssignTarget::Identifier(name)
                            if self.can_assign_binding(locals, name.sym()) =>
                        {
                            let sym = name.sym();
                            let id = sym.get();
                            if matches!(bin_op, BinaryOp::Logical(_)) {
                                let read = self.with_read(*name, locals);
                                let write = if self.shared_bindings {
                                    format!("v{id}.set({}, {})?", rhs()?, locals[&sym])
                                } else {
                                    let fact = self.facts.binding(sym);
                                    if matches!(fact, Fact::Int | Fact::Number | Fact::NumberOrUndefined | Fact::Boolean)
                                        || fact.is_array()
                                    {
                                        return Err(at(expr, "logical assignment requires a dynamic binding"));
                                    }
                                    format!("{{ let _value = {}; v{id} = _value.clone(); _value }}", rhs()?)
                                };
                                return binary_code(bin_op, &read, &write).ok_or_else(unsupported);
                            }
                            if self.shared_bindings {
                                let rhs = rhs()?;
                                let value = binary_code(bin_op, &format!("v{id}.get()?"), &rhs)
                                    .ok_or_else(unsupported)?;
                                let mutable = locals[&sym];
                                return Ok(format!("v{id}.set({value}, {mutable})?"));
                            }
                            if self.facts.binding(sym).is_numeric_or_undef()
                                && !self.facts.expression(assign.rhs()).is_numeric_or_undef()
                            {
                                return Err(at(expr, "compound assignment requires a dynamic binding"));
                            }
                            if self.facts.binding(sym) == Fact::Int {
                                if let Some(int_expr) = int_compound_code(
                                    bin_op,
                                    &format!("v{id}"),
                                    &self.int_expression(assign.rhs(), locals)?,
                                ) {
                                    return Ok(format!(
                                        "{{ let value = {int_expr}; v{id} = value; Value::Number(value as f64) }}"
                                    ));
                                }
                            }
                            if self.facts.binding(sym) == Fact::Number {
                                let rhs = self.number_expression(assign.rhs(), locals)?;
                                let op_expr = numeric_compound_code(
                                    bin_op,
                                    &format!("v{id}"),
                                    &rhs,
                                )
                                .ok_or_else(unsupported)?;
                                format!("{{ let value = {op_expr}; v{id} = value; Value::Number(value) }}")
                            } else if self.facts.binding(sym) == Fact::NumberOrUndefined {
                                let rhs = self.number_expression(assign.rhs(), locals)?;
                                let op_expr = numeric_compound_code(
                                    bin_op,
                                    &format!("v{id}.unwrap_or(f64::NAN)"),
                                    &rhs,
                                )
                                .ok_or_else(unsupported)?;
                                format!("{{ let value = {op_expr}; v{id} = Some(value); Value::Number(value) }}")
                            } else if self.specialize
                                && assign.op() == AssignOp::Add
                                && self.facts.binding(sym) == Fact::String
                            {
                                let parts = self
                                    .string_concat_parts_min(assign.rhs(), 2)
                                    .unwrap_or_else(|| vec![assign.rhs()]);
                                let rendered = parts
                                    .into_iter()
                                    .map(|part| self.expression(part, locals))
                                    .collect::<Result<Vec<_>>>()?;
                                format!(
                                    "{{ runtime::text_append_parts(&mut v{id}, &[{}])?; v{id}.clone() }}",
                                    rendered.join(", ")
                                )
                            } else {
                                let rhs = rhs()?;
                                let op_expr = binary_code(bin_op, &format!("v{id}.clone()"), &rhs)
                                    .ok_or_else(unsupported)?;
                                format!("{{ let value = {op_expr}; v{id} = value.clone(); value }}")
                            }
                        }
                        AssignTarget::Identifier(name) if !locals.contains_key(&name.sym())
                            && self.can_resolve_global_property(name.sym()) =>
                        {
                            let key = self.text(name.sym());
                            let read = "runtime::read_global(_key.clone(), false)?";
                            let write = format!("runtime::write_global(_key, _value, {})?", self.strict);
                            let operation = compound_assignment_code(bin_op, read, &rhs()?, &write)
                                .ok_or_else(unsupported)?;
                            format!("{{ let _key = {key}; {operation} }}")
                        }
                        AssignTarget::Access(property) => {
                            if !matches!(bin_op, BinaryOp::Logical(_))
                                && let PropertyAccess::Simple(prop) = property
                                && let PropertyAccessField::Expr(key) = prop.field()
                                && let Some((sym, mode)) = self.vec_mode(prop.target())
                                && matches!(mode, VecMode::MutRef | VecMode::I32MutRef)
                                && self.facts.expression(key).is_numeric_or_undef()
                                && self.facts.expression(assign.rhs()).is_numeric_or_undef()
                            {
                                let id = sym.get();
                                let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                                    format!("v{id}")
                                } else {
                                    format!("&mut v{id}")
                                };
                                if let BinaryOp::Bitwise(bit_op) = bin_op
                                    && let Some(op_code) = match bit_op {
                                        boa_ast::expression::operator::binary::BitwiseOp::Or => {
                                            Some(0u8)
                                        }
                                        boa_ast::expression::operator::binary::BitwiseOp::Xor => {
                                            Some(1u8)
                                        }
                                        boa_ast::expression::operator::binary::BitwiseOp::And => {
                                            Some(2u8)
                                        }
                                        _ => None,
                                    }
                                {
                                    let rhs_i32 = if self.facts.expression(assign.rhs()) == Fact::Int
                                    {
                                        format!("({}) as i32", self.int_expression(assign.rhs(), locals)?)
                                    } else {
                                        format!(
                                            "runtime::to_i32({})",
                                            self.number_expression(assign.rhs(), locals)?
                                        )
                                    };
                                    if mode == VecMode::I32MutRef {
                                        if self.facts.expression(key) == Fact::Int {
                                            let idx = self.int_expression(key, locals)?;
                                            return Ok(format!(
                                                "Value::Number(f64::from(runtime::vec_i32_bit_op_int({ref_code}, {idx}, {rhs_i32}, {op_code})?))"
                                            ));
                                        }
                                        let idx = self.number_expression(key, locals)?;
                                        return Ok(format!(
                                            "Value::Number(f64::from(runtime::vec_i32_bit_op({ref_code}, {idx}, {rhs_i32}, {op_code})?))"
                                        ));
                                    }
                                    if self.facts.expression(key) == Fact::Int {
                                        let idx = self.int_expression(key, locals)?;
                                        return Ok(format!(
                                            "Value::Number(runtime::vec_bit_op_int({ref_code}, {idx}, {rhs_i32}, {op_code})?)"
                                        ));
                                    }
                                    let idx = self.number_expression(key, locals)?;
                                    return Ok(format!(
                                        "Value::Number(runtime::vec_bit_op({ref_code}, {idx}, {rhs_i32}, {op_code})?)"
                                    ));
                                }
                                let idx = self.number_expression(key, locals)?;
                                let rhs = self.number_expression(assign.rhs(), locals)?;
                                let op_expr =
                                    numeric_compound_code(bin_op, "_cur", &rhs)
                                        .ok_or_else(unsupported)?;
                                return Ok(format!(
                                    "{{ let _idx = {idx}; let _cur = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); let _nv = {op_expr}; Value::Number(runtime::vec_set({ref_code}, _idx, _nv)?) }}"
                                ));
                            }
                            if !matches!(bin_op, BinaryOp::Logical(_))
                                && let PropertyAccess::Simple(prop) = property
                                && self.vec_mode(prop.target()).is_none()
                                && self.facts.expression(prop.target()).is_number_array()
                                && self.facts.expression(assign.rhs()).is_number()
                                && let PropertyAccessField::Expr(key) = prop.field()
                                && self.facts.expression(key).is_numeric_or_undef()
                            {
                                let idx = self.number_expression(key, locals)?;
                                let rhs = self.number_expression(assign.rhs(), locals)?;
                                let op_expr =
                                    numeric_compound_code(bin_op, "_cur", &rhs)
                                        .ok_or_else(unsupported)?;
                                let receiver = self.array_ref_expression(prop.target(), locals)?;
                                return Ok(format!(
                                    "{{ let _receiver = ({receiver}).clone(); let _idx = {idx}; let _cur = _receiver.get_number(_idx)?.unwrap_or(f64::NAN); let _nv = {op_expr}; Value::Number(_receiver.set_number(_idx, _nv, {})?) }}", self.strict
                                ));
                            }
                            let (setup, read, write) = self.property_assignment_reference(property, locals)?;
                            let operation = compound_assignment_code(bin_op, &read, &rhs()?, &write)
                                .ok_or_else(unsupported)?;
                            format!("{{ {setup} {operation} }}")
                        }
                        _ => {
                            return Err(at(
                                expr,
                                "compound assignment requires a mutable binding or property",
                            ));
                        }
                    }
                }
            }
            Expression::Update(update) => {
                use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
                let delta = match update.op() {
                    UpdateOp::IncrementPre | UpdateOp::IncrementPost => "1.0",
                    UpdateOp::DecrementPre | UpdateOp::DecrementPost => "-1.0",
                };
                let is_post = matches!(
                    update.op(),
                    UpdateOp::IncrementPost | UpdateOp::DecrementPost
                );
                let result = if is_post { "_old" } else { "_new" };
                match update.target() {
                    UpdateTarget::Identifier(name) if !self.with_objects(name.sym()).is_empty() => {
                        let sym = name.sym();
                        let lookup = self.with_lookup(sym).unwrap();
                        let fallback = self.with_read(*name, locals);
                        let write = self.with_write(sym, locals, "__new.clone()");
                        let result = if is_post { "__old" } else { "__new" };
                        format!("{{ {lookup}
                            let __value = if let Some(__target) = __object {{
                                runtime::get(__target, &__key)?
                            }} else {{ {fallback} }};
                            let (__old, __new) = runtime::update_values(__value, {delta})?;
                            let _ = {write};
                            {result}
                        }}")
                    }
                    UpdateTarget::Identifier(name) if self.can_assign_binding(locals, name.sym()) => {
                        let sym = name.sym();
                        let id = sym.get();
                        if self.shared_bindings {
                            let mutable = locals[&sym];
                            return Ok(format!(
                                "{{ let (_old, _new) = runtime::update_values(v{id}.get()?, {delta})?; v{id}.set(_new.clone(), {mutable})?; {result} }}"
                            ));
                        }
                        if self.facts.binding(sym) == Fact::Int {
                            if is_post {
                                format!(
                                    "{{ let _old = v{id}; v{id} = _old.wrapping_add({delta} as i64); Value::Number(_old as f64) }}"
                                )
                            } else {
                                format!(
                                    "{{ v{id} = v{id}.wrapping_add({delta} as i64); Value::Number(v{id} as f64) }}"
                                )
                            }
                        } else if self.facts.binding(sym) == Fact::Number {
                            if is_post {
                                format!(
                                    "{{ let _old = v{id}; v{id} = _old + {delta}; Value::Number(_old) }}"
                                )
                            } else {
                                format!("{{ v{id} = v{id} + {delta}; Value::Number(v{id}) }}")
                            }
                        } else if self.facts.binding(sym) == Fact::NumberOrUndefined {
                            if is_post {
                                format!(
                                    "{{ let _old = v{id}.unwrap_or(f64::NAN); v{id} = Some(_old + {delta}); Value::Number(_old) }}"
                                )
                            } else {
                                format!(
                                    "{{ let _new = v{id}.unwrap_or(f64::NAN) + {delta}; v{id} = Some(_new); Value::Number(_new) }}"
                                )
                            }
                        } else {
                            format!(
                                "{{ let (_old, _new) = runtime::update_values(v{id}.clone(), {delta})?; v{id} = _new.clone(); {result} }}"
                            )
                        }
                    }
                    UpdateTarget::Identifier(name) if !locals.contains_key(&name.sym())
                        && self.can_resolve_global_property(name.sym()) =>
                    {
                        let key = self.text(name.sym());
                        format!("{{ let _key = {key}; let (_old, _new) = runtime::update_values(runtime::read_global(_key.clone(), false)?, {delta})?; runtime::write_global(_key, _new.clone(), {})?; {result} }}", self.strict)
                    }
                    UpdateTarget::PropertyAccess(property) => {
                        if let PropertyAccess::Simple(prop) = property
                            && let PropertyAccessField::Expr(key) = prop.field()
                            && let Some((sym, VecMode::MutRef)) = self.vec_mode(prop.target())
                            && self.facts.expression(key).is_numeric_or_undef()
                        {
                            let idx = self.number_expression(key, locals)?;
                            let id = sym.get();
                            let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                                format!("v{id}")
                            } else {
                                format!("&mut v{id}")
                            };
                            return Ok(if is_post {
                                format!(
                                    "{{ let _idx = {idx}; let _old = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set({ref_code}, _idx, _old + {delta})?; Value::Number(_old) }}"
                                )
                            } else {
                                format!(
                                    "{{ let _idx = {idx}; let _new = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; Value::Number(runtime::vec_set({ref_code}, _idx, _new)?) }}"
                                )
                            });
                        }
                        let (setup, read, write) = self.property_assignment_reference(property, locals)?;
                        format!("{{ {setup} let (_old, _new) = runtime::update_values({read}, {delta})?; let _value = _new.clone(); {write}; {result} }}")
                    }
                    _ => return Err(at(expr, "update requires a mutable identifier or property")),
                }
            }
            Expression::Conditional(cond) => {
                let c = if self.specialize && self.facts.expression(cond.condition()) == Fact::Boolean {
                    self.boolean_expression(cond.condition(), locals)?
                } else {
                    format!("({}).truthy()", self.expression(cond.condition(), locals)?)
                };
                let t = self.expression(cond.if_true(), locals)?;
                let f = self.expression(cond.if_false(), locals)?;
                format!("(if {c} {{ {t} }} else {{ {f} }})")
            }
            Expression::Unary(unary) => {
                if matches!(unary.op(), UnaryOp::Delete | UnaryOp::TypeOf)
                    && let Expression::Identifier(name) = unwrap_parens_expr(unary.target())
                    && let Some(lookup) = self.with_lookup(name.sym())
                {
                    let (property, fallback) = if unary.op() == UnaryOp::Delete {
                        let fallback = if locals.contains_key(&name.sym()) || matches!(
                            self.name(name.sym()), Some("undefined" | "NaN" | "Infinity")
                        ) {
                            "Value::Bool(false)"
                        } else {
                            "runtime::delete_property(runtime::global_this(), __key, false)?"
                        };
                        ("runtime::delete_property(__target.clone(), __key, false)?", fallback.into())
                    } else {
                        let fallback = if locals.contains_key(&name.sym()) {
                            format!("v{}.type_of()?", name.sym().get())
                        } else if self.can_resolve_global_property(name.sym()) {
                            "runtime::read_global(__key, true)?.type_of()".into()
                        } else {
                            match self.expression_inner(&Expression::Identifier(*name), locals) {
                                Ok(read) => format!("({read}).type_of()"),
                                Err(_) => "Value::Undefined.type_of()".into(),
                            }
                        };
                        ("runtime::get(__target, &__key)?.type_of()", fallback)
                    };
                    return Ok(format!("{{ {lookup} if let Some(__target) = __object {{
                        {property}
                    }} else {{ {fallback} }} }}"));
                }
                if unary.op() == UnaryOp::Delete {
                    return match unwrap_parens_expr(unary.target()) {
                        Expression::PropertyAccess(PropertyAccess::Super(_)) => {
                            Ok("return Err(runtime::JsError::Thrown(Value::error(\"ReferenceError\", \"Unsupported reference to 'super'\")))".into())
                        }
                        Expression::PropertyAccess(property) => {
                            let (target, key) = self.property(property, locals)?;
                            Ok(format!("runtime::delete_property({target}, {key}, {})?", self.strict))
                        }
                        Expression::Identifier(name) if locals.contains_key(&name.sym())
                            || self.functions.contains_key(&name.sym()) =>
                        {
                            Ok("Value::Bool(false)".into())
                        }
                        Expression::Identifier(name) if matches!(self.name(name.sym()),
                            Some("undefined" | "NaN" | "Infinity")) =>
                        {
                            Ok("Value::Bool(false)".into())
                        }
                        Expression::Identifier(name) if self.can_resolve_global_property(name.sym()) && !self.strict =>
                            Ok(format!("runtime::delete_property(runtime::global_this(), {}, false)?", self.text(name.sym()))),
                        Expression::Identifier(_) | Expression::Optional(_) =>
                            Err(at(expr, "delete of this reference is outside the native subset")),
                        _ => {
                            let target = self.expression(unary.target(), locals)?;
                            Ok(format!("{{ let _ = {target}; Value::Bool(true) }}"))
                        }
                    };
                }
                if self.shared_bindings && unary.op() == UnaryOp::TypeOf
                    && let Expression::Identifier(name) = unwrap_parens_expr(unary.target())
                {
                    if locals.contains_key(&name.sym()) {
                        return Ok(format!("v{}.type_of()?", name.sym().get()));
                    }
                    if self.can_resolve_global_property(name.sym()) {
                        return Ok(format!("runtime::read_global({}, true)?.type_of()", self.text(name.sym())));
                    }
                    if self.shared_bindings && !self.reserved(name.sym()) && self.error_name(name.sym()).is_none()
                        && !matches!(self.name(name.sym()), Some("eval" | "globalThis" | "Function" | "Boolean" | "String" | "BigInt" | "Symbol" | "Reflect"))
                    {
                        return Ok("Value::static_text(&[117, 110, 100, 101, 102, 105, 110, 101, 100])".into());
                    }
                }
                let target = self.expression(unary.target(), locals)?;
                match unary.op() {
                    UnaryOp::Plus => format!("Value::Number(({target}).number()?)"),
                    UnaryOp::Minus => format!("runtime::unary_neg({target})?"),
                    UnaryOp::Tilde => format!("runtime::unary_bitnot({target})?"),
                    UnaryOp::Not => format!("Value::Bool(!({target}).truthy())"),
                    UnaryOp::TypeOf => format!("({target}).type_of()"),
                    UnaryOp::Void => format!("{{ let _ = {target}; Value::Undefined }}"),
                    _ => return Err(unsupported()),
                }
            }
            Expression::Binary(binary) => {
                if self.specialize
                    && binary.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
                    && let Some(parts) = self.string_concat_parts(expr)
                {
                    let rendered = parts
                        .into_iter()
                        .map(|part| self.expression(part, locals))
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(format!("runtime::concat_text(&[{}])?", rendered.join(", ")));
                }
                if self.specialize
                    && self.facts.expression(binary.lhs()).is_number()
                    && self.facts.expression(binary.rhs()).is_number()
                {
                    let operator = match binary.op() {
                        BinaryOp::Arithmetic(operation) => {
                            arithmetic(operation).map(|op| (op, "Number"))
                        }
                        BinaryOp::Relational(operation) => {
                            numeric_comparison(operation).map(|op| (op, "Bool"))
                        }
                        _ => None,
                    };
                    if let Some((operator, result)) = operator {
                        let left = self.number_expression(binary.lhs(), locals)?;
                        let right = self.number_expression(binary.rhs(), locals)?;
                        return Ok(format!("Value::{result}({left} {operator} {right})"));
                    }
                }
                let left = self.expression(binary.lhs(), locals)?;
                let right = self.expression(binary.rhs(), locals)?;
                if matches!(binary.op(), BinaryOp::Comma) {
                    return Ok(format!("{{ let _ = {left}; {right} }}"));
                }
                binary_code(binary.op(), &left, &right).ok_or_else(unsupported)?
            }
            Expression::Call(call) => {
                if let Some((generated, ret_fact)) = self.named_call(call, locals)? {
                    return Ok(match ret_fact {
                        Fact::Int => format!("Value::Number(({generated}) as f64)"),
                        Fact::Number => format!("Value::Number({generated})"),
                        Fact::NumberOrUndefined => {
                            format!("({generated}).map_or(Value::Undefined, Value::Number)")
                        }
                        Fact::Boolean => format!("Value::Bool({generated})"),
                        _ => generated,
                    });
                }
                if self.specialize
                    && let Expression::PropertyAccess(PropertyAccess::Simple(property)) =
                        call.function()
                    && let PropertyAccessField::Const(name) = property.field()
                    && self.facts.expression(property.target()) == Fact::String
                {
                    if Some(name.sym()) == self.intrinsics.trim && call.args().is_empty() {
                        let receiver = self.value_ref_expression(property.target(), locals)?;
                        return Ok(format!("runtime::str_trim({receiver})?"));
                    }
                    if Some(name.sym()) == self.intrinsics.char_code_at
                        && let [arg] = call.args()
                        && self.facts.expression(arg) == Fact::Int
                    {
                        let receiver = self.value_ref_expression(property.target(), locals)?;
                        let idx = self.int_expression(arg, locals)?;
                        return Ok(format!(
                            "Value::Number(runtime::str_char_code_at({receiver}, {idx})?)"
                        ));
                    }
                }
                let has_spread = call.args().iter().any(|arg| matches!(arg, Expression::Spread(_)));
                if !self.allow_ferric_vm
                    && let Expression::Identifier(name) = unwrap_parens_expr(call.function())
                    && !locals.contains_key(&name.sym())
                    && !self.functions.contains_key(&name.sym())
                    && self.with_objects(name.sym()).is_empty()
                    && self.name(name.sym()) == Some("Function")
                {
                    return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
                }
                if let Expression::Identifier(name) = unwrap_parens_expr(call.function())
                    && !locals.contains_key(&name.sym())
                    && self.name(name.sym()) == Some("eval")
                {
                    if !self.allow_ferric_vm {
                        return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
                    }
                    if !has_spread {
                        self.uses_ferric_vm.set(true);
                        self.vm_needs_parser.set(true);
                        let args = call.args().iter()
                            .map(|arg| self.expression(arg, locals))
                            .collect::<Result<Vec<_>>>()?;
                        let mut env_pairs = Vec::new();
                        for sym in locals.keys() {
                            if let Some(ident) = self.name(*sym) {
                                env_pairs.push(format!("({ident:?}, v{}.clone())", sym.get()));
                            }
                        }
                        return Ok(format!(
                            "ferric_vm::direct_eval(&[{}], &[{}], {}, {})?",
                            args.join(", "),
                            env_pairs.join(", "),
                            self.strict,
                            self.receiver,
                        ));
                    }
                }
                if let Expression::Optional(chain) = unwrap_parens_expr(call.function()) {
                    let reference = self.optional_chain(chain, locals)?;
                    let args = self.build_spread_args(call.args(), locals)?;
                    return Ok(format!("{{ let (callee, _call_recv) = {reference}; let call_args = {args}; callee.call_with_receiver(_call_recv, &call_args)? }}"));
                }
                if has_spread {
                    let args_vec = self.build_spread_args(call.args(), locals)?;
                    return Ok(match unwrap_parens_expr(call.function()) {
                        Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
                            let receiver = self.expression(property.target(), locals)?;
                            let key = match property.field() {
                                PropertyAccessField::Const(name) => self.text(name.sym()),
                                PropertyAccessField::Expr(expr) => self.expression(expr, locals)?,
                            };
                            format!(
                                "{{ let _call_recv = {receiver}; let callee = runtime::get(&_call_recv, &({key}))?; let spread_args = {args_vec}; callee.call_with_receiver(_call_recv, &spread_args)? }}"
                            )
                        }
                        Expression::PropertyAccess(PropertyAccess::Private(access)) => {
                            let id = self.private_ids.get(&access.field().description())
                                .ok_or_else(|| at(expr, "undeclared private field"))?;
                            let receiver = self.expression(access.target(), locals)?;
                            format!("{{ let _priv_recv = {receiver}; let _priv_callee = runtime::get_private_field(&_priv_recv, private_id{id})?; let spread_args = {args_vec}; _priv_callee.call_with_receiver(_priv_recv, &spread_args)? }}")
                        }
                        Expression::PropertyAccess(PropertyAccess::Super(access)) => {
                            let home = self.home_object.ok_or_else(|| at(expr, "super method call outside method"))?;
                            let key = match access.field() {
                                PropertyAccessField::Const(name) => self.text(name.sym()),
                                PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                            };
                            format!("{{ let _super_recv = {}; let callee = runtime::super_get(&{home}, &({key}), &_super_recv)?; let spread_args = {args_vec}; callee.call_with_receiver(_super_recv, &spread_args)? }}", self.receiver)
                        }
                        function => {
                            let target = if let Expression::Identifier(name) = function
                                && !self.with_objects(name.sym()).is_empty()
                            {
                                self.with_read(*name, locals)
                            } else {
                                self.expression(function, locals)?
                            };
                            format!("{{ let callee = {target}; let spread_args = {args_vec}; callee.call(&spread_args)? }}")
                        }
                    });
                }
                let args = call
                    .args()
                    .iter()
                    .map(|arg| self.expression(arg, locals))
                    .collect::<Result<Vec<_>>>()?;
                match unwrap_parens_expr(call.function()) {
                    Expression::Identifier(name) if locals.contains_key(&name.sym()) => {
                        let callee = self.expression_inner(&Expression::Identifier(*name), locals)?;
                        format!("({callee}).call(&[{}])?", args.join(", "))
                    }
                    Expression::Identifier(name)
                        if !locals.contains_key(&name.sym()) && self.error_name(name.sym()).is_some() =>
                    {
                        let name = self.error_name(name.sym()).unwrap();
                        format!("runtime::error_constructor({name:?}).call(&[{}])?", args.join(", "))
                    }
                    Expression::Identifier(name)
                        if self.allow_ferric_vm
                            && !locals.contains_key(&name.sym())
                            && self.name(name.sym()).and_then(dynamic_function_kind).is_some() =>
                    {
                        let kind = self.name(name.sym()).and_then(dynamic_function_kind).unwrap();
                        self.uses_ferric_vm.set(true);
                        self.vm_needs_parser.set(true);
                        format!(
                            "ferric_vm::dynamic_function({kind}, &[{}])?",
                            args.join(", "),
                        )
                    }
                    Expression::Identifier(name) if !locals.contains_key(&name.sym()) && !self.functions.contains_key(&name.sym()) => {
                        match (self.name(name.sym()), args.as_slice()) {
                            (Some("readText"), []) => "runtime::read_text()?".into(),
                            (Some("print"), [value]) if self.test_host => format!("runtime::log({value})?"),
                            (Some("Number"), _) => format!("runtime::number_function().call(&[{}])?", args.join(", ")),
                            (Some("Boolean"), _) => format!("runtime::boolean_function().call(&[{}])?", args.join(", ")),
                            (Some("Object"), _) => format!("runtime::object_function().call(&[{}])?", args.join(", ")),
                            (Some("BigInt"), _) => format!("runtime::bigint_function().call(&[{}])?", args.join(", ")),
                            (Some("Symbol"), _) => format!("runtime::symbol_function().call(&[{}])?", args.join(", ")),
                            (Some("Promise"), _) => format!("runtime::promise::promise_function().call(&[{}])?", args.join(", ")),
                            (Some("DisposableStack" | "AsyncDisposableStack"), _) => {
                                format!("({}).call(&[{}])?", self.expression(call.function(), locals)?, args.join(", "))
                            }
                            (Some("String"), _) => format!("runtime::string_function().call(&[{}])?", args.join(", ")),
                            (Some("parseInt" | "parseFloat" | "isNaN" | "isFinite"
                                | "decodeURI" | "decodeURIComponent" | "encodeURI" | "encodeURIComponent"), _) => {
                                format!("runtime::read_global({}, false)?.call(&[{}])?", self.text(name.sym()), args.join(", "))
                            }
                            (Some("Array"), _) => {
                                format!("runtime::array_new(vec![{}])?", args.join(", "))
                            }
                            _ => {
                                let callee = self.expression_inner(&Expression::Identifier(*name), locals)?;
                                format!("({callee}).call(&[{}])?", args.join(", "))
                            }
                        }
                    }
                    Expression::PropertyAccess(PropertyAccess::Super(super_acc)) => {
                        let home = self.home_object.ok_or_else(|| at(expr, "super method call outside method"))?;
                        let key = match super_acc.field() {
                            PropertyAccessField::Const(name) => self.text(name.sym()),
                            PropertyAccessField::Expr(e) => self.expression(e, locals)?,
                        };
                        format!(
                            "{{ let _super_recv = {}; let _super_callee = runtime::super_get(&{home}, &({key}), &_super_recv)?; let _super_args = [{}]; _super_callee.call_with_receiver(_super_recv, &_super_args)? }}",
                            self.receiver,
                            args.join(", "),
                        )
                    }
                    Expression::PropertyAccess(PropertyAccess::Private(priv_acc)) => {
                        let id = self.private_ids.get(&priv_acc.field().description())
                            .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                        let receiver = self.expression(priv_acc.target(), locals)?;
                        format!(
                            "{{ let _priv_recv = {receiver}; let _priv_callee = runtime::get_private_field(&_priv_recv, private_id{id})?; let _priv_args = [{}]; _priv_callee.call_with_receiver(_priv_recv, &_priv_args)? }}",
                            args.join(", "),
                        )
                    }
                    Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
                        let PropertyAccessField::Const(name) = property.field() else {
                            if self.shared_bindings {
                                let PropertyAccessField::Expr(key) = property.field() else {
                                    unreachable!();
                                };
                                let receiver = self.expression(property.target(), locals)?;
                                let key = self.expression(key, locals)?;
                                return Ok(format!(
                                    "{{ let _call_recv = {receiver}; let _call_callee = runtime::get(&_call_recv, &({key}))?; let _call_args = [{}]; _call_callee.call_with_receiver(_call_recv, &_call_args)? }}",
                                    args.join(", "),
                                ));
                            }
                            return Err(unsupported());
                        };
                        let method = self.name(name.sym()).ok_or_else(unsupported)?;
                        let receiver_id = match property.target() {
                            Expression::Identifier(id) => Some(id.sym()),
                            _ => None,
                        };
                        let target_name = receiver_id.and_then(|id| self.name(id));
                        let shortcut = match (target_name, method, args.as_slice()) {
                            (Some("console"), "log", [value]) => Some(format!("runtime::log({value})?")),
                            (Some("performance"), "now", []) => Some("runtime::monotonic_millis()".into()),
                            (Some("Math"), _, _) if receiver_id.is_some_and(|id| !locals.contains_key(&id)) => {
                                math_call(method, &args)
                            }
                            _ => None,
                        };
                        if let Some(fallback) = shortcut {
                            if let Some(lookup) = receiver_id.and_then(|id| self.with_lookup(id)) {
                                let key = self.text(name.sym());
                                format!("{{ {lookup} if let Some(__target) = __object {{
                                    let _call_recv = runtime::get(__target, &__key)?;
                                    let _call_callee = runtime::get(&_call_recv, &({key}))?;
                                    let _call_args = [{}];
                                    _call_callee.call_with_receiver(_call_recv, &_call_args)?
                                }} else {{ {fallback} }} }}", args.join(", "))
                            } else {
                                fallback
                            }
                        } else if matches!(target_name, Some(
                            "Object" | "Number" | "String" | "Array" | "BigInt" | "JSON" | "Symbol" | "Reflect" | "Proxy" | "Math"
                            | "Map" | "Set" | "WeakMap" | "WeakSet" | "WeakRef" | "FinalizationRegistry" | "RegExp" | "Date" | "Atomics" | "Temporal" | "Iterator" | "DisposableStack" | "AsyncDisposableStack"
                            | "ArrayBuffer" | "SharedArrayBuffer" | "DataView"
                            | "Int8Array" | "Uint8Array" | "Uint8ClampedArray"
                            | "Int16Array" | "Uint16Array" | "Int32Array" | "Uint32Array"
                            | "Float16Array" | "Float32Array" | "Float64Array"
                            | "BigInt64Array" | "BigUint64Array"
                        )) {
                            let receiver = self.expression(property.target(), locals)?;
                            format!(
                                "runtime::prepare_method({receiver}, {method:?})?.invoke(vec![{}])?",
                                args.join(", ")
                            )
                        } else if target_name == Some("Promise")
                            && matches!(method, "resolve" | "reject" | "all" | "race" | "allSettled" | "any" | "withResolvers" | "try")
                        {
                            let receiver = self.expression(property.target(), locals)?;
                            format!(
                                "runtime::prepare_method({receiver}, {method:?})?.invoke(vec![{}])?",
                                args.join(", ")
                            )
                        } else if self.specialize
                            && method == "fill"
                            && let [val_arg] = call.args()
                            && self.facts.expression(val_arg).is_number()
                            && let Some(len_arg) = array_ctor_single_arg(property.target(), self.intrinsics)
                        {
                            let len_code = self.number_expression(len_arg, locals)?;
                            let val_code = self.number_expression(val_arg, locals)?;
                            format!(
                                "Value::Array(runtime::ArrayHandle::filled_number({len_code}, {val_code})?)"
                            )
                        } else if method == "push"
                            && self.facts.expression(property.target()).is_array()
                            && let [arg] = call.args()
                            && (self.facts.expression(arg).is_number()
                                || (self.facts.expression(arg).is_numeric_or_undef()
                                    && matches!(
                                        self.vec_mode(property.target()),
                                        Some((_, VecMode::MutRef))
                                    )))
                        {
                            let number = self.number_expression(arg, locals)?;
                            if let Some((sym, VecMode::MutRef)) = self.vec_mode(property.target()) {
                                let id = sym.get();
                                format!("{{ v{id}.push({number}); Value::Number(v{id}.len() as f64) }}")
                            } else {
                                let receiver = self.array_ref_expression(property.target(), locals)?;
                                format!(
                                    "{{ let array = {receiver}; if let Some(callee) = array.own_push() {{ callee.call_with_receiver(Value::Array(array.clone()), &[Value::Number({number})])? }} else {{ array.push_number({number})? }} }}"
                                )
                            }
                        } else if method == "pop"
                            && args.is_empty()
                            && let Some((sym, VecMode::MutRef)) = self.vec_mode(property.target())
                        {
                            format!("v{}.pop().map_or(Value::Undefined, Value::Number)", sym.get())
                        } else if matches!(
                            method,
                            "push"
                                | "pop"
                                | "shift"
                                | "split"
                                | "trim"
                                | "charCodeAt"
                                | "charAt"
                                | "slice"
                                | "substring"
                                | "indexOf"
                                | "startsWith"
                                | "endsWith"
                                | "includes"
                                | "replaceAll"
                                | "fill"
                                | "join"
                                | "reverse"
                                | "valueOf"
                                | "propertyIsEnumerable"
                                | "toString"
                                | "toLocaleString"
                                | "then"
                                | "catch"
                        ) {
                            let receiver = self.expression(property.target(), locals)?;
                            format!(
                                "runtime::prepare_method({receiver}, {method:?})?.invoke(vec![{}])?",
                                args.join(", ")
                            )
                        } else if self.shared_bindings {
                            let receiver = self.expression(property.target(), locals)?;
                            let key = self.text(name.sym());
                            format!(
                                "{{ let _call_recv = {receiver}; let _call_callee = runtime::get(&_call_recv, &({key}))?; let _call_args = [{}]; _call_callee.call_with_receiver(_call_recv, &_call_args)? }}",
                                args.join(", "),
                            )
                        } else {
                            return Err(at(expr, "method is outside the native subset"));
                        }
                    }
                    function => {
                        let target = self.expression(function, locals)?;
                        format!("({target}).call(&[{}])?", args.join(", "))
                    }
                }
            }
            Expression::New(new_expr) => {
                let call = new_expr.call();
                if let Expression::Identifier(name) = unwrap_parens_expr(call.function())
                    && !locals.contains_key(&name.sym())
                    && self.with_objects(name.sym()).is_empty()
                    && let Some(kind) = self.name(name.sym()).and_then(dynamic_function_kind)
                {
                    if self.allow_ferric_vm {
                        self.uses_ferric_vm.set(true);
                        self.vm_needs_parser.set(true);
                        let args = call
                            .args()
                            .iter()
                            .map(|arg| self.expression(arg, locals))
                            .collect::<Result<Vec<_>>>()?;
                        return Ok(format!(
                            "ferric_vm::dynamic_function({kind}, &[{}])?",
                            args.join(", "),
                        ));
                    }
                    if self.name(name.sym()) == Some("Function") {
                        return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
                    }
                }
                if let Expression::Identifier(name) = call.function()
                    && self.with_objects(name.sym()).is_empty()
                    && self.name(name.sym()) == Some("Array")
                {
                    let args = call
                        .args()
                        .iter()
                        .map(|arg| self.expression(arg, locals))
                        .collect::<Result<Vec<_>>>()?;
                    format!("runtime::array_new(vec![{}])?", args.join(", "))
                } else if self.shared_bindings || matches!(unwrap_parens_expr(call.function()),
                    Expression::Identifier(name) if matches!(self.name(name.sym()), Some("Number" | "BigInt" | "Boolean" | "String" | "Object" | "Symbol" | "Promise")))
                {
                    let target = self.expression(call.function(), locals)?;
                    if call.args().iter().any(|arg| matches!(arg, Expression::Spread(_))) {
                        let args_vec = self.build_spread_args(call.args(), locals)?;
                        format!("{{ let spread_args = {args_vec}; ({target}).construct(&spread_args)? }}")
                    } else {
                        let args = call.args().iter().map(|arg| self.expression(arg, locals))
                            .collect::<Result<Vec<_>>>()?;
                        format!("({target}).construct(&[{}])?", args.join(", "))
                    }
                } else {
                    return Err(unsupported());
                }
            }
            _ => return Err(unsupported()),
        })
    }

    fn can_assign_binding(&self, locals: &Locals, symbol: Sym) -> bool {
        locals.get(&symbol).is_some_and(|mutable| *mutable || self.shared_bindings)
    }

    fn build_spread_args(&self, args: &[Expression], locals: &Locals) -> Result<String> {
        let mut code = String::from("{ let mut spread_args = Vec::new();");
        for arg in args {
            match arg {
                Expression::Spread(spread) => {
                    let target = self.expression(spread.target(), locals)?;
                    write!(code, "let mut iter = runtime::get_iterator(&({target}))?; while let Some(v) = iter.step()? {{ spread_args.push(v); }}").unwrap();
                }
                expr => {
                    let val = self.expression(expr, locals)?;
                    write!(code, "spread_args.push({val});").unwrap();
                }
            }
        }
        code.push_str("spread_args }");
        Ok(code)
    }

    fn property_name_expr(&self, name: &PropertyName, locals: &Locals) -> Result<String> {
        match name {
            PropertyName::Literal(ident) => Ok(self.text(ident.sym())),
            PropertyName::Computed(expr) => self.expression(expr, locals),
        }
    }

    fn emit_bind_identifier(&self, sym: Sym, val_expr: &str, locals: &Locals, mode: BindMode, out: &mut String) -> Result<()> {
        if self.shared_bindings {
            if matches!(mode, BindMode::AssignExpr | BindMode::AssignVar)
                && let Some(lookup) = self.with_lookup(sym)
            {
                let write = self.with_write(sym, locals, val_expr);
                writeln!(out, "{{ {lookup} let _ = {write}; }}").unwrap();
                return Ok(());
            }
            match mode {
                BindMode::Initialize => writeln!(out, "v{}.initialize({val_expr});", sym.get()).unwrap(),
                BindMode::AssignVar => writeln!(out, "v{}.set({val_expr}, true)?;", sym.get()).unwrap(),
                BindMode::AssignExpr => {
                    if let Some(&mutable) = locals.get(&sym) {
                        writeln!(out, "v{}.set({val_expr}, {mutable})?;", sym.get()).unwrap();
                    } else if self.can_resolve_global_property(sym) {
                        writeln!(out, "runtime::write_global({}, {val_expr}, {})?;", self.text(sym), self.strict).unwrap();
                    } else {
                        return Err("unbound identifier in destructuring assignment".into());
                    }
                }
            }
        } else {
            writeln!(out, "v{} = {val_expr};", sym.get()).unwrap();
        }
        Ok(())
    }

    fn emit_property_access_assign(&self, access: &PropertyAccess, val_expr: &str, locals: &Locals, out: &mut String) -> Result<()> {
        out.push_str("{\n");
        let assignment = self.emit_assignment_reference(access, val_expr, locals, out)?;
        writeln!(out, "{assignment}\n}}").unwrap();
        Ok(())
    }

    fn emit_assignment_reference(&self, access: &PropertyAccess, value: &str, locals: &Locals, out: &mut String) -> Result<String> {
        let property = |field: &PropertyAccessField| match field {
            PropertyAccessField::Const(name) => Ok(self.text(name.sym())),
            PropertyAccessField::Expr(expr) => self.expression(expr, locals),
        };
        Ok(match access {
            PropertyAccess::Simple(access) => {
                let target = self.expression(access.target(), locals)?;
                let key = property(access.field())?;
                writeln!(out, "let assign_target = {target}; let assign_key = {key};").unwrap();
                format!("runtime::set_property(&assign_target, &assign_key, {value}, {})?;", self.strict)
            }
            PropertyAccess::Private(access) => {
                let target = self.expression(access.target(), locals)?;
                let id = self.private_ids.get(&access.field().description()).ok_or("undeclared private field")?;
                writeln!(out, "let assign_target = {target};").unwrap();
                format!("runtime::set_private_field(&assign_target, private_id{id}, {value})?;")
            }
            PropertyAccess::Super(access) => {
                let home = self.home_object.ok_or("super property write outside method")?;
                let key = property(access.field())?;
                writeln!(out, "let assign_target = {}; let assign_key = {key};", self.receiver).unwrap();
                format!("runtime::super_set(&{home}, &assign_key, {value}, &assign_target, {})?;", self.strict)
            }
        })
    }

    fn emit_bind(&self, binding: &Binding, val_expr: &str, locals: &Locals, mode: BindMode, out: &mut String) -> Result<()> {
        match binding {
            Binding::Identifier(ident) => self.emit_bind_identifier(ident.sym(), val_expr, locals, mode, out),
            Binding::Pattern(pattern) => self.emit_bind_pattern(pattern, val_expr, locals, mode, out),
        }
    }

    fn emit_bind_pattern(&self, pattern: &Pattern, val_expr: &str, locals: &Locals, mode: BindMode, out: &mut String) -> Result<()> {
        match pattern {
            Pattern::Object(obj_pat) => {
                let has_rest = obj_pat.bindings().iter().any(|b| matches!(b, ObjectPatternElement::RestProperty { .. } | ObjectPatternElement::AssignmentRestPropertyAccess { .. }));
                writeln!(out, "{{\nlet obj_val = {val_expr};\nruntime::require_object_coercible(obj_val.clone())?;").unwrap();
                if has_rest {
                    out.push_str("let mut excluded_keys: Vec<Value> = Vec::new();\n");
                }
                for elem in obj_pat.bindings() {
                    match elem {
                        ObjectPatternElement::SingleName { name, ident, default_init } => {
                            let key = self.property_name_expr(name, locals)?;
                            writeln!(out, "let key_val = runtime::property_key({key})?.into_value();").unwrap();
                            if has_rest {
                                out.push_str("excluded_keys.push(key_val.clone());\n");
                            }
                            out.push_str("let mut prop_val = runtime::get(&obj_val, &key_val)?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                let def = if is_anonymous_function_def(init) {
                                    format!("({def}).with_function_name({})", self.text(ident.sym()))
                                } else {
                                    def
                                };
                                writeln!(out, "if matches!(prop_val, Value::Undefined) {{ prop_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_identifier(ident.sym(), "prop_val", locals, mode, out)?;
                        }
                        ObjectPatternElement::Pattern { name, pattern, default_init } => {
                            let key = self.property_name_expr(name, locals)?;
                            writeln!(out, "let key_val = runtime::property_key({key})?.into_value();").unwrap();
                            if has_rest {
                                out.push_str("excluded_keys.push(key_val.clone());\n");
                            }
                            out.push_str("let mut prop_val = runtime::get(&obj_val, &key_val)?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(prop_val, Value::Undefined) {{ prop_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_pattern(pattern, "prop_val", locals, mode, out)?;
                        }
                        ObjectPatternElement::RestProperty { ident } => {
                            out.push_str("let rest_obj = Value::object();\nruntime::copy_data_properties(&rest_obj, &obj_val, &excluded_keys)?;\n");
                            self.emit_bind_identifier(ident.sym(), "rest_obj", locals, mode, out)?;
                        }
                        ObjectPatternElement::AssignmentPropertyAccess { name, access, default_init } => {
                            let key = self.property_name_expr(name, locals)?;
                            writeln!(out, "let key_val = runtime::property_key({key})?.into_value();").unwrap();
                            if has_rest {
                                out.push_str("excluded_keys.push(key_val.clone());\n");
                            }
                            let assignment = self.emit_assignment_reference(access, "prop_val", locals, out)?;
                            out.push_str("let mut prop_val = runtime::get(&obj_val, &key_val)?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(prop_val, Value::Undefined) {{ prop_val = {def}; }}").unwrap();
                            }
                            writeln!(out, "{assignment}").unwrap();
                        }
                        ObjectPatternElement::AssignmentRestPropertyAccess { access } => {
                            let assignment = self.emit_assignment_reference(access, "rest_obj", locals, out)?;
                            out.push_str("let rest_obj = Value::object();\nruntime::copy_data_properties(&rest_obj, &obj_val, &excluded_keys)?;\n");
                            writeln!(out, "{assignment}").unwrap();
                        }
                    }
                }
                out.push_str("}\n");
            }
            Pattern::Array(arr_pat) => {
                writeln!(out, "{{\nlet mut iterator = runtime::get_iterator(&({val_expr}))?;\nlet mut destructuring = runtime::DestructuringIterator(&mut iterator);\nlet iter = &mut destructuring.0;").unwrap();
                let capture_return = self.asynchronous && self.completion_boundary.is_some();
                if capture_return {
                    out.push_str("let assignment = async {\n");
                }
                for elem in arr_pat.bindings() {
                    match elem {
                        ArrayPatternElement::Elision => {
                            out.push_str("iter.skip()?;\n");
                        }
                        ArrayPatternElement::SingleName { ident, default_init } => {
                            out.push_str("let mut elem_val = iter.step_value()?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                let def = if is_anonymous_function_def(init) {
                                    format!("({def}).with_function_name({})", self.text(ident.sym()))
                                } else {
                                    def
                                };
                                writeln!(out, "if matches!(elem_val, Value::Undefined) {{ elem_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_identifier(ident.sym(), "elem_val", locals, mode, out)?;
                        }
                        ArrayPatternElement::Pattern { pattern, default_init } => {
                            out.push_str("let mut elem_val = iter.step_value()?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(elem_val, Value::Undefined) {{ elem_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_pattern(pattern, "elem_val", locals, mode, out)?;
                        }
                        ArrayPatternElement::PropertyAccess { access, default_init } => {
                            let assignment = self.emit_assignment_reference(access, "elem_val", locals, out)?;
                            out.push_str("let mut elem_val = iter.step_value()?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(elem_val, Value::Undefined) {{ elem_val = {def}; }}").unwrap();
                            }
                            writeln!(out, "{assignment}").unwrap();
                        }
                        ArrayPatternElement::SingleNameRest { ident } => {
                            out.push_str("let rest_arr = iter.step_rest()?;\n");
                            self.emit_bind_identifier(ident.sym(), "rest_arr", locals, mode, out)?;
                        }
                        ArrayPatternElement::PatternRest { pattern } => {
                            out.push_str("let rest_arr = iter.step_rest()?;\n");
                            self.emit_bind_pattern(pattern, "rest_arr", locals, mode, out)?;
                        }
                        ArrayPatternElement::PropertyAccessRest { access } => {
                            let assignment = self.emit_assignment_reference(access, "rest_arr", locals, out)?;
                            out.push_str("let rest_arr = iter.step_rest()?;\n");
                            writeln!(out, "{assignment}").unwrap();
                        }
                    }
                }
                if capture_return {
                    out.push_str("Ok::<_, runtime::JsError>(runtime::Completion::Normal)\n}.await?;\n");
                    out.push_str("iter.close()?;\nif let runtime::Completion::Return(value) = assignment { return Ok(runtime::Completion::Return(value)); }\n}\n");
                } else {
                    out.push_str("iter.close()?;\n}\n");
                }
            }
        }
        Ok(())
    }

    fn for_in_loop(&mut self, loop_: &boa_ast::statement::iteration::ForInLoop, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
        let target = self.expression(loop_.target(), locals)?;
        writeln!(out, "{{\nlet keys = runtime::for_in_keys({target})?;").unwrap();
        let mut scope = locals.clone();
        let mutable = !matches!(loop_.initializer(), IterableLoopInitializer::Const(_));
        if let IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) = loop_.initializer() {
            self.record_with_bindings(bound_names(binding));
            for sym in bound_names(binding) {
                if !self.shared_bindings && (self.reserved(sym) || self.functions.contains_key(&sym)) {
                    return Err("shadowed or reserved binding is outside the native subset".into());
                }
                scope.insert(sym, mutable);
            }
        }
        writeln!(out, "'js_target{}: for key_val in keys {{", self.control_targets.len()).unwrap();
        match loop_.initializer() {
            IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) => {
                for sym in bound_names(binding) {
                    if self.shared_bindings {
                        writeln!(out, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
                    } else {
                        writeln!(out, "let mut v{} = Value::Undefined;", sym.get()).unwrap();
                    }
                }
                self.emit_bind(binding, "key_val", &scope, BindMode::Initialize, out)?;
            }
            IterableLoopInitializer::Var(var) => {
                self.emit_bind(var.binding(), "key_val", &scope, BindMode::AssignVar, out)?;
            }
            IterableLoopInitializer::Identifier(ident) => {
                self.emit_bind_identifier(ident.sym(), "key_val", &scope, BindMode::AssignExpr, out)?;
            }
            IterableLoopInitializer::Pattern(pattern) => {
                self.emit_bind_pattern(pattern, "key_val", &scope, BindMode::AssignExpr, out)?;
            }
            IterableLoopInitializer::Access(access) => {
                self.emit_property_access_assign(access, "key_val", &scope, out)?;
            }
        }
        self.loop_body(loop_.body(), &scope, in_function, out)?;
        out.push_str("}\n}\n");
        Ok(())
    }

    fn for_of_loop(&mut self, loop_: &boa_ast::statement::iteration::ForOfLoop, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
        let mut scope = locals.clone();
        let mutable = !matches!(loop_.initializer(), IterableLoopInitializer::Const(_));
        let lexical = match loop_.initializer() {
            IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) => bound_names(binding),
            _ => Vec::new(),
        };
        if !self.shared_bindings && !lexical.is_empty() {
            let mut references = ReferencedNames::default();
            let _ = loop_.iterable().visit_with(&mut references);
            if lexical.iter().any(|name| references.bindings.contains(name)) {
                return Err("for-of iterable references a loop lexical binding".into());
            }
        }
        out.push_str("{\nlet iterable = {\n");
        for sym in &lexical {
            if !self.shared_bindings && (self.reserved(*sym) || self.functions.contains_key(sym)) {
                return Err("shadowed or reserved binding is outside the native subset".into());
            }
            scope.insert(*sym, mutable);
            if self.shared_bindings {
                writeln!(out, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
            }
        }
        self.record_with_bindings(lexical);
        let iterable = self.expression(loop_.iterable(), if self.shared_bindings { &scope } else { locals })?;
        writeln!(out, "{iterable} }};").unwrap();

        let (get_iterator, step, close) = if loop_.r#await() {
            ("get_async_iterator", "step_async().await", "close_async().await")
        } else {
            ("get_iterator", "step()", "close()")
        };
        let index = self.control_targets.len();
        writeln!(out, "let mut iter = runtime::{get_iterator}(&iterable)?;").unwrap();
        writeln!(out, "let completion = loop {{ let Some(elem_val) = iter.{step}? else {{ break Ok(runtime::Completion::Normal); }};").unwrap();
        if self.asynchronous {
            out.push_str("let iteration = async {\n");
        } else {
            out.push_str("let iteration = (|| -> JsResult<runtime::Completion> {\n");
        }
        let boundary = self.completion_boundary.replace(index + 1);
        let body_result = (|| -> Result<()> {
            match loop_.initializer() {
                IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) => {
                    for sym in bound_names(binding) {
                        if self.shared_bindings {
                            writeln!(out, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
                        } else {
                            writeln!(out, "let mut v{} = Value::Undefined;", sym.get()).unwrap();
                        }
                    }
                    self.emit_bind(binding, "elem_val", &scope, BindMode::Initialize, out)?;
                }
                IterableLoopInitializer::Var(var) => {
                    self.emit_bind(var.binding(), "elem_val", &scope, BindMode::AssignVar, out)?;
                }
                IterableLoopInitializer::Identifier(ident) => {
                    self.emit_bind_identifier(ident.sym(), "elem_val", &scope, BindMode::AssignExpr, out)?;
                }
                IterableLoopInitializer::Pattern(pattern) => {
                    self.emit_bind_pattern(pattern, "elem_val", &scope, BindMode::AssignExpr, out)?;
                }
                IterableLoopInitializer::Access(access) => {
                    self.emit_property_access_assign(access, "elem_val", &scope, out)?;
                }
            }
            self.loop_body(loop_.body(), &scope, in_function, out)
        })();
        self.completion_boundary = boundary;
        body_result?;
        out.push_str("Ok::<_, runtime::JsError>(runtime::Completion::Normal)\n");
        if self.asynchronous {
            out.push_str("}.await;\n");
        } else {
            out.push_str("})();\n");
        }
        writeln!(out, "match iteration {{ Ok(runtime::Completion::Normal) | Ok(runtime::Completion::Continue({index})) => {{}},").unwrap();
        writeln!(out, "Ok(runtime::Completion::Break({index})) => {{ iter.{close}?; break Ok(runtime::Completion::Normal); }},").unwrap();
        writeln!(out, "Ok(other) => {{ iter.{close}?; break Ok(other); }},").unwrap();
        writeln!(out, "Err(error) => {{ let _ = iter.{close}; break Err(error); }} }} }};").unwrap();
        self.emit_completion_dispatch(in_function, out);
        out.push_str("}\n");
        Ok(())
    }

    fn class_field_value(&self, initializer: Option<&Expression>, key: &str, private: bool, locals: &Locals) -> Result<String> {
        let Some(initializer) = initializer else { return Ok("Value::Undefined".into()); };
        if !is_anonymous_function_def(initializer) {
            return self.expression(initializer, locals);
        }
        let name = if private { key.to_owned() } else { format!("runtime::function_name_for_key(&({key}), None)") };
        if let Expression::ClassExpression(class) = unwrap_parens_expr(initializer) {
            return self.compile_class(None, Some(name), class.super_ref(), class.constructor(), class.elements(), locals);
        }
        let value = self.expression(initializer, locals)?;
        Ok(format!("({value}).with_function_name({name})"))
    }

    fn compile_class(
        &self,
        name: Option<Sym>,
        inferred_name: Option<String>,
        super_ref: Option<&Expression>,
        constructor: Option<&FunctionExpression>,
        elements: &[ClassElement],
        locals: &Locals,
    ) -> Result<String> {
        if !self.shared_bindings {
            return Err("class elements require shared lexical bindings".into());
        }
        let mut class_compiler = self.clone_for_body(self.receiver, self.home_object, self.super_ctor);
        class_compiler.asynchronous = self.asynchronous;
        class_compiler.in_async_generator = self.in_async_generator;
        class_compiler.completion_boundary = self.completion_boundary;
        let mut code = String::from("{\n");
        let mut class_scope = locals.clone();
        if let Some(sym) = name {
            class_scope.insert(sym, false);
            class_compiler.record_with_bindings([sym]);
            writeln!(code, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
        }
        let locals = &class_scope;
        let has_super = super_ref.is_some();
        if let Some(super_expr) = super_ref {
            let s = class_compiler.expression(super_expr, locals)?;
            writeln!(code, "let super_ctor = {s};").unwrap();
            writeln!(code, "let proto_parent = runtime::validate_super_constructor(&super_ctor)?;").unwrap();
            writeln!(code, "let proto = runtime::object_create(proto_parent)?;").unwrap();
            writeln!(code, "let ctor_parent = if matches!(super_ctor, Value::Null) {{ None }} else {{ Some(super_ctor.clone()) }};").unwrap();
        } else {
            writeln!(code, "let proto = Value::object();").unwrap();
            writeln!(code, "let ctor_parent: Option<Value> = None;").unwrap();
        }

        let mut declared_private = BTreeSet::new();
        for elem in elements {
            let priv_sym = match elem {
                ClassElement::PrivateFieldDefinition(f) | ClassElement::PrivateStaticFieldDefinition(f) => Some(f.name().description()),
                ClassElement::MethodDefinition(m) => match m.name() {
                    ClassElementName::PrivateName(p) => Some(p.description()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(sym) = priv_sym && declared_private.insert(sym) {
                let id = class_compiler.next_private_id.get();
                class_compiler.next_private_id.set(id + 1);
                class_compiler.private_ids.insert(sym, id);
                writeln!(code, "let private_id{id} = runtime::new_private_name();").unwrap();
            }
        }

        // Resolve keys before running any field initializer or static block.
        let mut keys = Vec::with_capacity(elements.len());
        for (index, elem) in elements.iter().enumerate() {
            let property = match elem {
                ClassElement::FieldDefinition(f) | ClassElement::StaticFieldDefinition(f) => Some(f.name()),
                ClassElement::MethodDefinition(m) => match m.name() {
                    ClassElementName::PropertyName(name) => Some(name),
                    ClassElementName::PrivateName(_) => None,
                },
                _ => None,
            };
            let key = match property {
                Some(PropertyName::Computed(expr)) => {
                    let value = class_compiler.expression(expr, locals)?;
                    writeln!(code, "let class_key{index} = runtime::property_key({value})?;").unwrap();
                    if matches!(elem, ClassElement::StaticFieldDefinition(_))
                        || matches!(elem, ClassElement::MethodDefinition(method) if method.is_static())
                    {
                        writeln!(code, "runtime::check_static_class_key(&class_key{index})?;").unwrap();
                    }
                    format!("class_key{index}.clone()")
                }
                Some(PropertyName::Literal(name)) => {
                    format!("runtime::property_key({})?", self.text(name.sym()))
                }
                None => String::new(),
            };
            keys.push(key);
        }

        let mut init_body = String::new();
        let mut init_refs = ReferencedNames::default();
        for (index, elem) in elements.iter().enumerate() {
            if let ClassElement::MethodDefinition(m) = elem
                && !m.is_static()
                && let ClassElementName::PrivateName(p) = m.name()
            {
                let id = class_compiler.private_ids[&p.description()];
                let mc = class_compiler.clone_for_body("js_this.clone()", Some("home_object"), None);
                let method = mc.closure_gen(
                    m.parameters(),
                    m.body(),
                    locals,
                    matches!(m.kind(), MethodDefinitionKind::Async | MethodDefinitionKind::AsyncGenerator),
                    matches!(m.kind(), MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator),
                    FunctionKind::Method,
                    None,
                )?;
                self.merge_vm_usage(&mc);
                let function_name = self.private_method_name(p.description(), m.kind());
                writeln!(code, "let private_method{index} = {{ let home_object = proto.clone(); ({method}).with_function_name({function_name}) }};").unwrap();
                match m.kind() {
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                        let getter = m.kind() == MethodDefinitionKind::Get;
                        writeln!(init_body, "runtime::define_private_accessor(target, private_id{id}, private_method{index}.clone(), {getter})?;").unwrap();
                    }
                    _ => {
                        writeln!(init_body, "runtime::define_private_method(target, private_id{id}, private_method{index}.clone())?;").unwrap();
                    }
                }
            }
        }
        let mut field_compiler = class_compiler.clone_for_body("target.clone()", Some("home_object"), None);
        field_compiler.new_target = "Value::Undefined";
        for (elem, key) in elements.iter().zip(&keys) {
            let (initializer, define, private_name) = match elem {
                ClassElement::FieldDefinition(f) => (f.initializer(), format!("runtime::define_class_field(target, {key}, "), None),
                ClassElement::PrivateFieldDefinition(f) => {
                    let id = class_compiler.private_ids[&f.name().description()];
                    (f.initializer(), format!("runtime::define_private_field(target, private_id{id}, "),
                        Some(self.private_method_name(f.name().description(), MethodDefinitionKind::Ordinary)))
                }
                _ => continue,
            };
            if let Some(init) = initializer {
                let _ = init.visit_with(&mut init_refs);
            }
            let value = field_compiler.class_field_value(initializer, private_name.as_deref().unwrap_or(key), private_name.is_some(), locals)?;
            writeln!(init_body, "{define}{value})?;").unwrap();
        }

        writeln!(code, "let __init_fields = {{").unwrap();
        for object in &self.with_scopes {
            writeln!(code, "let {object} = {object}.clone();").unwrap();
        }
        if field_compiler.uses_ferric_vm.get() {
            init_refs.bindings.extend(locals.keys().copied());
        }
        self.merge_vm_usage(&field_compiler);
        for sym in &init_refs.bindings {
            if locals.contains_key(sym) {
                writeln!(code, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
        }
        writeln!(code, "let home_object = proto.clone();").unwrap();
        writeln!(code, "std::rc::Rc::new(move |target: &Value| -> JsResult<()> {{ {init_body} Ok(()) }}) }};").unwrap();

        if let Some(ctor_expr) = constructor {
            let length = ctor_expr.parameters().as_ref().iter()
                .take_while(|p| !p.is_rest_param() && p.init().is_none()).count();
            let mut cc = class_compiler.clone_for_body(
                if has_super { "derived_this.get()?" } else { "js_constructor_this.clone()" },
                Some("home_object"),
                if has_super { Some("derived_this") } else { None },
            );
            cc.new_target = "js_new_target.clone()";
            let mut scope = locals.clone();
            let mut body_code = String::new();
            body_code.push_str("if matches!(new_target, Value::Undefined) { return Err(runtime::JsError::Thrown(Value::error(\"TypeError\", \"Class constructor cannot be invoked without 'new'\"))); }\n");
            if has_super {
                body_code.push_str("let derived_this = runtime::DerivedThis::new(active_ctor, new_target, __init_fields.clone());\n");
            } else {
                body_code.push_str("__init_fields(&js_constructor_this)?;\n");
            }
            cc.record_with_bindings(ctor_expr.parameters().as_ref().iter()
                .flat_map(|parameter| bound_names(parameter.variable().binding())));
            let mut ctor_refs = ReferencedNames::default();
            let _ = ctor_expr.parameters().visit_with(&mut ctor_refs);
            let _ = ctor_expr.body().visit_with(&mut ctor_refs);
            if let Some(sym) = self.interner.get("arguments")
                && ctor_refs.bindings.contains(&sym)
                && !ctor_expr.parameters().as_ref().iter().any(|parameter| bound_names(parameter.variable().binding()).contains(&sym))
                && !lexically_declared_names(ctor_expr.body()).contains(&sym)
            {
                scope.insert(sym, true);
                cc.record_with_bindings([sym]);
                writeln!(body_code, "let v{} = runtime::Binding::new(runtime::make_arguments_object(args, true));", sym.get()).unwrap();
            }
            for (index, parameter) in ctor_expr.parameters().as_ref().iter().enumerate() {
                for sym in bound_names(parameter.variable().binding()) {
                    cc.binding(&mut scope, sym, true)?;
                    writeln!(body_code, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
                }
                let argument = if parameter.is_rest_param() {
                    format!("Value::array(args.get({index}..).unwrap_or_default().to_vec())")
                } else {
                    format!("args.get({index}).cloned().unwrap_or(Value::Undefined)")
                };
                writeln!(body_code, "let arg{index} = {argument};").unwrap();
            }
            for (index, parameter) in ctor_expr.parameters().as_ref().iter().enumerate() {
                let val_expr = if let Some(initializer) = parameter.init() {
                    let init_code = cc.expression(initializer, &scope)?;
                    format!("if matches!(arg{index}, Value::Undefined) {{ {init_code} }} else {{ arg{index} }}")
                } else {
                    format!("arg{index}")
                };
                cc.emit_bind(parameter.variable().binding(), &val_expr, &scope, BindMode::Initialize, &mut body_code)?;
            }
            let statements = ctor_expr.body().statement_list().statements();
            let parameters = ctor_expr.parameters().as_ref().iter()
                .flat_map(|parameter| bound_names(parameter.variable().binding()))
                .map(|sym| (sym, true))
                .collect();
            cc.declare_var_scope(var_declared_names(ctor_expr.body()), statements, &parameters, &mut scope, &mut body_code)?;
            cc.declare_shared_scope(statements, &mut scope, &mut body_code)?;
            if has_super {
                body_code.push_str("let result = (|| -> JsResult<Value> {\n");
            }
            cc.statement_list(statements, &mut scope, true, &mut body_code)?;
            body_code.push_str("Ok(Value::Undefined)");
            if has_super {
                body_code.push_str("\n})(); derived_this.finish(result?)");
            }
            if cc.uses_ferric_vm.get() {
                ctor_refs.bindings.extend(locals.keys().copied());
            }
            self.merge_vm_usage(&cc);
            let mut ctor_clones = String::new();
            for object in &self.with_scopes {
                writeln!(ctor_clones, "let {object} = {object}.clone();").unwrap();
            }
            for sym in &ctor_refs.bindings {
                if locals.contains_key(sym) {
                    writeln!(ctor_clones, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
                }
            }
            if has_super {
                writeln!(code, "let home_object = proto.clone();").unwrap();
                writeln!(code, "let ctor = {{ {ctor_clones} runtime::class_constructor(ctor_parent, proto.clone(), {length}, true, move |active_ctor, _, new_target, args| {{ let js_new_target = new_target.clone(); {body_code} }}) }};").unwrap();
            } else {
                writeln!(code, "let home_object = proto.clone();").unwrap();
                writeln!(code, "let ctor = {{ {ctor_clones} runtime::class_constructor(ctor_parent, proto.clone(), {length}, false, move |_, js_constructor_this, new_target, args| {{ let js_new_target = new_target.clone(); {body_code} }}) }};").unwrap();
            }
        } else if has_super {
            writeln!(code, "let ctor = runtime::class_constructor(ctor_parent, proto.clone(), 0, true, move |active_ctor, _, new_target, args| {{").unwrap();
            writeln!(code, "if matches!(new_target, Value::Undefined) {{ return Err(runtime::JsError::Thrown(Value::error(\"TypeError\", \"Class constructor cannot be invoked without 'new'\"))); }}").unwrap();
            writeln!(code, "let res = runtime::get_prototype_of(active_ctor)?.construct_with_target(&new_target, args)?; __init_fields(&res)?; Ok(res) }});").unwrap();
        } else {
            writeln!(code, "let ctor = runtime::class_constructor(ctor_parent, proto.clone(), 0, false, move |_, receiver, new_target, _| {{").unwrap();
            writeln!(code, "if matches!(new_target, Value::Undefined) {{ return Err(runtime::JsError::Thrown(Value::error(\"TypeError\", \"Class constructor cannot be invoked without 'new'\"))); }}").unwrap();
            writeln!(code, "__init_fields(&receiver)?; Ok(receiver) }});").unwrap();
        }

        if let Some(class_name) = name.map(|sym| self.text(sym)).or(inferred_name) {
            writeln!(code, "let ctor = ctor.with_function_name({class_name});").unwrap();
        }
        if let Some(sym) = name {
            writeln!(code, "v{}.initialize(ctor.clone());", sym.get()).unwrap();
        }

        let mut static_code = String::new();
        let mut static_compiler = class_compiler.clone_for_body("ctor.clone()", Some("home_object"), None);
        static_compiler.new_target = "Value::Undefined";
        for (elem, key) in elements.iter().zip(&keys) {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if !m.is_static() && matches!(m.name(), ClassElementName::PrivateName(_)) {
                        continue;
                    }
                    let target = if m.is_static() { "ctor" } else { "proto" };
                    let home_setup = if m.is_static() { "let home_object = ctor.clone();" } else { "let home_object = proto.clone();" };
                    let mc = class_compiler.clone_for_body("js_this.clone()", Some("home_object"), None);
                    let method = mc.closure_gen(
                        m.parameters(),
                        m.body(),
                        locals,
                        matches!(m.kind(), MethodDefinitionKind::Async | MethodDefinitionKind::AsyncGenerator),
                        matches!(m.kind(), MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator),
                        FunctionKind::Method,
                        None,
                    )?;
                    self.merge_vm_usage(&mc);
                    let accessor = match m.kind() {
                        MethodDefinitionKind::Get => "Some(true)",
                        MethodDefinitionKind::Set => "Some(false)",
                        _ => "None",
                    };
                    match m.name() {
                        ClassElementName::PropertyName(_) => {
                            writeln!(code, "{{ {home_setup} runtime::define_class_method(&{target}, {key}, {method}, {accessor})?; }}").unwrap();
                        }
                        ClassElementName::PrivateName(p) if m.is_static() => {
                            let id = class_compiler.private_ids[&p.description()];
                            let function_name = self.private_method_name(p.description(), m.kind());
                            let method = format!("({method}).with_function_name({function_name})");
                            match m.kind() {
                                MethodDefinitionKind::Get => {
                                    writeln!(code, "{{ {home_setup} runtime::define_private_accessor(&ctor, private_id{id}, {method}, true)?; }}").unwrap();
                                }
                                MethodDefinitionKind::Set => {
                                    writeln!(code, "{{ {home_setup} runtime::define_private_accessor(&ctor, private_id{id}, {method}, false)?; }}").unwrap();
                                }
                                _ => {
                                    writeln!(code, "{{ {home_setup} runtime::define_private_method(&ctor, private_id{id}, {method})?; }}").unwrap();
                                }
                            }
                        }
                        ClassElementName::PrivateName(_) => {}
                    }
                }
                ClassElement::StaticFieldDefinition(f) => {
                    let val = static_compiler.class_field_value(f.initializer(), key, false, locals)?;
                    writeln!(static_code, "runtime::define_class_field(&ctor, {key}, {val})?;").unwrap();
                }
                ClassElement::PrivateStaticFieldDefinition(f) => {
                    let id = class_compiler.private_ids[&f.name().description()];
                    let name = self.private_method_name(f.name().description(), MethodDefinitionKind::Ordinary);
                    let val = static_compiler.class_field_value(f.initializer(), &name, true, locals)?;
                    writeln!(static_code, "runtime::define_private_field(&ctor, private_id{id}, {val})?;").unwrap();
                }
                ClassElement::StaticBlock(block) => {
                    let mut sc = static_compiler.clone_for_body("ctor.clone()", Some("home_object"), None);
                    sc.new_target = "Value::Undefined";
                    let mut scope = locals.clone();
                    writeln!(static_code, "{{").unwrap();
                    let statements = block.statements().statement_list().statements();
                    let vars = var_declared_names(block.statements());
                    sc.record_with_bindings(vars.iter().copied());
                    sc.declare_var_scope(vars, statements, &Locals::new(), &mut scope, &mut static_code)?;
                    sc.declare_shared_scope(statements, &mut scope, &mut static_code)?;
                    sc.statement_list(statements, &mut scope, false, &mut static_code)?;
                    writeln!(static_code, "}}").unwrap();
                    self.merge_vm_usage(&sc);
                }
                ClassElement::FieldDefinition(_) | ClassElement::PrivateFieldDefinition(_) => {}
            }
        }
        writeln!(code, "{{ let home_object = ctor.clone(); {static_code} }}").unwrap();
        self.merge_vm_usage(&static_compiler);
        self.merge_vm_usage(&class_compiler);
        code.push_str("ctor }");
        Ok(code)
    }

    fn merge_vm_usage(&self, body: &Self) {
        self.uses_ferric_vm.set(self.uses_ferric_vm.get() || body.uses_ferric_vm.get());
        self.vm_needs_parser.set(self.vm_needs_parser.get() || body.vm_needs_parser.get());
    }

    fn clone_for_body(&self, receiver: &'static str, home_object: Option<&'static str>, super_ctor: Option<&'static str>) -> Self {
        Self {
            interner: self.interner,
            intrinsics: self.intrinsics,
            functions: self.functions.clone(),
            facts: Facts::default(),
            signatures: Signatures::default(),
            borrowed_arrays: Default::default(),
            unboxed_vec_params: Default::default(),
            int_overrides: Default::default(),
            returns_int: false,
            returns_number: false,
            returns_number_opt: false,
            returns_boolean: false,
            control_targets: Vec::new(),
            completion_boundary: None,
            specialize: false,
            shared_bindings: true,
            with_scopes: self.with_scopes.clone(),
            with_binding_depths: self.with_binding_depths.clone(),
            asynchronous: false,
            in_async_generator: false,
            strict: true,
            receiver,
            new_target: self.new_target,
            home_object,
            super_ctor,
            pending_label: None,
            private_ids: self.private_ids.clone(),
            next_private_id: self.next_private_id.clone(),
            test_host: self.test_host,
            module_referrer: self.module_referrer,
            allow_ferric_vm: self.allow_ferric_vm,
            force_ferric_vm: self.force_ferric_vm,
            uses_ferric_vm: std::cell::Cell::new(false),
            vm_needs_parser: std::cell::Cell::new(false),
        }
    }

    fn closure_named(
        &self,
        name: Option<Sym>,
        has_binding_identifier: bool,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        asynchronous: bool,
        generator: bool,
    ) -> Result<String> {
        let kind = FunctionKind::Ordinary;
        let Some(sym) = name else {
            return self.closure_gen(parameters, body, captures, asynchronous, generator, kind, None);
        };
        if !has_binding_identifier {
            let value = self.closure_gen(parameters, body, captures, asynchronous, generator, kind, None)?;
            return Ok(format!("({value}).with_function_name({})", self.text(sym)));
        }
        let mut inner_captures = captures.clone();
        inner_captures.insert(sym, false);
        let fn_expr = self.closure_gen(parameters, body, &inner_captures, asynchronous, generator, kind, Some(sym))?;
        let text = self.text(sym);
        Ok(format!(
            "{{ let v{id} = runtime::Binding::uninitialized(); let fn_val = ({fn_expr}).with_function_name({text}); v{id}.initialize(fn_val.clone()); fn_val }}",
            id = sym.get()
        ))
    }

    fn closure(
        &self,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        asynchronous: bool,
        kind: FunctionKind,
    ) -> Result<String> {
        self.closure_gen(parameters, body, captures, asynchronous, false, kind, None)
    }

    fn closure_gen(
        &self,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        asynchronous: bool,
        generator: bool,
        kind: FunctionKind,
        name: Option<Sym>,
    ) -> Result<String> {
        let async_body = asynchronous || generator;
        let mut compiler = Self {
            interner: self.interner,
            intrinsics: self.intrinsics,
            functions: self.functions.clone(),
            facts: Facts::default(),
            signatures: Signatures::default(),
            borrowed_arrays: Default::default(),
            unboxed_vec_params: Default::default(),
            int_overrides: Default::default(),
            returns_int: false,
            returns_number: false,
            returns_number_opt: false,
            returns_boolean: false,
            control_targets: Vec::new(),
            completion_boundary: None,
            specialize: false,
            shared_bindings: true,
            with_scopes: self.with_scopes.clone(),
            with_binding_depths: self.with_binding_depths.clone(),
            asynchronous: async_body,
            in_async_generator: asynchronous && generator,
            strict: self.strict || body.strict(),
            receiver: "js_this.clone()",
            new_target: "js_new_target.clone()",
            home_object: self.home_object,
            super_ctor: None,
            pending_label: None,
            private_ids: self.private_ids.clone(),
            next_private_id: self.next_private_id.clone(),
            test_host: self.test_host,
            module_referrer: self.module_referrer,
            allow_ferric_vm: self.allow_ferric_vm,
            force_ferric_vm: self.force_ferric_vm,
            uses_ferric_vm: std::cell::Cell::new(false),
            vm_needs_parser: std::cell::Cell::new(false),
        };
        let mut scope = captures.clone();
        let mut expression = String::from("{\n");
        let mut names = ReferencedNames::default();
        let _ = body.visit_with(&mut names);
        for parameter in parameters.as_ref() {
            let _ = parameter.visit_with(&mut names);
        }
        if self.allow_ferric_vm {
            let mut eval = EvalOrDynamicFinder { eval: self.interner.get("eval") };
            let uses_eval = body.visit_with(&mut eval).is_break()
                || parameters.as_ref().iter().any(|parameter| {
                    parameter.init().is_some_and(|init| init.visit_with(&mut eval).is_break())
                });
            if uses_eval {
                // Runtime source can refer to any visible binding and to this
                // even when the function's static source does not mention them.
                names.bindings.extend(captures.keys().copied());
                names.receiver = true;
            }
        }
        let arrow = kind == FunctionKind::Arrow;
        let captures_derived_this = arrow && names.receiver && self.super_ctor.is_some();
        if captures_derived_this {
            compiler.receiver = self.receiver;
            compiler.super_ctor = self.super_ctor;
        }
        let arguments_sym = if !arrow { self.interner.get("arguments") } else { None };
        let var_names = var_declared_names(body);
        let lex_names = lexically_declared_names(body);
        let param_bound_names: BTreeSet<Sym> = parameters.as_ref().iter()
            .flat_map(|p| bound_names(p.variable().binding()))
            .collect();
        // Body declarations can shadow arguments after parameter evaluation.
        let needs_arguments = arguments_sym.is_some_and(|sym| {
            (names.bindings.contains(&sym) || (self.allow_ferric_vm && captures.contains_key(&sym)))
                && !param_bound_names.contains(&sym)
                && (parameters.has_expressions() || (!lex_names.contains(&sym)
                    && !body.statements().iter().filter_map(general_function)
                        .any(|(name, _, _, _, _)| name == sym)))
        });
        let captured = names.bindings.iter()
            .filter(|symbol| captures.contains_key(symbol) && !(needs_arguments && arguments_sym == Some(**symbol)))
            .map(|symbol| symbol.get())
            .collect::<Vec<_>>();
        for id in &captured {
            writeln!(expression, "let v{id} = v{id}.clone();").unwrap();
        }
        for object in &compiler.with_scopes {
            writeln!(expression, "let {object} = {object}.clone();").unwrap();
        }
        if self.home_object == Some("home_object") {
            writeln!(expression, "let home_object = home_object.clone();").unwrap();
        }
        if captures_derived_this {
            expression.push_str("let derived_this = derived_this.clone();\n");
        } else if arrow && names.receiver {
            writeln!(expression, "let lexical_this = {};", self.receiver).unwrap();
        }
        if arrow && names.new_target {
            writeln!(expression, "let lexical_new_target = {};", self.new_target).unwrap();
        }
        let constructable = kind == FunctionKind::Ordinary && !asynchronous && !generator;
        let expected_len = parameters.as_ref().iter().take_while(|p| !p.is_rest_param() && p.init().is_none()).count();
        let mapped_arguments = needs_arguments && !compiler.strict && parameters.is_simple();
        if mapped_arguments {
            writeln!(expression, "Value::compiled_function_with_callee({constructable}, {expected_len}, {asynchronous}, {generator}, move |callee, receiver, new_target, args| {{").unwrap();
        } else {
            writeln!(expression, "Value::compiled_function({constructable}, move |receiver, new_target, args| {{").unwrap();
        }
        if names.receiver && !captures_derived_this {
            let receiver = if arrow {
                "lexical_this.clone()"
            } else if compiler.strict {
                "receiver"
            } else {
                "runtime::sloppy_receiver(receiver)"
            };
            writeln!(expression, "let js_this = {receiver};").unwrap();
        }
        if names.new_target {
            let target = if arrow { "lexical_new_target.clone()" } else { "new_target" };
            writeln!(expression, "let js_new_target = {target};").unwrap();
        }
        if async_body {
            if captures_derived_this {
                expression.push_str("let derived_this = derived_this.clone();\n");
            }
            for object in &compiler.with_scopes {
                writeln!(expression, "let {object} = {object}.clone();").unwrap();
            }
            for id in &captured {
                writeln!(expression, "let v{id} = v{id}.clone();").unwrap();
            }
            if self.home_object == Some("home_object") {
                writeln!(expression, "let home_object = home_object.clone();").unwrap();
            }
        }
        compiler.record_with_bindings(param_bound_names.iter().copied().chain(name));
        if needs_arguments {
            compiler.record_with_bindings(arguments_sym);
        }
        let mut declared = Locals::new();
        for (index, parameter) in parameters.as_ref().iter().enumerate() {
            for sym in bound_names(parameter.variable().binding()) {
                if declared.contains_key(&sym) {
                    continue;
                }
                compiler.binding(&mut declared, sym, true)?;
                scope.insert(sym, true);
                writeln!(
                    expression,
                    "let v{} = runtime::Binding::uninitialized();",
                    sym.get(),
                )
                .unwrap();
            }
            let argument = if parameter.is_rest_param() {
                format!("Value::array(args.get({index}..).unwrap_or_default().to_vec())")
            } else {
                format!("args.get({index}).cloned().unwrap_or(Value::Undefined)")
            };
            writeln!(expression, "let arg{index} = {argument};").unwrap();
        }
        if needs_arguments {
            let sym = arguments_sym.unwrap();
            scope.insert(sym, true);
            let arguments = if mapped_arguments {
                let mut seen = BTreeSet::new();
                let aliases = parameters.as_ref().iter().enumerate().rev().filter_map(|(index, parameter)| {
                    let Binding::Identifier(id) = parameter.variable().binding() else { unreachable!() };
                    seen.insert(id.sym()).then(|| format!("({index}, v{}.clone())", id.sym().get()))
                }).collect::<Vec<_>>().join(", ");
                format!("runtime::make_mapped_arguments_object(args, callee, &[{aliases}])")
            } else {
                "runtime::make_arguments_object(args, true)".into()
            };
            writeln!(expression, "let v{} = runtime::Binding::new({arguments});", sym.get()).unwrap();
        }
        let emit_param_binds = |expression: &mut String| -> Result<()> {
            for (index, parameter) in parameters.as_ref().iter().enumerate() {
                let val_expr = if let Some(initializer) = parameter.init() {
                    let initializer = compiler.expression(initializer, &scope)?;
                    let initializer = if let Binding::Identifier(id) = parameter.variable().binding()
                        && is_anonymous_function_def(parameter.init().unwrap())
                    {
                        format!("({initializer}).with_function_name({})", compiler.text(id.sym()))
                    } else {
                        initializer
                    };
                    format!("if matches!(arg{index}, Value::Undefined) {{ {initializer} }} else {{ arg{index} }}")
                } else {
                    format!("arg{index}")
                };
                compiler.emit_bind(parameter.variable().binding(), &val_expr, &scope, BindMode::Initialize, expression)?;
            }
            Ok(())
        };
        if generator {
            emit_param_binds(&mut expression)?;
            expression.push_str("let __gen_ch = std::rc::Rc::new(runtime::generator::GeneratorChannel::default());\n");
            expression.push_str("let __gen_ch_body = __gen_ch.clone();\n");
            let spawn_fn = if asynchronous { "spawn_async_generator" } else { "spawn_generator" };
            writeln!(expression, "Ok(runtime::generator::{spawn_fn}(__gen_ch, async move {{").unwrap();
            if self.home_object == Some("home_object") {
                writeln!(expression, "let home_object = home_object.clone();").unwrap();
            }
            for sym in declared.keys() {
                writeln!(expression, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
            if needs_arguments && let Some(sym) = arguments_sym {
                writeln!(expression, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
        } else if asynchronous {
            expression.push_str("Ok(runtime::promise::spawn(async move {\n");
            if needs_arguments && let Some(sym) = arguments_sym {
                writeln!(expression, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
            emit_param_binds(&mut expression)?;
        } else {
            emit_param_binds(&mut expression)?;
        }
        if needs_arguments {
            declared.insert(arguments_sym.unwrap(), true);
        }
        if parameters.has_expressions() {
            // Parameter-initializer closures retain the parameter environment, even
            // when the body declares a var with the same name.
            for symbol in &var_names {
                if declared.contains_key(symbol) {
                    let id = symbol.get();
                    writeln!(expression, "let v{id} = runtime::Binding::new(v{id}.get()?);")
                        .unwrap();
                }
            }
        }
        compiler.record_with_bindings(var_names.iter().copied().chain(lex_names));
        compiler.declare_var_scope(
            var_names,
            body.statements(),
            &declared,
            &mut scope,
            &mut expression,
        )?;
        compiler.statement_list_with_parameters(body.statements(), &mut scope, true, &mut expression, &declared)?;
        expression.push_str("Ok(Value::Undefined)\n");
        if async_body {
            expression.push_str("}))\n");
        }
        expression.push_str("})");
        if !mapped_arguments {
            write!(expression, ".with_function_length({expected_len})").unwrap();
            if asynchronous || generator {
                write!(expression, ".with_function_kind_prototype({asynchronous}, {generator})").unwrap();
            }
        }
        expression.push_str("\n}");
        if compiler.uses_ferric_vm.get() {
            self.uses_ferric_vm.set(true);
        }
        if compiler.vm_needs_parser.get() {
            self.vm_needs_parser.set(true);
        }
        Ok(expression)
    }

    fn precompile_vm_fn(
        &self,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        kind_path: &str,
    ) -> Result<String> {
        let mut params = HashMap::new();
        for (i, p) in parameters.as_ref().iter().enumerate() {
            let Binding::Identifier(id) = p.variable().binding() else {
                return Err("precompiled FerricVM generator requires identifier parameters".into());
            };
            params.insert(id.sym(), i as u16);
        }
        let mut emitter = VmPrecompiler {
            interner: self.interner,
            ops: Vec::new(),
            consts: Vec::new(),
            names: Vec::new(),
            params,
            locals: HashMap::new(),
            captures,
            captured_syms: Vec::new(),
            captured_map: HashMap::new(),
        };
        emitter.compile_items(body.statements())?;
        let u_idx = emitter.add_const("ferric_vm::ConstVal::Undefined".into());
        emitter.ops.push(format!("ferric_vm::Op::LoadConst({u_idx})"));
        emitter.ops.push("ferric_vm::Op::Return".into());

        let captured_exprs: Vec<String> = emitter
            .captured_syms
            .iter()
            .map(|s| format!("v{}.clone()", s.get()))
            .collect();
        let ops_str = emitter.ops.join(", ");
        let consts_str = emitter.consts.join(", ");
        let names_str = emitter.names.join(", ");
        let num_params = parameters.as_ref().len();
        let num_locals = emitter.locals.len();
        let strict = self.strict || body.strict();

        Ok(format!(
            "ferric_vm::make_callable(std::rc::Rc::new(ferric_vm::Bytecode {{ ops: vec![{ops_str}], consts: vec![{consts_str}], names: vec![{names_str}], num_params: {num_params}, num_locals: {num_locals}, kind: {kind_path}, strict: {strict}, source: None, captured_names: vec![] }}), vec![{}])",
            captured_exprs.join(", ")
        ))
    }
}

struct VmPrecompiler<'a> {
    interner: &'a Interner,
    ops: Vec<String>,
    consts: Vec<String>,
    names: Vec<String>,
    params: HashMap<Sym, u16>,
    locals: HashMap<Sym, u16>,
    captures: &'a Locals,
    captured_syms: Vec<Sym>,
    captured_map: HashMap<Sym, u16>,
}

impl<'a> VmPrecompiler<'a> {
    fn add_const(&mut self, c: String) -> u16 {
        let idx = self.consts.len() as u16;
        self.consts.push(c);
        idx
    }

    fn alloc_local(&mut self, sym: Sym) -> u16 {
        if let Some(&idx) = self.locals.get(&sym) {
            return idx;
        }
        let idx = self.locals.len() as u16;
        self.locals.insert(sym, idx);
        idx
    }

    fn compile_items(&mut self, items: &[StatementListItem]) -> Result<()> {
        for item in items {
            match item {
                StatementListItem::Statement(s) => self.compile_stmt(s)?,
                StatementListItem::Declaration(decl) => match decl.as_ref() {
                    Declaration::Lexical(LexicalDeclaration::Let(vars))
                    | Declaration::Lexical(LexicalDeclaration::Const(vars)) => {
                        for v in vars.as_ref() {
                            let Binding::Identifier(id) = v.binding() else {
                                return Err("unsupported destructuring in precompiled FerricVM".into());
                            };
                            let slot = self.alloc_local(id.sym());
                            if let Some(init) = v.init() {
                                self.compile_expr(init)?;
                            } else {
                                let u = self.add_const("ferric_vm::ConstVal::Undefined".into());
                                self.ops.push(format!("ferric_vm::Op::LoadConst({u})"));
                            }
                            self.ops.push(format!("ferric_vm::Op::StoreLocal({slot})"));
                            self.ops.push("ferric_vm::Op::Pop".into());
                        }
                    }
                    _ => return Err("unsupported declaration in precompiled FerricVM".into()),
                },
            }
        }
        Ok(())
    }

    fn compile_stmt(&mut self, stmt: &Statement) -> Result<()> {
        match stmt {
            Statement::Empty => {}
            Statement::Expression(e) => {
                self.compile_expr(e)?;
                self.ops.push("ferric_vm::Op::Pop".into());
            }
            Statement::Block(b) => self.compile_items(b.statement_list().statements())?,
            Statement::Return(r) => {
                if let Some(e) = r.target() {
                    self.compile_expr(e)?;
                } else {
                    let u = self.add_const("ferric_vm::ConstVal::Undefined".into());
                    self.ops.push(format!("ferric_vm::Op::LoadConst({u})"));
                }
                self.ops.push("ferric_vm::Op::Return".into());
            }
            Statement::If(i) => {
                self.compile_expr(i.cond())?;
                let j_false = self.ops.len();
                self.ops.push(String::new());
                self.compile_stmt(i.body())?;
                if let Some(else_node) = i.else_node() {
                    let j_end = self.ops.len();
                    self.ops.push(String::new());
                    let else_pc = self.ops.len();
                    self.ops[j_false] = format!("ferric_vm::Op::JumpIfFalse({else_pc})");
                    self.compile_stmt(else_node)?;
                    let end_pc = self.ops.len();
                    self.ops[j_end] = format!("ferric_vm::Op::Jump({end_pc})");
                } else {
                    let end_pc = self.ops.len();
                    self.ops[j_false] = format!("ferric_vm::Op::JumpIfFalse({end_pc})");
                }
            }
            Statement::WhileLoop(w) => {
                let start_pc = self.ops.len();
                self.compile_expr(w.condition())?;
                let j_exit = self.ops.len();
                self.ops.push(String::new());
                self.compile_stmt(w.body())?;
                self.ops.push(format!("ferric_vm::Op::Jump({start_pc})"));
                let exit_pc = self.ops.len();
                self.ops[j_exit] = format!("ferric_vm::Op::JumpIfFalse({exit_pc})");
            }
            _ => return Err("unsupported statement in precompiled FerricVM".into()),
        }
        Ok(())
    }

    fn compile_expr(&mut self, expr: &Expression) -> Result<()> {
        match expr {
            Expression::Literal(lit) => {
                let c = match lit.kind() {
                    LiteralKind::Undefined => "ferric_vm::ConstVal::Undefined".into(),
                    LiteralKind::Null => "ferric_vm::ConstVal::Null".into(),
                    LiteralKind::Bool(b) => format!("ferric_vm::ConstVal::Bool({b})"),
                    LiteralKind::Num(n) => format!("ferric_vm::ConstVal::Num(f64::from_bits({}))", n.to_bits()),
                    LiteralKind::Int(i) => format!("ferric_vm::ConstVal::Num(f64::from_bits({}))", (*i as f64).to_bits()),
                    LiteralKind::String(s) => {
                        let units: Vec<u16> = self.interner.resolve_expect(*s).utf16().to_vec();
                        format!("ferric_vm::ConstVal::Text(vec!{units:?})")
                    }
                    _ => return Err("unsupported literal in precompiled FerricVM".into()),
                };
                let idx = self.add_const(c);
                self.ops.push(format!("ferric_vm::Op::LoadConst({idx})"));
            }
            Expression::Identifier(id) => {
                let sym = id.sym();
                if let Some(&slot) = self.locals.get(&sym) {
                    self.ops.push(format!("ferric_vm::Op::LoadLocal({slot})"));
                } else if let Some(&slot) = self.params.get(&sym) {
                    self.ops.push(format!("ferric_vm::Op::LoadParam({slot})"));
                } else if self.captures.contains_key(&sym) {
                    let slot = if let Some(&s) = self.captured_map.get(&sym) {
                        s
                    } else {
                        let s = self.captured_syms.len() as u16;
                        self.captured_syms.push(sym);
                        self.captured_map.insert(sym, s);
                        s
                    };
                    self.ops.push(format!("ferric_vm::Op::LoadBinding({slot})"));
                } else {
                    let units: Vec<u16> = self.interner.resolve_expect(sym).utf16().to_vec();
                    let idx = self.names.len() as u16;
                    self.names.push(format!("vec!{units:?}"));
                    self.ops.push(format!("ferric_vm::Op::LoadGlobal({idx})"));
                }
            }
            Expression::Parenthesized(p) => self.compile_expr(p.expression())?,
            Expression::Unary(unary) if unary.op() == UnaryOp::Delete => {
                match unwrap_parens_expr(unary.target()) {
                    Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
                        self.compile_expr(property.target())?;
                        match property.field() {
                            PropertyAccessField::Const(name) => {
                                let units = self.interner.resolve_expect(name.sym()).utf16();
                                let slot = self.add_const(format!("ferric_vm::ConstVal::Text(vec!{units:?})"));
                                self.ops.push(format!("ferric_vm::Op::LoadConst({slot})"));
                            }
                            PropertyAccessField::Expr(key) => self.compile_expr(key)?,
                        }
                        self.ops.push("ferric_vm::Op::DeleteElem".into());
                    }
                    Expression::Identifier(_) | Expression::Optional(_) | Expression::PropertyAccess(_) =>
                        return Err("unsupported delete reference in precompiled FerricVM".into()),
                    target => {
                        self.compile_expr(target)?;
                        self.ops.push("ferric_vm::Op::Pop".into());
                        let slot = self.add_const("ferric_vm::ConstVal::Bool(true)".into());
                        self.ops.push(format!("ferric_vm::Op::LoadConst({slot})"));
                    }
                }
            }
            Expression::Binary(b) => {
                self.compile_expr(b.lhs())?;
                self.compile_expr(b.rhs())?;
                let op = match b.op() {
                    BinaryOp::Arithmetic(ArithmeticOp::Add) => "ferric_vm::Op::Add",
                    BinaryOp::Arithmetic(ArithmeticOp::Sub) => "ferric_vm::Op::Sub",
                    BinaryOp::Arithmetic(ArithmeticOp::Mul) => "ferric_vm::Op::Mul",
                    BinaryOp::Arithmetic(ArithmeticOp::Div) => "ferric_vm::Op::Div",
                    BinaryOp::Arithmetic(ArithmeticOp::Mod) => "ferric_vm::Op::Mod",
                    BinaryOp::Relational(RelationalOp::LessThan) => "ferric_vm::Op::Lt",
                    BinaryOp::Relational(RelationalOp::LessThanOrEqual) => "ferric_vm::Op::Le",
                    BinaryOp::Relational(RelationalOp::GreaterThan) => "ferric_vm::Op::Gt",
                    BinaryOp::Relational(RelationalOp::GreaterThanOrEqual) => "ferric_vm::Op::Ge",
                    BinaryOp::Relational(RelationalOp::StrictEqual) => "ferric_vm::Op::StrictEq",
                    BinaryOp::Relational(RelationalOp::Equal) => "ferric_vm::Op::Eq",
                    BinaryOp::Relational(RelationalOp::NotEqual) => "ferric_vm::Op::Ne",
                    BinaryOp::Relational(RelationalOp::StrictNotEqual) => "ferric_vm::Op::StrictNe",
                    _ => return Err("unsupported binary op in precompiled FerricVM".into()),
                };
                self.ops.push(op.into());
            }
            Expression::Assign(a) => {
                let AssignTarget::Identifier(id) = a.lhs() else {
                    return Err("unsupported assign in precompiled FerricVM".into());
                };
                if a.op() != AssignOp::Assign {
                    return Err("unsupported compound assign in precompiled FerricVM".into());
                }
                self.compile_expr(a.rhs())?;
                let slot = self.alloc_local(id.sym());
                self.ops.push(format!("ferric_vm::Op::StoreLocal({slot})"));
            }
            Expression::Yield(y) => {
                if let Some(t) = y.target() {
                    self.compile_expr(t)?;
                } else {
                    let u = self.add_const("ferric_vm::ConstVal::Undefined".into());
                    self.ops.push(format!("ferric_vm::Op::LoadConst({u})"));
                }
                self.ops.push("ferric_vm::Op::Yield".into());
            }
            Expression::Await(a) => {
                self.compile_expr(a.target())?;
                self.ops.push("ferric_vm::Op::Await".into());
            }
            _ => return Err("unsupported expression in precompiled FerricVM".into()),
        }
        Ok(())
    }
}

fn dynamic_function_kind(name: &str) -> Option<&'static str> {
    match name {
        "Function" => Some("ferric_vm::FunctionKind::Normal"),
        "AsyncFunction" => Some("ferric_vm::FunctionKind::Async"),
        "GeneratorFunction" => Some("ferric_vm::FunctionKind::Generator"),
        "AsyncGeneratorFunction" => Some("ferric_vm::FunctionKind::AsyncGenerator"),
        _ => None,
    }
}

fn number(value: f64) -> String {
    format!("Value::Number(f64::from_bits({}))", value.to_bits())
}

fn at(expr: &Expression, reason: &str) -> String {
    let start = expr.span().start();
    format!(
        "line {}, col {}: {reason}",
        start.line_number(),
        start.column_number()
    )
}

fn compound_assignment_code(op: BinaryOp, read: &str, rhs: &str, write: &str) -> Option<String> {
    if matches!(op, BinaryOp::Logical(_)) {
        binary_code(op, read, &format!("{{ let _value = {rhs}; {write} }}"))
    } else {
        let value = binary_code(op, read, rhs)?;
        Some(format!("let _value = {value}; {write}"))
    }
}

fn binary_code(op: BinaryOp, left: &str, right: &str) -> Option<String> {
    let order =
        |predicate| format!("runtime::compare(&({left}), &({right}), |order| order.{predicate}())?");
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Add) => format!("runtime::add({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Sub) => format!("runtime::sub({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Mul) => format!("runtime::mul({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Div) => format!("runtime::div({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Mod) => format!("runtime::rem({left}, {right})?"),
        BinaryOp::Arithmetic(ArithmeticOp::Exp) => format!("runtime::exp({left}, {right})?"),
        BinaryOp::Bitwise(bit_op) => {
            use boa_ast::expression::operator::binary::BitwiseOp;
            let op_id = match bit_op {
                BitwiseOp::And => 0,
                BitwiseOp::Or => 1,
                BitwiseOp::Xor => 2,
                BitwiseOp::Shl => 3,
                BitwiseOp::Shr => 4,
                BitwiseOp::UShr => 5,
            };
            format!("runtime::bit_op({op_id}, {left}, {right})?")
        }
        BinaryOp::Relational(RelationalOp::LessThan) => order("is_lt"),
        BinaryOp::Relational(RelationalOp::LessThanOrEqual) => order("is_le"),
        BinaryOp::Relational(RelationalOp::GreaterThan) => order("is_gt"),
        BinaryOp::Relational(RelationalOp::GreaterThanOrEqual) => order("is_ge"),
        BinaryOp::Relational(RelationalOp::StrictEqual) => {
            format!("Value::Bool(({left}).equals(&({right})))")
        }
        BinaryOp::Relational(RelationalOp::Equal) => {
            format!("Value::Bool(runtime::loose_equal(&({left}), &({right}))?)")
        }
        BinaryOp::Relational(RelationalOp::NotEqual) => {
            format!("Value::Bool(!runtime::loose_equal(&({left}), &({right}))?)")
        }
        BinaryOp::Relational(RelationalOp::StrictNotEqual) => {
            format!("Value::Bool(!({left}).equals(&({right})))")
        }
        BinaryOp::Relational(RelationalOp::InstanceOf) => {
            format!("runtime::instance_of({left}, {right})?")
        }
        BinaryOp::Relational(RelationalOp::In) => {
            format!("runtime::has_property({left}, {right})?")
        }
        BinaryOp::Logical(LogicalOp::And) => {
            format!("{{ let left = {left}; if left.truthy() {{ {right} }} else {{ left }} }}")
        }
        BinaryOp::Logical(LogicalOp::Or) => {
            format!("{{ let left = {left}; if left.truthy() {{ left }} else {{ {right} }} }}")
        }
        BinaryOp::Logical(LogicalOp::Coalesce) => {
            format!("{{ let left = {left}; if matches!(left, Value::Undefined | Value::Null) {{ {right} }} else {{ left }} }}")
        }
        _ => return None,
    })
}

fn arithmetic(op: ArithmeticOp) -> Option<&'static str> {
    Some(match op {
        ArithmeticOp::Add => "+",
        ArithmeticOp::Sub => "-",
        ArithmeticOp::Mul => "*",
        ArithmeticOp::Div => "/",
        ArithmeticOp::Mod => "%",
        _ => return None,
    })
}

fn numeric_comparison(op: RelationalOp) -> Option<&'static str> {
    Some(match op {
        RelationalOp::StrictEqual => "==",
        RelationalOp::StrictNotEqual => "!=",
        RelationalOp::LessThan => "<",
        RelationalOp::LessThanOrEqual => "<=",
        RelationalOp::GreaterThan => ">",
        RelationalOp::GreaterThanOrEqual => ">=",
        _ => return None,
    })
}

fn is_anonymous_function_def(expr: &Expression) -> bool {
    match unwrap_parens_expr(expr) {
        Expression::ArrowFunction(_) | Expression::AsyncArrowFunction(_) => true,
        Expression::FunctionExpression(f) => f.name().is_none(),
        Expression::AsyncFunctionExpression(f) => f.name().is_none(),
        Expression::GeneratorExpression(f) => f.name().is_none(),
        Expression::AsyncGeneratorExpression(f) => f.name().is_none(),
        Expression::ClassExpression(c) => c.name().is_none(),
        _ => false,
    }
}

fn unwrap_parens_expr(mut expr: &Expression) -> &Expression {
    while let Expression::Parenthesized(inner) = expr {
        expr = inner.expression();
    }
    expr
}

impl Compiler<'_> {
    fn string_concat_parts<'a>(&self, expr: &'a Expression) -> Option<Vec<&'a Expression>> {
        self.string_concat_parts_min(expr, 3)
    }

    fn string_concat_parts_min<'a>(
        &self,
        expr: &'a Expression,
        min_parts: usize,
    ) -> Option<Vec<&'a Expression>> {
        let mut parts = Vec::new();
        let mut has_string = false;
        fn collect<'a>(
            compiler: &Compiler,
            e: &'a Expression,
            parts: &mut Vec<&'a Expression>,
            has_string: &mut bool,
        ) -> bool {
            let u = unwrap_parens_expr(e);
            if let Expression::Binary(bin) = u
                && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
            {
                return collect(compiler, bin.lhs(), parts, has_string)
                    && collect(compiler, bin.rhs(), parts, has_string);
            }
            if compiler.facts.expression(u) == Fact::String {
                *has_string = true;
            }
            parts.push(u);
            true
        }
        collect(self, expr, &mut parts, &mut has_string);
        if has_string && parts.len() >= min_parts {
            Some(parts)
        } else {
            None
        }
    }
}

fn contains_assign_to(stmt: &Statement, target_sym: Sym) -> bool {
    use boa_ast::visitor::{VisitWith, Visitor};
    use std::ops::ControlFlow;
    struct Finder(Sym);
    impl<'a> Visitor<'a> for Finder {
        type BreakTy = ();
        fn visit_assign(
            &mut self,
            assign: &'a boa_ast::expression::operator::assign::Assign,
        ) -> ControlFlow<Self::BreakTy> {
            if let AssignTarget::Identifier(id) = assign.lhs()
                && id.sym() == self.0
            {
                return ControlFlow::Break(());
            }
            assign.visit_with(self)
        }
    }
    stmt.visit_with(&mut Finder(target_sym)).is_break()
}

fn bitwise_helper(op: boa_ast::expression::operator::binary::BitwiseOp) -> &'static str {
    use boa_ast::expression::operator::binary::BitwiseOp;
    match op {
        BitwiseOp::And => "bit_and",
        BitwiseOp::Or => "bit_or",
        BitwiseOp::Xor => "bit_xor",
        BitwiseOp::Shl => "shl",
        BitwiseOp::Shr => "shr",
        BitwiseOp::UShr => "ushr",
    }
}

fn compound_to_binary(op: AssignOp) -> Option<BinaryOp> {
    use boa_ast::expression::operator::binary::BitwiseOp;
    Some(match op {
        AssignOp::Add => BinaryOp::Arithmetic(ArithmeticOp::Add),
        AssignOp::Sub => BinaryOp::Arithmetic(ArithmeticOp::Sub),
        AssignOp::Mul => BinaryOp::Arithmetic(ArithmeticOp::Mul),
        AssignOp::Div => BinaryOp::Arithmetic(ArithmeticOp::Div),
        AssignOp::Mod => BinaryOp::Arithmetic(ArithmeticOp::Mod),
        AssignOp::Exp => BinaryOp::Arithmetic(ArithmeticOp::Exp),
        AssignOp::And => BinaryOp::Bitwise(BitwiseOp::And),
        AssignOp::Or => BinaryOp::Bitwise(BitwiseOp::Or),
        AssignOp::Xor => BinaryOp::Bitwise(BitwiseOp::Xor),
        AssignOp::Shl => BinaryOp::Bitwise(BitwiseOp::Shl),
        AssignOp::Shr => BinaryOp::Bitwise(BitwiseOp::Shr),
        AssignOp::Ushr => BinaryOp::Bitwise(BitwiseOp::UShr),
        AssignOp::BoolAnd => BinaryOp::Logical(LogicalOp::And),
        AssignOp::BoolOr => BinaryOp::Logical(LogicalOp::Or),
        AssignOp::Coalesce => BinaryOp::Logical(LogicalOp::Coalesce),
        _ => return None,
    })
}

fn int_compound_code(op: BinaryOp, lhs: &str, rhs: &str) -> Option<String> {
    use boa_ast::expression::operator::binary::BitwiseOp;
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Add) => format!("{lhs}.wrapping_add({rhs})"),
        BinaryOp::Arithmetic(ArithmeticOp::Sub) => format!("{lhs}.wrapping_sub({rhs})"),
        BinaryOp::Arithmetic(ArithmeticOp::Mul) => format!("{lhs}.wrapping_mul({rhs})"),
        BinaryOp::Arithmetic(ArithmeticOp::Mod) => {
            format!("{{ let _lhs = {lhs}; let _rhs = {rhs}; if _rhs == 0 {{ 0 }} else {{ _lhs % _rhs }} }}")
        }
        BinaryOp::Bitwise(BitwiseOp::And) => format!("((({lhs} as i32) & ({rhs} as i32)) as i64)"),
        BinaryOp::Bitwise(BitwiseOp::Or) => format!("((({lhs} as i32) | ({rhs} as i32)) as i64)"),
        BinaryOp::Bitwise(BitwiseOp::Xor) => format!("((({lhs} as i32) ^ ({rhs} as i32)) as i64)"),
        BinaryOp::Bitwise(BitwiseOp::Shl) => {
            format!("((({lhs} as i32).wrapping_shl(({rhs} as u32) & 31)) as i64)")
        }
        BinaryOp::Bitwise(BitwiseOp::Shr) => {
            format!("((({lhs} as i32).wrapping_shr(({rhs} as u32) & 31)) as i64)")
        }
        BinaryOp::Bitwise(BitwiseOp::UShr) => {
            format!("((({lhs} as u32).wrapping_shr(({rhs} as u32) & 31)) as i64)")
        }
        _ => return None,
    })
}

fn numeric_compound_code(op: BinaryOp, lhs: &str, rhs: &str) -> Option<String> {
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Exp) => format!("runtime::number_pow({lhs}, {rhs})"),
        BinaryOp::Arithmetic(a) => format!("({lhs} {} {rhs})", arithmetic(a)?),
        BinaryOp::Bitwise(b) => format!("runtime::{}({lhs}, {rhs})", bitwise_helper(b)),
        _ => return None,
    })
}

fn array_ctor_single_arg(expr: &Expression, intrinsics: Intrinsics) -> Option<&Expression> {
    match unwrap_parens_expr(expr) {
        Expression::New(new_expr) => {
            let call = new_expr.call();
            if let Expression::Identifier(ctor) = call.function()
                && Some(ctor.sym()) == intrinsics.array
                && let [arg] = call.args()
            {
                return Some(arg);
            }
            None
        }
        Expression::Call(call) => {
            if let Expression::Identifier(ctor) = call.function()
                && Some(ctor.sym()) == intrinsics.array
                && let [arg] = call.args()
            {
                return Some(arg);
            }
            None
        }
        _ => None,
    }
}

fn math_call(method: &str, args: &[String]) -> Option<String> {
    Some(match (method, args) {
        ("abs", [a]) => format!("Value::Number(({a}).number()?.abs())"),
        ("floor", [a]) => format!("Value::Number(({a}).number()?.floor())"),
        ("ceil", [a]) => format!("Value::Number(({a}).number()?.ceil())"),
        ("trunc", [a]) => format!("Value::Number(({a}).number()?.trunc())"),
        ("round", [a]) => format!("Value::Number(runtime::number_round(({a}).number()?))"),
        ("sqrt", [a]) => format!("Value::Number(({a}).number()?.sqrt())"),
        ("imul", [a, b]) => format!(
            "Value::Number(f64::from(runtime::to_i32(({a}).number()?).wrapping_mul(runtime::to_i32(({b}).number()?))))"
        ),
        _ => return None,
    })
}
