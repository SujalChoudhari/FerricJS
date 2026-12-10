use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write,
    path::{Path, PathBuf},
};

use boa_ast::{
    Declaration, ModuleItem, Statement, StatementListItem,
    declaration::{
        ExportDeclaration, ExportEntry, ImportName, LexicalDeclaration, ReExportImportName,
    },
    operations::{ContainsSymbol, bound_names, contains, var_declared_names},
    scope::Scope,
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

use crate::dynamic_aot::{self, ModuleStatement};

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
    local: BTreeMap<Sym, (usize, bool)>,
    var_symbols: BTreeSet<Sym>,
    imports: BTreeMap<Sym, Import>,
    exports: HashMap<ExportName, Export>,
    stars: Vec<usize>,
    namespace: usize,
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
                ExportDeclaration::DefaultAsyncFunctionDeclaration(function) => {
                    StatementListItem::Declaration(
                        Declaration::AsyncFunctionDeclaration(function.clone()).into(),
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
                _ => return Err("export is outside the native subset".into()),
            },
        };
        if let StatementListItem::Declaration(declaration) = &item {
            let mutable = match declaration.as_ref() {
                Declaration::Lexical(LexicalDeclaration::Const(_)) => false,
                Declaration::Lexical(LexicalDeclaration::Let(_))
                | Declaration::FunctionDeclaration(_)
                | Declaration::AsyncFunctionDeclaration(_) => true,
                _ => return Err("module declaration is outside the native subset".into()),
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

/// The graph is fixed at build time, so the DFS cycle roots and pending
/// asynchronous dependency edges can be computed before emitting Rust.
struct AsyncOrder {
    order: Vec<usize>,
    dependencies: Vec<Vec<usize>>,
    discovery: Vec<Option<usize>>,
    ancestor: Vec<usize>,
    cycle_root: Vec<Option<usize>>,
    asynchronous: Vec<bool>,
    stack: Vec<usize>,
    next: usize,
}

impl AsyncOrder {
    fn new(plans: &[Plan], entry: usize) -> Self {
        let count = plans.len();
        let mut graph = Self {
            order: Vec::new(),
            dependencies: vec![Vec::new(); count],
            discovery: vec![None; count],
            ancestor: vec![0; count],
            cycle_root: vec![None; count],
            asynchronous: vec![false; count],
            stack: Vec::new(),
            next: 0,
        };
        graph.visit(plans, entry);
        graph
    }

    fn visit(&mut self, plans: &[Plan], module: usize) {
        if self.discovery[module].is_some() {
            return;
        }
        let index = self.next;
        self.next += 1;
        self.discovery[module] = Some(index);
        self.ancestor[module] = index;
        self.stack.push(module);
        for &dependency in &plans[module].dependencies {
            self.visit(plans, dependency);
            let dependency = if let Some(root) = self.cycle_root[dependency] {
                root
            } else {
                self.ancestor[module] = self.ancestor[module].min(self.ancestor[dependency]);
                dependency
            };
            if self.asynchronous[dependency] {
                self.dependencies[module].push(dependency);
            }
        }
        self.asynchronous[module] = plans[module].has_await || !self.dependencies[module].is_empty();
        self.order.push(module);
        if self.ancestor[module] == index {
            while let Some(member) = self.stack.pop() {
                self.cycle_root[member] = Some(module);
                if member == module {
                    break;
                }
            }
        }
    }

    fn emit(&self, plans: &[Plan], output: &mut String) {
        let positions: HashMap<_, _> = self.order.iter().copied().enumerate()
            .map(|(position, module)| (module, position)).collect();
        output.push_str("runtime::modules::evaluate(&[\n");
        for &module in &self.order {
            let body = if plans[module].has_await { "Async" } else { "Sync" };
            let dependencies: Vec<_> = self.dependencies[module].iter()
                .map(|dependency| positions[dependency]).collect();
            writeln!(output,
                "runtime::modules::Module {{ body: runtime::modules::Body::{body}(eval{module}), dependencies: &{dependencies:?} }},"
            ).unwrap();
        }
        output.push_str("], bindings.into(), globals.into())?;\n");
    }
}

pub fn lower(entry: &Path, sources: &[(PathBuf, String)], test_scripts: &[String]) -> Result<String> {
    let mut paths = HashMap::new();
    for (index, (path, _)) in sources.iter().enumerate() {
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if paths.insert(canonical, index).is_some() {
            return Err("module graph has conflicting source paths".into());
        }
    }
    let entry_index = paths.get(entry).copied().ok_or("entry module is missing")?;
    let mut next_slot = 0;
    let plans = sources
        .iter()
        .map(|(path, source)| {
            parse_plan(path, source, &paths, &mut next_slot)
                .map_err(|reason| format!("{}: {reason}", path.display()))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut output = String::from(dynamic_aot::RUST_PREAMBLE);
    let prelude = if test_scripts.is_empty() {
        None
    } else {
        Some(dynamic_aot::lower_test_prelude(test_scripts)?)
    };
    if let Some(prelude) = &prelude {
        writeln!(output, "fn test_prelude() -> JsResult<Vec<runtime::Binding>> {{\n{}\n}}", prelude.rust).unwrap();
    }
    let globals = prelude.as_ref().map(|prelude| prelude.bindings.as_slice());
    for (index, module) in plans.iter().enumerate() {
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
        let (initialize, evaluate) =
            dynamic_aot::lower_module_body(&module.interner, &module.statements, &bindings, globals, module.has_await)
                .map_err(|reason| format!("{}: {reason}", sources[index].0.display()))?;
        writeln!(output, "fn init{index}(bindings: &[runtime::Binding], globals: &[runtime::Binding]) -> JsResult<()> {{\n{initialize}\nOk(())\n}}")
            .unwrap();
        if module.has_await {
            writeln!(output, "fn eval{index}(bindings: std::rc::Rc<[runtime::Binding]>, globals: std::rc::Rc<[runtime::Binding]>) -> Value {{\nruntime::promise::spawn(async move {{\n{evaluate}\nOk(Value::Undefined)\n}})\n}}").unwrap();
        } else {
            writeln!(output, "fn eval{index}(bindings: &[runtime::Binding], globals: &[runtime::Binding]) -> JsResult<()> {{\n{evaluate}\nOk(())\n}}").unwrap();
        }
    }
    let mut order = Vec::new();
    evaluation_order(
        &plans,
        entry_index,
        &mut vec![false; plans.len()],
        &mut order,
    );
    writeln!(output, "fn run() -> JsResult<Value> {{\nlet bindings: Vec<_> = (0..{next_slot}).map(|_| runtime::Binding::uninitialized()).collect();").unwrap();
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
        writeln!(output, "init{index}(&bindings, &globals)?;").unwrap();
    }
    if order.iter().any(|&index| plans[index].has_await) {
        AsyncOrder::new(&plans, entry_index).emit(&plans, &mut output);
    } else {
        for index in order {
            writeln!(output, "eval{index}(&bindings, &globals)?;").unwrap();
        }
    }
    output.push_str("Ok(Value::Undefined)\n}\n");
    output.push_str(if prelude.is_some() { dynamic_aot::TEST_MAIN } else { dynamic_aot::RUST_MAIN });
    Ok(output)
}
