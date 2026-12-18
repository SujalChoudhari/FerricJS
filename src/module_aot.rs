use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use boa_ast::{
    Declaration, ModuleItem, Statement, StatementListItem,
    declaration::{
        ExportDeclaration, ExportEntry, ImportName, LexicalDeclaration, ReExportImportName,
    },
    expression::{ImportCall, ImportPhase, literal::LiteralKind},
    operations::{ContainsSymbol, bound_names, contains, var_declared_names},
    scope::Scope,
    visitor::{VisitWith, Visitor},
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

use crate::dynamic_aot::{self, ModuleStatement};
use crate::packaging::ModuleSource;

type Result<T> = std::result::Result<T, String>;
type ExportName = Vec<u16>;

enum Export {
    Local(Sym),
    Indirect(Import),
}

enum Import {
    Named(usize, ExportName),
    Namespace(usize),
}

struct Plan {
    interner: Interner,
    statements: Vec<ModuleStatement>,
    dependencies: Vec<usize>,
    has_await: bool,
    has_dynamic: bool,
    literal_imports: Vec<(String, usize)>,
    local: BTreeMap<Sym, (usize, bool)>,
    var_symbols: BTreeSet<Sym>,
    imports: BTreeMap<Sym, Import>,
    exports: HashMap<ExportName, Export>,
    stars: Vec<usize>,
    namespace: usize,
}

#[derive(Default)]
struct DynamicRequests {
    present: bool,
    literals: BTreeSet<Sym>,
}

impl Visitor<'_> for DynamicRequests {
    type BreakTy = std::convert::Infallible;

    fn visit_import_call(&mut self, call: &ImportCall) -> ControlFlow<Self::BreakTy> {
        if call.phase() == ImportPhase::Evaluation {
            self.present = true;
            let mut specifier = call.specifier();
            while let boa_ast::Expression::Parenthesized(inner) = specifier {
                specifier = inner.expression();
            }
            if let boa_ast::Expression::Literal(literal) = specifier
                && let LiteralKind::String(symbol) = literal.kind()
            {
                self.literals.insert(*symbol);
            }
        }
        call.visit_with(self)
    }
}

pub fn literal_dynamic_requests(
    path: &Path,
    source: &str,
    source_type: ferricjs::SourceType,
) -> Result<Vec<String>> {
    dynamic_requests(path, source, source_type).map(|(_, literals)| literals)
}

pub fn dynamic_requests(
    path: &Path,
    source: &str,
    source_type: ferricjs::SourceType,
) -> Result<(bool, Vec<String>)> {
    let mut interner = Interner::default();
    let mut parser = Parser::new(Source::from_bytes(source).with_path(path));
    let mut requests = DynamicRequests::default();
    let scope = Scope::new_global();
    match source_type {
        ferricjs::SourceType::Script => parser.parse_script(&scope, &mut interner)
            .map(|script| script.visit_with(&mut requests)),
        ferricjs::SourceType::Module => parser.parse_module(&scope, &mut interner)
            .map(|module| module.visit_with(&mut requests)),
    }.map_err(|error| error.to_string())?;
    Ok((requests.present, requests.literals.into_iter().filter_map(|symbol| {
        interner.resolve_expect(symbol).utf8().map(str::to_owned)
    }).collect()))
}

fn name(interner: &Interner, symbol: Sym) -> ExportName {
    interner.resolve_expect(symbol).utf16().to_vec()
}

