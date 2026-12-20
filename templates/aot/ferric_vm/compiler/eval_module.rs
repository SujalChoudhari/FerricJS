use super::*;

pub(in crate::ferric_vm::compiler) fn eval_runtime_module(source: &str, path: &std::path::Path) -> Value {
    use boa_ast::declaration::ImportKind;
    let (items, exported_names, imported_specs, default_sym, default_expr, interner) =
        match parse_runtime_module_ast(source) {
            Ok(parsed) => parsed,
            Err(err_promise) => return err_promise,
        };
    let mut env_bindings: Vec<(String, Binding)> = Vec::new();
    for (name, _) in &exported_names {
        env_bindings.push((name.clone(), Binding::uninitialized()));
    }
    if default_sym.is_some() {
        env_bindings.push(("__ferric_default__".to_string(), Binding::uninitialized()));
    }

    let mut ns_entries: Vec<(runtime::JsText, Binding)> = Vec::new();
    for (i, (name, _)) in exported_names.iter().enumerate() {
        ns_entries.push((
            runtime::JsText::Owned(Rc::new(name.encode_utf16().collect())),
            env_bindings[i].1.clone(),
        ));
    }
    if default_sym.is_some() {
        let b = env_bindings.last().unwrap().1.clone();
        ns_entries.push((
            runtime::JsText::Static(&[100, 101, 102, 97, 117, 108, 116]),
            b,
        ));
    }

    let path_str = path.to_string_lossy().into_owned();
    let mut import_jobs: Vec<(Value, Vec<(String, Binding)>)> = Vec::new();
    for (spec, default_id, kind) in imported_specs {
        let dep_promise = load_runtime_module(&path_str, &spec);
        let mut targets: Vec<(String, Binding)> = Vec::new();
        let mut add_target = |local_sym: Sym, export_name: String| {
            let s = interner.resolve_expect(local_sym);
            let local_name = s.utf8().map(str::to_owned).unwrap_or_else(|| String::from_utf16_lossy(s.utf16()));
            let b = Binding::uninitialized();
            env_bindings.push((local_name, b.clone()));
            targets.push((export_name, b));
        };
        if let Some(id) = default_id {
            add_target(id.sym(), "default".to_string());
        }
        match kind {
            ImportKind::DefaultOrUnnamed => {}
            ImportKind::Namespaced { binding } => add_target(binding.sym(), "*".to_string()),
            ImportKind::Named { names } => {
                for n in names.as_ref() {
                    let export_sym = n.export_name();
                    let s = interner.resolve_expect(export_sym);
                    let export_name = s.utf8().map(str::to_owned).unwrap_or_else(|| String::from_utf16_lossy(s.utf16()));
                    add_target(n.binding().sym(), export_name);
                }
            }
        }
        import_jobs.push((dep_promise, targets));
    }

    run_runtime_module(&items, &exported_names, default_sym, default_expr, &env_bindings, ns_entries, import_jobs, source, path, &interner)
}

type ParsedRuntimeModule = (
    Vec<StatementListItem>,
    Vec<(String, Sym)>,
    Vec<(String, Option<Identifier>, boa_ast::declaration::ImportKind)>,
    Option<Sym>,
    Option<Expression>,
    Interner,
);

