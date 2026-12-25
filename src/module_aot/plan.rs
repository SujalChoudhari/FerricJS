use super::*;

pub(super) enum Export {
    Local(Sym),
    Indirect(Import),
}

pub(super) enum Import {
    Named(usize, ExportName),
    Namespace(usize),
}

pub(super) struct Plan {
    pub(super) native: Option<&'static str>,
    pub(super) interner: Interner,
    pub(super) statements: Vec<ModuleStatement>,
    pub(super) dependencies: Vec<usize>,
    pub(super) has_await: bool,
    pub(super) has_dynamic: bool,
    pub(super) literal_imports: Vec<(String, usize)>,
    pub(super) local: BTreeMap<Sym, (usize, bool)>,
    pub(super) var_symbols: BTreeSet<Sym>,
    pub(super) imports: BTreeMap<Sym, Import>,
    pub(super) exports: HashMap<ExportName, Export>,
    pub(super) stars: Vec<usize>,
    pub(super) namespace: usize,
}

#[derive(Default)]
pub(super) struct DynamicRequests {
    present: bool,
    computed: bool,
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
            } else {
                self.computed = true;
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

#[derive(Default)]
struct TopLevelAwaitUsing;

impl<'ast> Visitor<'ast> for TopLevelAwaitUsing {
    type BreakTy = ();

    fn visit_lexical_declaration(
        &mut self,
        node: &'ast boa_ast::declaration::LexicalDeclaration,
    ) -> ControlFlow<Self::BreakTy> {
        if matches!(node, boa_ast::declaration::LexicalDeclaration::AwaitUsing(_)) {
            return ControlFlow::Break(());
        }
        node.visit_with(self)
    }

    fn visit_function_declaration(&mut self, _: &'ast boa_ast::function::FunctionDeclaration) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_function_expression(&mut self, _: &'ast boa_ast::function::FunctionExpression) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_arrow_function(&mut self, _: &'ast boa_ast::function::ArrowFunction) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_async_function_declaration(&mut self, _: &'ast boa_ast::function::AsyncFunctionDeclaration) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_async_function_expression(&mut self, _: &'ast boa_ast::function::AsyncFunctionExpression) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_async_arrow_function(&mut self, _: &'ast boa_ast::function::AsyncArrowFunction) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_generator_declaration(&mut self, _: &'ast boa_ast::function::GeneratorDeclaration) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_generator_expression(&mut self, _: &'ast boa_ast::function::GeneratorExpression) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_async_generator_declaration(&mut self, _: &'ast boa_ast::function::AsyncGeneratorDeclaration) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
    fn visit_async_generator_expression(&mut self, _: &'ast boa_ast::function::AsyncGeneratorExpression) -> ControlFlow<Self::BreakTy> { ControlFlow::Continue(()) }
}

pub fn dynamic_requests(
    path: &Path,
    source: &str,
    source_type: ferricjs::SourceType,
) -> Result<(bool, Vec<String>)> {
    let preprocessed = ferricjs::preprocess_await_using(source);
    let mut interner = Interner::default();
    let mut parser = Parser::new(Source::from_bytes(preprocessed.as_ref()).with_path(path));
    let mut requests = DynamicRequests::default();
    let scope = Scope::new_global();
    match source_type {
        ferricjs::SourceType::Script => parser.parse_script(&scope, &mut interner)
            .map(|script| script.visit_with(&mut requests)),
        ferricjs::SourceType::Module => parser.parse_module(&scope, &mut interner)
            .map(|module| module.visit_with(&mut requests)),
    }.map_err(|error| error.to_string())?;
    let mut literals: Vec<String> = requests
        .literals
        .into_iter()
        .filter_map(|symbol| interner.resolve_expect(symbol).utf8().map(str::to_owned))
        .collect();
    if requests.computed
        && let Some(dir) = path.parent()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.ends_with("_FIXTURE.js") || name.ends_with("_FIXTURE.mjs") {
                let specifier = format!("./{name}");
                if !literals.contains(&specifier) {
                    literals.push(specifier);
                }
            }
        }
        literals.sort();
    }
    Ok((requests.present, literals))
}

pub(super) fn name(interner: &Interner, symbol: Sym) -> ExportName {
    interner.resolve_expect(symbol).utf16().to_vec()
}

pub(super) fn native_plan(
    specifier: &'static str,
    exports_list: &[&str],
    next_slot: &mut usize,
) -> Plan {
    let mut interner = Interner::default();
    let mut local = BTreeMap::new();
    let mut exports = HashMap::new();
    for &export_name in exports_list {
        let sym = interner.get_or_intern(export_name);
        local.insert(sym, (*next_slot, false));
        *next_slot += 1;
        exports.insert(name(&interner, sym), Export::Local(sym));
    }
    let namespace = *next_slot;
    *next_slot += 1;
    Plan {
        native: Some(specifier),
        interner,
        statements: Vec::new(),
        dependencies: Vec::new(),
        has_await: false,
        has_dynamic: false,
        literal_imports: Vec::new(),
        local,
        var_symbols: BTreeSet::new(),
        imports: BTreeMap::new(),
        exports,
        stars: Vec::new(),
        namespace,
    }
}

pub(super) fn parse_plan(
    path: &Path,
    source: &str,
    paths: &HashMap<PathBuf, usize>,
    native_indices: &HashMap<&str, usize>,
    next_slot: &mut usize,
) -> Result<Plan> {
    let preprocessed = ferricjs::preprocess_await_using(source);
    let mut parser = Parser::new(Source::from_bytes(preprocessed.as_ref()).with_path(path));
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
        if let Some(&native_index) = native_indices.get(specifier) {
            return Ok(native_index);
        }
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

    let (exports, stars) = collect_plan_exports(&locals.export_entries(), &interner, &resolve)?;

    let mut local = BTreeMap::new();
    let statements = collect_plan_statements(locals.items(), &mut |symbol, mutable| {
        local.insert(symbol, (*next_slot, mutable));
        *next_slot += 1;
    });
    let mut slot = |symbol, mutable| {
        local.insert(symbol, (*next_slot, mutable));
        *next_slot += 1;
    };
    let var_symbols: BTreeSet<_> = var_declared_names(&module).into_iter().collect();
    for &symbol in &var_symbols {
        slot(symbol, true);
    }
    let namespace = *next_slot;
    *next_slot += 1;
    Ok(Plan {
        native: None,
        interner,
        statements,
        dependencies,
        has_await: contains(&module, ContainsSymbol::AwaitExpression)
            || module.visit_with(&mut TopLevelAwaitUsing).is_break(),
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

fn collect_plan_exports(
    entries: &[ExportEntry],
    interner: &Interner,
    resolve: &impl Fn(Sym) -> Result<usize>,
) -> Result<(HashMap<Vec<u16>, Export>, Vec<usize>)> {
    let mut exports = HashMap::new();
    let mut stars = Vec::new();
    for export in entries {
        match export {
            ExportEntry::Ordinary(export) => {
                exports.insert(
                    name(interner, export.export_name()),
                    Export::Local(export.local_name()),
                );
            }
            ExportEntry::ReExport(export) => {
                let target = resolve(export.module_request())?;
                let binding = match export.import_name() {
                    ReExportImportName::Name(imported) => {
                        Import::Named(target, name(interner, imported))
                    }
                    ReExportImportName::Star => Import::Namespace(target),
                };
                exports.insert(
                    name(interner, export.export_name()),
                    Export::Indirect(binding),
                );
            }
            ExportEntry::StarReExport { module_request, .. } => {
                stars.push(resolve(*module_request)?)
            }
        }
    }
    Ok((exports, stars))
}

fn collect_plan_statements(
    items: &[ModuleItem],
    slot: &mut impl FnMut(Sym, bool),
) -> Vec<ModuleStatement> {
    let mut statements = Vec::new();
    for item in items {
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
    statements
}