fn parse_plan(
    path: &Path,
    source: &str,
    paths: &HashMap<PathBuf, usize>,
    next_slot: &mut usize,
) -> Result<Plan> {
    let mut parser = Parser::new(Source::from_bytes(source).with_path(path));
    let mut interner = Interner::default();
    let module = parser
        .parse_module(&Scope::new_global(), &mut interner)
        .map_err(|error| error.to_string())?;
    let locals = module.items();
    let mut requests = DynamicRequests::default();
    let _ = module.visit_with(&mut requests);

    let resolve = |symbol: Sym| {
        let text = interner.resolve_expect(symbol);
        let specifier = text.utf8().ok_or("module specifier must be Unicode text")?;
        if !specifier.starts_with("./") && !specifier.starts_with("../") {
            return Err(format!(
                "native modules require relative source imports; got {specifier:?}"
            ));
        }
        let path = path
            .with_file_name(specifier)
            .canonicalize()
            .map_err(|error| format!("{specifier}: {error}"))?;
        paths
            .get(&path)
            .copied()
            .ok_or_else(|| format!("module {specifier:?} is missing from the build graph"))
    };

    let literal_imports = requests.literals.into_iter().filter_map(|symbol| {
        let path = interner.resolve_expect(symbol).utf8()?.to_owned();
        Some((path, resolve(symbol).ok()?))
    }).collect();
    let dependencies = locals
        .requests()
        .into_iter()
        .map(resolve)
        .collect::<Result<_>>()?;
    let mut imports = BTreeMap::new();
    for import in locals.import_entries() {
        let target = resolve(import.module_request())?;
        let binding = match import.import_name() {
            ImportName::Name(imported) => Import::Named(target, name(&interner, imported)),
            ImportName::Namespace => Import::Namespace(target),
        };
        imports.insert(import.local_name().sym(), binding);
    }

    let mut exports = HashMap::new();
    let mut stars = Vec::new();
    for export in locals.export_entries() {
        match export {
            ExportEntry::Ordinary(export) => {
                exports.insert(
                    name(&interner, export.export_name()),
                    Export::Local(export.local_name()),
                );
            }
            ExportEntry::ReExport(export) => {
                let target = resolve(export.module_request())?;
                let binding = match export.import_name() {
                    ReExportImportName::Name(imported) => {
                        Import::Named(target, name(&interner, imported))
                    }
                    ReExportImportName::Star => Import::Namespace(target),
                };
                exports.insert(
                    name(&interner, export.export_name()),
                    Export::Indirect(binding),
                );
            }
            ExportEntry::StarReExport { module_request, .. } => {
                stars.push(resolve(module_request)?)
            }
        }
    }

    let mut statements = Vec::new();
    let mut local = BTreeMap::new();
    let mut slot = |symbol, mutable| {
        local.insert(symbol, (*next_slot, mutable));
        *next_slot += 1;
    };
    for item in locals.items() {
        let item = match item {
            ModuleItem::ImportDeclaration(_) => continue,
            ModuleItem::StatementListItem(item) => item.clone(),
            ModuleItem::ExportDeclaration(export) => match export.as_ref() {
                ExportDeclaration::List(_) | ExportDeclaration::ReExport { .. } => continue,
                ExportDeclaration::Declaration(declaration) => {
                    StatementListItem::Declaration(declaration.clone().into())
                }
                ExportDeclaration::DefaultFunctionDeclaration(function) => {
                    StatementListItem::Declaration(
                        Declaration::FunctionDeclaration(function.clone()).into(),
                    )
                }
                ExportDeclaration::DefaultGeneratorDeclaration(function) => {
                    StatementListItem::Declaration(
                        Declaration::GeneratorDeclaration(function.clone()).into(),
                    )
                }
                ExportDeclaration::DefaultAsyncFunctionDeclaration(function) => {
                    StatementListItem::Declaration(
                        Declaration::AsyncFunctionDeclaration(function.clone()).into(),
                    )
                }
                ExportDeclaration::DefaultAsyncGeneratorDeclaration(function) => {
                    StatementListItem::Declaration(
                        Declaration::AsyncGeneratorDeclaration(function.clone()).into(),
                    )
                }
                ExportDeclaration::DefaultClassDeclaration(class) => {
                    StatementListItem::Declaration(
                        Declaration::ClassDeclaration(class.clone()).into(),
                    )
                }
                ExportDeclaration::DefaultAssignmentExpression(expression) => {
                    slot(Sym::DEFAULT_EXPORT, false);
                    statements.push(ModuleStatement::Default(expression.clone()));
                    continue;
                }
                ExportDeclaration::VarStatement(declaration) => {
                    StatementListItem::Statement(Statement::Var(declaration.clone()).into())
                }
            },
        };
        if let StatementListItem::Declaration(declaration) = &item {
            let mutable = match declaration.as_ref() {
                Declaration::Lexical(LexicalDeclaration::Const(_) | LexicalDeclaration::Using(_) | LexicalDeclaration::AwaitUsing(_)) => false,
                Declaration::Lexical(LexicalDeclaration::Let(_))
                | Declaration::FunctionDeclaration(_)
                | Declaration::GeneratorDeclaration(_)
                | Declaration::AsyncFunctionDeclaration(_)
                | Declaration::AsyncGeneratorDeclaration(_)
                | Declaration::ClassDeclaration(_) => true,
            };
            for symbol in bound_names(declaration.as_ref()) {
                slot(symbol, mutable);
            }
        }
        statements.push(ModuleStatement::Item(item));
    }
    let var_symbols: BTreeSet<_> = var_declared_names(&module).into_iter().collect();
    for &symbol in &var_symbols {
        slot(symbol, true);
    }
    let namespace = *next_slot;
    *next_slot += 1;
    Ok(Plan {
        interner,
        statements,
        dependencies,
        has_await: contains(&module, ContainsSymbol::AwaitExpression),
        has_dynamic: requests.present,
        literal_imports,
        local,
        var_symbols,
        imports,
        exports,
        stars,
        namespace,
    })
}