fn parse_runtime_module_ast(source: &str) -> Result<ParsedRuntimeModule, Value> {
    use boa_ast::{ModuleItem, ModuleItemList, declaration::ImportKind};
    let mut interner = Interner::default();
    let scope = Scope::new_global();
    let module = match Parser::new(Source::from_bytes(source)).parse_module(&scope, &mut interner) {
        Ok(m) => m,
        Err(err) => {
            let msg = err.to_string();
            return Err(runtime::promise::spawn(async move {
                Err(JsError::Thrown(Value::error("SyntaxError", msg)))
            }));
        }
    };
    let mut items: Vec<StatementListItem> = Vec::new();
    let mut exported_names: Vec<(String, Sym)> = Vec::new();
    let mut imported_specs: Vec<(String, Option<Identifier>, ImportKind)> = Vec::new();
    let mut default_sym: Option<Sym> = None;
    let mut default_expr: Option<Expression> = None;
    let list: &ModuleItemList = module.items();
    for item in list.items() {
        match item {
            ModuleItem::StatementListItem(s) => items.push(s.clone()),
            ModuleItem::ExportDeclaration(exp) => {
                use boa_ast::declaration::ExportDeclaration;
                match exp.as_ref() {
                    ExportDeclaration::Declaration(decl) => {
                        match decl {
                            Declaration::Lexical(LexicalDeclaration::Let(vars))
                            | Declaration::Lexical(LexicalDeclaration::Const(vars)) => {
                                for v in vars.as_ref() {
                                    if let AstBinding::Identifier(id) = v.binding() {
                                        let sym = id.sym();
                                        let s = interner.resolve_expect(sym);
                                        let name = s.utf8().map(str::to_owned).unwrap_or_else(|| String::from_utf16_lossy(s.utf16()));
                                        exported_names.push((name, sym));
                                    }
                                }
                            }
                            Declaration::FunctionDeclaration(f) => {
                                let sym = f.name().sym();
                                let s = interner.resolve_expect(sym);
                                let name = s.utf8().map(str::to_owned).unwrap_or_else(|| String::from_utf16_lossy(s.utf16()));
                                exported_names.push((name, sym));
                            }
                            _ => {}
                        }
                        items.push(StatementListItem::Declaration(Box::new(decl.clone())));
                    }
                    ExportDeclaration::DefaultFunctionDeclaration(f) => {
                        let sym = f.name().sym();
                        default_sym = Some(sym);
                        items.push(StatementListItem::Declaration(Box::new(
                            Declaration::FunctionDeclaration(f.clone()),
                        )));
                    }
                    ExportDeclaration::DefaultAssignmentExpression(expr) => {
                        let sym = interner.get_or_intern("__ferric_default__");
                        default_sym = Some(sym);
                        default_expr = Some(expr.clone());
                    }
                    _ => {
                        return Err(runtime::promise::spawn(async move {
                            Err(JsError::Thrown(Value::error(
                                "SyntaxError",
                                "unsupported export syntax in runtime module",
                            )))
                        }));
                    }
                }
            }
            ModuleItem::ImportDeclaration(imp) => {
                let s = interner.resolve_expect(imp.specifier().sym());
                let spec = s.utf8().map(str::to_owned).unwrap_or_else(|| String::from_utf16_lossy(s.utf16()));
                imported_specs.push((spec, imp.default(), imp.kind().clone()));
            }
        }
    }

    Ok((items, exported_names, imported_specs, default_sym, default_expr, interner))
}

fn run_runtime_module(
    items: &[StatementListItem],
    exported_names: &[(String, Sym)],
    default_sym: Option<Sym>,
    default_expr: Option<Expression>,
    env_bindings: &[(String, Binding)],
    ns_entries: Vec<(runtime::JsText, Binding)>,
    import_jobs: Vec<(Value, Vec<(String, Binding)>)>,
    source: &str,
    path: &std::path::Path,
    interner: &Interner,
) -> Value {
    let env_refs: Vec<(&str, Binding)> = env_bindings
        .iter()
        .map(|(k, b)| (k.as_str(), b.clone()))
        .collect();
    let has_await = source.contains("await");
    let kind = if has_await {
        FunctionKind::Async
    } else {
        FunctionKind::Normal
    };
    let mut bc = match compile_body(&items, &[], &env_refs, kind, true, None, &interner) {
        Ok(bc) => bc,
        Err(err) => {
            return runtime::promise::spawn(async move {
                Err(JsError::Thrown(Value::error("SyntaxError", err)))
            });
        }
    };
    if let Some(expr) = default_expr {
        let mut emitter = Emitter {
            interner: &interner,
            ops: Vec::new(),
            consts: bc.consts,
            names: bc.names,
            name_map: HashMap::new(),
            params: HashMap::new(),
            locals: HashMap::new(),
            env_syms: env_refs.iter().filter_map(|(k, _)| interner.get(*k).map(|s| (s, (*k).to_string()))).collect(),
            captured: HashMap::new(),
            captured_names: bc.captured_names,
            loops: Vec::new(),
            strict: true,
        };
        for (i, n) in emitter.captured_names.iter().enumerate() {
            if let Some(s) = interner.get(n.as_str()) {
                emitter.captured.insert(s, i as u16);
            }
        }
        if let Err(err) = emitter.compile_expr(&expr) {
            return runtime::promise::spawn(async move {
                Err(JsError::Thrown(Value::error("SyntaxError", err)))
            });
        }
        if let Some(sym) = default_sym
            && let Some(b_slot) = emitter.get_or_capture_binding(sym)
        {
            emitter.ops.push(Op::InitBinding(b_slot));
            emitter.ops.push(Op::Pop);
        }
        let insert_at = bc.ops.len().saturating_sub(2);
        bc.ops.splice(insert_at..insert_at, emitter.ops);
        bc.consts = emitter.consts;
        bc.names = emitter.names;
        bc.captured_names = emitter.captured_names;
    }
    let bc = Rc::new(bc);
    let bindings: Vec<Binding> = bc
        .captured_names
        .iter()
        .filter_map(|name| env_refs.iter().find(|(k, _)| *k == name).map(|(_, b)| b.clone()))
        .collect();
    let ns = Value::namespace(ns_entries);
    await_module_imports(bc, bindings, import_jobs, ns)
}