#[derive(Copy, Clone, PartialEq)]
enum Resolution {
    Missing,
    Binding(usize),
    Ambiguous,
}

fn resolve_import(
    plans: &[Plan],
    import: &Import,
    seen: &mut HashSet<(usize, ExportName)>,
) -> Result<Resolution> {
    match import {
        Import::Named(dependency, name) => resolve_export(plans, *dependency, name, seen),
        Import::Namespace(dependency) => Ok(Resolution::Binding(plans[*dependency].namespace)),
    }
}

fn resolve_export(
    plans: &[Plan],
    index: usize,
    name: &ExportName,
    seen: &mut HashSet<(usize, ExportName)>,
) -> Result<Resolution> {
    if !seen.insert((index, name.clone())) {
        return Ok(Resolution::Missing);
    }
    let module = &plans[index];
    match module.exports.get(name) {
        Some(Export::Local(symbol)) => {
            if let Some(&(slot, _)) = module.local.get(symbol) {
                return Ok(Resolution::Binding(slot));
            }
            if let Some(import) = module.imports.get(symbol) {
                return resolve_import(plans, import, seen);
            }
            Err("module export refers to an unknown binding".into())
        }
        Some(Export::Indirect(import)) => resolve_import(plans, import, seen),
        None => {
            if *name == "default".encode_utf16().collect::<Vec<_>>() {
                return Ok(Resolution::Missing);
            }
            let mut resolved = Resolution::Missing;
            for &other in &module.stars {
                let current = resolve_export(plans, other, name, seen)?;
                if current == Resolution::Missing {
                    continue;
                }
                if current == Resolution::Ambiguous
                    || (resolved != Resolution::Missing && resolved != current)
                {
                    return Ok(Resolution::Ambiguous);
                }
                resolved = current;
            }
            Ok(resolved)
        }
    }
}

fn export_names(
    plans: &[Plan],
    index: usize,
    visited: &mut HashSet<usize>,
    names: &mut BTreeSet<ExportName>,
    include_default: bool,
) {
    if !visited.insert(index) {
        return;
    }
    let default = "default".encode_utf16().collect::<Vec<_>>();
    names.extend(
        plans[index]
            .exports
            .keys()
            .filter(|name| include_default || **name != default)
            .cloned(),
    );
    for &other in &plans[index].stars {
        export_names(plans, other, visited, names, false);
    }
}

fn evaluation_order(plans: &[Plan], index: usize, visited: &mut [bool], order: &mut Vec<usize>) {
    if std::mem::replace(&mut visited[index], true) {
        return;
    }
    for &dependency in &plans[index].dependencies {
        evaluation_order(plans, dependency, visited, order);
    }
    order.push(index);
}

#[allow(dead_code)]
pub fn lower(entry: &Path, sources: &[ModuleSource], test_scripts: &[String]) -> Result<String> {
    Ok(lower_with_vm(entry, sources, test_scripts, false, false)?.rust)
}

pub fn lower_with_vm(
    entry: &Path,
    sources: &[ModuleSource],
    test_scripts: &[String],
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
) -> Result<dynamic_aot::LoweredScript> {
    let graph = lower_graph(
        entry, sources, test_scripts, allow_ferric_vm, force_ferric_vm, None,
    )?;
    let mut rust = String::from(dynamic_aot::RUST_PREAMBLE);
    if graph.uses_ferric_vm {
        rust.push_str("mod ferric_vm;\n");
    }
    rust.push_str(&graph.rust);
    rust.push_str(if test_scripts.is_empty() { dynamic_aot::RUST_MAIN } else { dynamic_aot::TEST_MAIN });
    Ok(dynamic_aot::LoweredScript { rust, ..graph })
}

pub fn lower_script_graph(
    entry: &Path,
    sources: &[ModuleSource],
    requests: &[String],
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
) -> Result<dynamic_aot::LoweredScript> {
    lower_graph(entry, sources, &[], allow_ferric_vm, force_ferric_vm, Some(requests))
}

fn lower_graph(
    entry: &Path,
    sources: &[ModuleSource],
    test_scripts: &[String],
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    script_requests: Option<&[String]>,
) -> Result<dynamic_aot::LoweredScript> {
    let mut paths = HashMap::new();
    for (index, module) in sources.iter().enumerate() {
        let path = &module.path;
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if paths.insert(canonical, index).is_some() {
            return Err("module graph has conflicting source paths".into());
        }
    }
    let script_index = script_requests.map(|_| sources.len());
    let entry_index = match script_index {
        Some(index) => index,
        None => paths.get(entry).copied().ok_or("entry module is missing")?,
    };
    let sources: Vec<_> = sources.iter()
        .map(|module| (module.path.as_path(), module.source.as_deref().map_err(String::as_str)))
        .chain(script_index.map(|_| (entry, Ok(""))))
        .collect();
    let mut next_slot = 0;
    let mut failures = vec![None; sources.len()];
    let mut plans = Vec::with_capacity(sources.len());
    for (index, (path, source)) in sources.iter().enumerate() {
        let plan = match source.map_err(str::to_owned)
            .and_then(|source| parse_plan(path, source, &paths, &mut next_slot))
        {
            Ok(plan) => plan,
            Err(reason) => {
                failures[index] = Some(reason);
                parse_plan(path, "", &paths, &mut next_slot)?
            }
        };
        plans.push(plan);
    }
    if let Some(requests) = script_requests {
        plans[entry_index].literal_imports = requests.iter().filter_map(|request| {
            let path = entry.with_file_name(request).canonicalize().ok()?;
            Some((request.clone(), *paths.get(&path)?))
        }).collect();
    }
    let mut order = Vec::new();
    let mut required = vec![false; plans.len()];
    evaluation_order(&plans, entry_index, &mut required, &mut order);

    let mut uses_ferric_vm = force_ferric_vm;
    let mut vm_needs_parser = force_ferric_vm;
    let mut modules_out = String::new();
    let prelude = if test_scripts.is_empty() {
        None
    } else {
        Some(dynamic_aot::lower_test_prelude(test_scripts)?)
    };
    if let Some(prelude) = &prelude {
        writeln!(modules_out, "fn test_prelude() -> JsResult<Vec<runtime::Binding>> {{\n{}\n}}", prelude.rust).unwrap();
    }
    let globals = prelude.as_ref().map(|prelude| prelude.bindings.as_slice());
    for (index, module) in plans.iter().enumerate() {
        if script_index == Some(index) {
            continue;
        }
        let lowered = (|| {
            if let Some(reason) = &failures[index] {
                return Err(reason.clone());
            }
            let mut bindings = module
                .local
                .iter()
                .map(|(&sym, &(slot, mutable))| (sym, slot, mutable))
                .collect::<Vec<_>>();
            for (&symbol, import) in &module.imports {
                let Resolution::Binding(slot) = resolve_import(&plans, import, &mut HashSet::new())?
                else {
                    return Err(format!(
                        "unresolved module import {:?}",
                        module.interner.resolve_expect(symbol).utf8()
                    ));
                };
                bindings.push((symbol, slot, false));
            }
            for (name, export) in &module.exports {
                if matches!(export, Export::Indirect(_))
                    && !matches!(resolve_export(&plans, index, name, &mut HashSet::new())?, Resolution::Binding(_))
                {
                    return Err(format!("unresolved module re-export {:?}", String::from_utf16_lossy(name)));
                }
            }
            dynamic_aot::lower_module_body_with_vm(
                &module.interner,
                &module.statements,
                &bindings,
                globals,
                module.has_await,
                index,
                allow_ferric_vm,
                force_ferric_vm,
            )
        })();
        let lowered = match lowered {
            Ok(lowered) => lowered,
            Err(reason) => {
                let reason = format!("{}: {reason}", sources[index].0.display());
                if required[index] {
                    return Err(reason);
                }
                failures[index] = Some(reason);
                continue;
            }
        };
        uses_ferric_vm |= lowered.uses_ferric_vm;
        vm_needs_parser |= lowered.vm_needs_parser;
        let initialize = lowered.initialize;
        let evaluate = lowered.evaluate;
        writeln!(modules_out, "fn init{index}(bindings: &[runtime::Binding], globals: &[runtime::Binding]) -> JsResult<()> {{\n{initialize}\nOk(())\n}}")
            .unwrap();
        if module.has_await {
            writeln!(modules_out, "fn eval{index}(bindings: std::rc::Rc<[runtime::Binding]>, globals: std::rc::Rc<[runtime::Binding]>) -> Value {{\nruntime::promise::spawn(async move {{\n{evaluate}\nOk(Value::Undefined)\n}})\n}}").unwrap();
        } else {
            writeln!(modules_out, "fn eval{index}(bindings: &[runtime::Binding], globals: &[runtime::Binding]) -> JsResult<()> {{\n{evaluate}\nOk(())\n}}").unwrap();
        }
    }
    let mut output = modules_out;
    let uses_dynamic = script_requests.is_some() || plans.iter().any(|module| module.has_dynamic);
    if uses_dynamic {
        order.extend((0..plans.len()).filter(|&index| !required[index]));
    }
    let function = if script_requests.is_some() { "install_script_modules" } else { "run" };
    writeln!(output, "fn {function}() -> JsResult<Value> {{").unwrap();
    if uses_ferric_vm {
        output.push_str("runtime::modules::set_runtime_loader(ferric_vm::import_runtime_module);\n");
        if force_ferric_vm && script_requests.is_none() {
            output.push_str("ferric_vm::install_globals()?;\n");
        }
    }
    writeln!(output, "let bindings: Vec<_> = (0..{next_slot}).map(|_| runtime::Binding::uninitialized()).collect();").unwrap();
    if prelude.is_some() {
        output.push_str("let globals = test_prelude()?;\n");
    } else {
        output.push_str("let globals = [];\n");
    }
    for &index in &order {
        let mut names = BTreeSet::new();
        export_names(&plans, index, &mut HashSet::new(), &mut names, true);
        writeln!(
            output,
            "bindings[{}].initialize(Value::namespace(vec![",
            plans[index].namespace
        )
        .unwrap();
        for name in names {
            if let Resolution::Binding(slot) =
                resolve_export(&plans, index, &name, &mut HashSet::new())?
            {
                writeln!(
                    output,
                    "(runtime::JsText::Static(&{name:?}), bindings[{slot}].clone()),"
                )
                .unwrap();
            }
        }
        output.push_str("]));\n");
    }
    for index in &order {
        for symbol in &plans[*index].var_symbols {
            let (slot, _) = plans[*index].local[symbol];
            writeln!(output, "bindings[{slot}].initialize(Value::Undefined);").unwrap();
        }
    }
    for index in &order {
        if failures[*index].is_none() && script_index != Some(*index) {
            writeln!(output, "init{index}(&bindings, &globals)?;").unwrap();
        }
    }
    if uses_dynamic || order.iter().any(|&index| plans[index].has_await) {
        output.push_str("runtime::modules::evaluate(&[\n");
        for (index, module) in plans.iter().enumerate() {
            let body = if script_index == Some(index) {
                "Script".to_owned()
            } else if let Some(reason) = &failures[index] {
                format!("Error({reason:?})")
            } else if module.has_await {
                format!("Async(eval{index})")
            } else {
                format!("Sync(eval{index})")
            };
            writeln!(output,
                "runtime::modules::Module {{ body: runtime::modules::Body::{body}, dependencies: &{:?}, path: {:?}, namespace: {}, literal_imports: &{:?} }},",
                module.dependencies, sources[index].0.to_str().ok_or("module path must be UTF-8")?, module.namespace, module.literal_imports,
            ).unwrap();
        }
        let evaluate_entry = script_requests.is_none().then_some(entry_index);
        writeln!(output, "], {evaluate_entry:?}, bindings.into(), globals.into())?;").unwrap();
    } else {
        for index in order {
            writeln!(output, "eval{index}(&bindings, &globals)?;").unwrap();
        }
    }
    output.push_str("Ok(Value::Undefined)\n}\n");
    Ok(dynamic_aot::LoweredScript {
        rust: output,
        uses_ferric_vm,
        vm_needs_parser,
    })
}