fn await_module_imports(
    bc: Rc<Bytecode>,
    bindings: Vec<Binding>,
    import_jobs: Vec<(Value, Vec<(String, Binding)>)>,
    ns: Value,
) -> Value {
    if import_jobs.is_empty() {
        match exec_bytecode(bc, Value::Undefined, &[], bindings) {
            Ok(Value::Promise(p)) => runtime::promise::spawn(async move {
                runtime::promise::await_value(Value::Promise(p)).await?;
                Ok(ns)
            }),
            Ok(_) => runtime::promise::resolved(ns),
            Err(err) => runtime::promise::spawn(async move { Err(err) }),
        }
    } else {
        runtime::promise::spawn(async move {
            for (dep_promise, targets) in import_jobs {
                let dep_val = runtime::promise::await_value(dep_promise).await?;
                let Value::Namespace(exports) = &dep_val else {
                    return Err(JsError::Thrown(Value::error("TypeError", "imported value is not a module namespace")));
                };
                for (export_name, binding) in targets {
                    if export_name == "*" {
                        binding.initialize(dep_val.clone());
                    } else if let Some((_, exp_b)) = exports.iter().find(|(k, _)| {
                        let s = String::from_utf16_lossy(k);
                        s == export_name
                    }) {
                        binding.initialize(exp_b.get()?);
                    } else {
                        return Err(JsError::Thrown(Value::error(
                            "SyntaxError",
                            format!("module does not provide export {export_name:?}"),
                        )));
                    }
                }
            }
            match exec_bytecode(bc, Value::Undefined, &[], bindings)? {
                Value::Promise(p) => {
                    runtime::promise::await_value(Value::Promise(p)).await?;
                }
                _ => {}
            }
            Ok(ns)
        })
    }
}

pub fn eval_source(
    source: &str,
    env: &[(&str, Binding)],
    strict: bool,
    this: Value,
) -> JsResult<Value> {
    let key = (source.to_string(), strict, env.len());
    let cached = EVAL_CACHE.with(|c| c.borrow().get(&key).cloned());
    let bc = if let Some(bc) = cached {
        bc
    } else {
        let compiled = Rc::new(
            compile_script(source, env, strict)
                .map_err(|e| JsError::Thrown(Value::error("SyntaxError", e)))?,
        );
        EVAL_CACHE.with(|c| {
            let mut map = c.borrow_mut();
            if map.len() > 2048 {
                map.clear();
            }
            map.insert(key, compiled.clone());
        });
        compiled
    };
    let bindings: Vec<Binding> = bc
        .captured_names
        .iter()
        .filter_map(|name| env.iter().find(|(k, _)| *k == name).map(|(_, b)| b.clone()))
        .collect();
    exec_bytecode(bc, this, &[], bindings)
}

pub fn compile_dynamic_function(kind: FunctionKind, args: &[Value]) -> JsResult<Value> {
    let mut params = Vec::new();
    let body = if let Some((last, rest)) = args.split_last() {
        for p in rest {
            let s = runtime::to_string(p.clone())?;
            if let Value::Text(t) = s {
                for part in String::from_utf16_lossy(&t).split(',') {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() {
                        params.push(trimmed.to_string());
                    }
                }
            }
        }
        let s = runtime::to_string(last.clone())?;
        if let Value::Text(t) = s {
            String::from_utf16_lossy(&t)
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let prefix = match kind {
        FunctionKind::Normal => "function anonymous",
        FunctionKind::Async => "async function anonymous",
        FunctionKind::Generator => "function* anonymous",
        FunctionKind::AsyncGenerator => "async function* anonymous",
    };
    let param_list = params.join(",");
    let full_src = format!("{prefix}({param_list}\n) {{\n{body}\n}}");

    let mut interner = Interner::default();
    let scope = Scope::new_global();
    let script = Parser::new(Source::from_bytes(&full_src))
        .parse_script(&scope, &mut interner)
        .map_err(|e| JsError::Thrown(Value::error("SyntaxError", e.to_string())))?;

    let Some(StatementListItem::Declaration(decl)) = script.statements().statements().first() else {
        return Err(JsError::Thrown(Value::error("SyntaxError", "invalid function body")));
    };
    let stmts = match decl.as_ref() {
        Declaration::FunctionDeclaration(f) => f.body().statements(),
        Declaration::GeneratorDeclaration(f) => f.body().statements(),
        Declaration::AsyncFunctionDeclaration(f) => f.body().statements(),
        Declaration::AsyncGeneratorDeclaration(f) => f.body().statements(),
        _ => return Err(JsError::Thrown(Value::error("SyntaxError", "invalid function declaration"))),
    };

    let bc = compile_body(stmts, &params, &[], kind, false, Some(full_src), &interner)
        .map_err(|e| JsError::Thrown(Value::error("SyntaxError", e)))?;
    Ok(make_callable(Rc::new(bc), Vec::new()))
}

