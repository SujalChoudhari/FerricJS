use super::*;
use boa_ast::{
    Declaration, Expression, Statement, StatementListItem,
    declaration::{Binding as AstBinding, LexicalDeclaration, VarDeclaration},
    expression::{
        Identifier,
        access::{PropertyAccess, PropertyAccessField},
        literal::LiteralKind,
        operator::{
            Assign, Binary, Unary, Update,
            assign::AssignOp,
            binary::{ArithmeticOp, BinaryOp, BitwiseOp, LogicalOp, RelationalOp},
            unary::UnaryOp,
            update::UpdateOp,
        },
    },
    scope::Scope,
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

thread_local! {
    static EVAL_CACHE: RefCell<HashMap<(String, bool, usize), Rc<Bytecode>>> = RefCell::new(HashMap::new());
    static RUNTIME_MODULES: RefCell<HashMap<std::path::PathBuf, Value>> = RefCell::new(HashMap::new());
}

pub fn load_runtime_module(referrer_path: &str, request: &str) -> Value {
    use std::path::{Component, Path, PathBuf};
    if !request.starts_with("./") && !request.starts_with("../") {
        let msg = format!("unsupported runtime module import {request:?}");
        return runtime::promise::spawn(async move {
            Err(JsError::Thrown(Value::error("TypeError", msg)))
        });
    }
    let base = Path::new(referrer_path).parent().unwrap_or_else(|| Path::new("."));
    let joined = base.join(request);
    let mut norm = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::ParentDir => { norm.pop(); }
            Component::CurDir => {}
            other => norm.push(other),
        }
    }
    let canonical = std::fs::canonicalize(&norm).unwrap_or(norm);
    if let Some(cached) = RUNTIME_MODULES.with(|m| m.borrow().get(&canonical).cloned()) {
        return cached;
    }
    let source = match std::fs::read_to_string(&canonical) {
        Ok(s) => s,
        Err(err) => {
            let msg = format!("failed to load module {request:?}: {err}");
            return runtime::promise::spawn(async move {
                Err(JsError::Thrown(Value::error("TypeError", msg)))
            });
        }
    };
    let promise = eval_runtime_module(&source, &canonical);
    RUNTIME_MODULES.with(|m| {
        m.borrow_mut().insert(canonical, promise.clone());
    });
    promise
}

fn eval_runtime_module(source: &str, path: &std::path::Path) -> Value {
    use boa_ast::{ModuleItem, ModuleItemList, declaration::ImportKind};
    let mut interner = Interner::default();
    let scope = Scope::new_global();
    let module = match Parser::new(Source::from_bytes(source)).parse_module(&scope, &mut interner) {
        Ok(m) => m,
        Err(err) => {
            let msg = err.to_string();
            return runtime::promise::spawn(async move {
                Err(JsError::Thrown(Value::error("SyntaxError", msg)))
            });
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
                        return runtime::promise::spawn(async move {
                            Err(JsError::Thrown(Value::error(
                                "SyntaxError",
                                "unsupported export syntax in runtime module",
                            )))
                        });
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

fn compile_script(
    source: &str,
    env: &[(&str, Binding)],
    strict: bool,
) -> Result<Bytecode, String> {
    let mut interner = Interner::default();
    let scope = Scope::new_global();
    let script = Parser::new(Source::from_bytes(source))
        .parse_script(&scope, &mut interner)
        .map_err(|e| e.to_string())?;
    let stmts = script.statements().statements();
    compile_eval_body(stmts, env, strict, &interner)
}

struct LoopCtx {
    pub(super) breaks: Vec<usize>,
    pub(super) continues: Vec<usize>,
}

struct Emitter<'a> {
    pub(super) interner: &'a Interner,
    pub(super) ops: Vec<Op>,
    pub(super) consts: Vec<ConstVal>,
    pub(super) names: Vec<Vec<u16>>,
    pub(super) name_map: HashMap<String, u16>,
    pub(super) params: HashMap<Sym, u16>,
    pub(super) locals: HashMap<Sym, u16>,
    pub(super) env_syms: HashMap<Sym, String>,
    pub(super) captured: HashMap<Sym, u16>,
    pub(super) captured_names: Vec<String>,
    pub(super) loops: Vec<LoopCtx>,
    pub(super) strict: bool,
}

impl<'a> Emitter<'a> {
    pub(super) fn intern_name(&mut self, name: &str) -> u16 {
        if let Some(&idx) = self.name_map.get(name) {
            return idx;
        }
        let idx = self.names.len() as u16;
        self.names.push(name.encode_utf16().collect());
        self.name_map.insert(name.to_string(), idx);
        idx
    }

    pub(super) fn sym_str(&self, sym: Sym) -> String {
        let s = self.interner.resolve_expect(sym);
        s.utf8()
            .map(str::to_owned)
            .unwrap_or_else(|| String::from_utf16_lossy(s.utf16()))
    }

    pub(super) fn add_const(&mut self, c: ConstVal) -> u16 {
        let idx = self.consts.len() as u16;
        self.consts.push(c);
        idx
    }

    pub(super) fn emit_jump(&mut self, op: Op) -> usize {
        let idx = self.ops.len();
        self.ops.push(op);
        idx
    }

    pub(super) fn patch_jump(&mut self, idx: usize) {
        let target = self.ops.len();
        match &mut self.ops[idx] {
            Op::Jump(t) | Op::JumpIfFalse(t) | Op::JumpIfTrue(t) | Op::JumpIfNullish(t) | Op::PushTry(t) => {
                *t = target;
            }
            _ => {}
        }
    }

    pub(super) fn alloc_local(&mut self, sym: Sym) -> u16 {
        if let Some(&idx) = self.locals.get(&sym) {
            return idx;
        }
        let idx = self.locals.len() as u16;
        self.locals.insert(sym, idx);
        idx
    }

    pub(super) fn get_or_capture_binding(&mut self, sym: Sym) -> Option<u16> {
        if let Some(&idx) = self.captured.get(&sym) {
            return Some(idx);
        }
        if let Some(name) = self.env_syms.get(&sym).cloned() {
            let idx = self.captured_names.len() as u16;
            self.captured_names.push(name);
            self.captured.insert(sym, idx);
            return Some(idx);
        }
        None
    }

    pub(super) fn compile_items(&mut self, items: &[StatementListItem], keep_last_expr: bool) -> Result<(), String> {
        for (i, item) in items.iter().enumerate() {
            let is_last = i + 1 == items.len();
            match item {
                StatementListItem::Declaration(decl) => {
                    self.compile_decl(decl)?;
                    if keep_last_expr && is_last {
                        let idx = self.add_const(ConstVal::Undefined);
                        self.ops.push(Op::LoadConst(idx));
                    }
                }
                StatementListItem::Statement(stmt) => {
                    self.compile_stmt(stmt, keep_last_expr && is_last)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_decl(&mut self, decl: &Declaration) -> Result<(), String> {
        match decl {
            Declaration::Lexical(LexicalDeclaration::Let(vars))
            | Declaration::Lexical(LexicalDeclaration::Const(vars)) => {
                for var in vars.as_ref() {
                    let AstBinding::Identifier(id) = var.binding() else {
                        return Err("unsupported destructuring declaration".into());
                    };
                    let sym = id.sym();
                    if let Some(init) = var.init() {
                        self.compile_expr(init)?;
                    } else {
                        let idx = self.add_const(ConstVal::Undefined);
                        self.ops.push(Op::LoadConst(idx));
                    }
                    if let Some(b_slot) = self.get_or_capture_binding(sym) {
                        self.ops.push(Op::InitBinding(b_slot));
                    } else {
                        let slot = self.alloc_local(sym);
                        self.ops.push(Op::StoreLocal(slot));
                    }
                    self.ops.push(Op::Pop);
                }
            }
            Declaration::FunctionDeclaration(f) => {
                let params: Vec<String> = f
                    .parameters()
                    .as_ref()
                    .iter()
                    .map(|p| match p.variable().binding() {
                        AstBinding::Identifier(id) => Ok(self.sym_str(id.sym())),
                        _ => Err("unsupported function param".to_string()),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let sub_bc = compile_body(
                    f.body().statements(),
                    &params,
                    &[],
                    FunctionKind::Normal,
                    self.strict,
                    None,
                    self.interner,
                )?;
                let c_idx = self.add_const(ConstVal::Fn(Rc::new(sub_bc)));
                self.ops.push(Op::MakeClosure(c_idx));
                let sym = f.name().sym();
                if let Some(b_slot) = self.get_or_capture_binding(sym) {
                    self.ops.push(Op::InitBinding(b_slot));
                } else {
                    let slot = self.alloc_local(sym);
                    self.ops.push(Op::StoreLocal(slot));
                }
                self.ops.push(Op::Pop);
            }
            Declaration::AsyncFunctionDeclaration(f) => {
                let params: Vec<String> = f
                    .parameters()
                    .as_ref()
                    .iter()
                    .map(|p| match p.variable().binding() {
                        AstBinding::Identifier(id) => Ok(self.sym_str(id.sym())),
                        _ => Err("unsupported function param".to_string()),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let sub_bc = compile_body(
                    f.body().statements(),
                    &params,
                    &[],
                    FunctionKind::Async,
                    self.strict,
                    None,
                    self.interner,
                )?;
                let c_idx = self.add_const(ConstVal::Fn(Rc::new(sub_bc)));
                self.ops.push(Op::MakeClosure(c_idx));
                let sym = f.name().sym();
                if let Some(b_slot) = self.get_or_capture_binding(sym) {
                    self.ops.push(Op::InitBinding(b_slot));
                } else {
                    let slot = self.alloc_local(sym);
                    self.ops.push(Op::StoreLocal(slot));
                }
                self.ops.push(Op::Pop);
            }
            _ => return Err("unsupported declaration".into()),
        }
        Ok(())
    }

    pub(super) fn compile_stmt(&mut self, stmt: &Statement, keep_val: bool) -> Result<(), String> {
        match stmt {
            Statement::Empty => {
                if keep_val {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
            }
            Statement::Expression(expr) => {
                self.compile_expr(expr)?;
                if !keep_val {
                    self.ops.push(Op::Pop);
                }
            }
            Statement::Block(block) => {
                self.compile_items(block.statement_list().statements(), keep_val)?;
            }
            Statement::Var(VarDeclaration(vars)) => {
                for var in vars.as_ref() {
                    let AstBinding::Identifier(id) = var.binding() else {
                        return Err("unsupported var destructuring".into());
                    };
                    let slot = self.alloc_local(id.sym());
                    if let Some(init) = var.init() {
                        self.compile_expr(init)?;
                        self.ops.push(Op::StoreLocal(slot));
                        self.ops.push(Op::Pop);
                    }
                }
                if keep_val {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
            }
            Statement::Return(ret) => {
                if let Some(expr) = ret.target() {
                    self.compile_expr(expr)?;
                } else {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
                self.ops.push(Op::Return);
            }
            Statement::Throw(thr) => {
                self.compile_expr(thr.target())?;
                self.ops.push(Op::Throw);
            }
            Statement::If(if_stmt) => {
                self.compile_expr(if_stmt.cond())?;
                let j_false = self.emit_jump(Op::JumpIfFalse(0));
                self.compile_stmt(if_stmt.body(), keep_val)?;
                if let Some(else_node) = if_stmt.else_node() {
                    let j_end = self.emit_jump(Op::Jump(0));
                    self.patch_jump(j_false);
                    self.compile_stmt(else_node, keep_val)?;
                    self.patch_jump(j_end);
                } else {
                    if keep_val {
                        let j_end = self.emit_jump(Op::Jump(0));
                        self.patch_jump(j_false);
                        let idx = self.add_const(ConstVal::Undefined);
                        self.ops.push(Op::LoadConst(idx));
                        self.patch_jump(j_end);
                    } else {
                        self.patch_jump(j_false);
                    }
                }
            }
            Statement::WhileLoop(w) => {
                let loop_start = self.ops.len();
                self.loops.push(LoopCtx { breaks: Vec::new(), continues: Vec::new() });
                self.compile_expr(w.condition())?;
                let j_exit = self.emit_jump(Op::JumpIfFalse(0));
                self.compile_stmt(w.body(), false)?;
                let ctx = self.loops.pop().unwrap();
                for c in ctx.continues {
                    self.ops[c] = Op::Jump(loop_start);
                }
                self.ops.push(Op::Jump(loop_start));
                self.patch_jump(j_exit);
                for b in ctx.breaks {
                    self.patch_jump(b);
                }
                if keep_val {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
            }
            Statement::ForLoop(f) => {
                if let Some(init) = f.init() {
                    match init {
                        boa_ast::statement::iteration::ForLoopInitializer::Expression(e) => {
                            self.compile_expr(e)?;
                            self.ops.push(Op::Pop);
                        }
                        boa_ast::statement::iteration::ForLoopInitializer::Lexical(lex) => {
                            self.compile_decl(&Declaration::Lexical(lex.declaration().clone()))?;
                        }
                        boa_ast::statement::iteration::ForLoopInitializer::Var(vars) => {
                            self.compile_stmt(&Statement::Var(vars.clone()), false)?;
                        }
                    }
                }
                let cond_pc = self.ops.len();
                self.loops.push(LoopCtx { breaks: Vec::new(), continues: Vec::new() });
                let j_exit = if let Some(cond) = f.condition() {
                    self.compile_expr(cond)?;
                    Some(self.emit_jump(Op::JumpIfFalse(0)))
                } else {
                    None
                };
                self.compile_stmt(f.body(), false)?;
                let update_pc = self.ops.len();
                let ctx = self.loops.pop().unwrap();
                for c in ctx.continues {
                    self.ops[c] = Op::Jump(update_pc);
                }
                if let Some(final_expr) = f.final_expr() {
                    self.compile_expr(final_expr)?;
                    self.ops.push(Op::Pop);
                }
                self.ops.push(Op::Jump(cond_pc));
                if let Some(j) = j_exit {
                    self.patch_jump(j);
                }
                for b in ctx.breaks {
                    self.patch_jump(b);
                }
                if keep_val {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
            }
            Statement::Break(_) => {
                let j = self.emit_jump(Op::Jump(0));
                self.loops.last_mut().ok_or("break outside loop")?.breaks.push(j);
            }
            Statement::Continue(_) => {
                let j = self.emit_jump(Op::Jump(0));
                self.loops.last_mut().ok_or("continue outside loop")?.continues.push(j);
            }
            Statement::Try(t) => {
                let j_try = self.emit_jump(Op::PushTry(0));
                self.compile_items(t.block().statement_list().statements(), false)?;
                self.ops.push(Op::PopTry);
                let j_end = self.emit_jump(Op::Jump(0));
                self.patch_jump(j_try);
                if let Some(catch) = t.catch() {
                    if let Some(AstBinding::Identifier(id)) = catch.parameter() {
                        let slot = self.alloc_local(id.sym());
                        self.ops.push(Op::StoreLocal(slot));
                        self.ops.push(Op::Pop);
                    } else {
                        self.ops.push(Op::Pop);
                    }
                    self.compile_items(catch.block().statement_list().statements(), false)?;
                } else {
                    self.ops.push(Op::Pop);
                }
                self.patch_jump(j_end);
                if let Some(finally) = t.finally() {
                    self.compile_items(finally.block().statement_list().statements(), false)?;
                }
                if keep_val {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
            }
            _ => return Err("unsupported statement in FerricVM".into()),
        }
        Ok(())
    }

    pub(super) fn compile_expr(&mut self, expr: &Expression) -> Result<(), String> {
        match expr {
            Expression::This(_) => self.ops.push(Op::LoadThis),
            Expression::Literal(lit) => {
                let c = match lit.kind() {
                    LiteralKind::Undefined => ConstVal::Undefined,
                    LiteralKind::Null => ConstVal::Null,
                    LiteralKind::Bool(b) => ConstVal::Bool(*b),
                    LiteralKind::Num(n) => ConstVal::Num(*n),
                    LiteralKind::Int(i) => ConstVal::Num(*i as f64),
                    LiteralKind::String(s) => {
                        let text = self.sym_str(*s);
                        ConstVal::Text(text.encode_utf16().collect())
                    }
                    _ => return Err("unsupported literal".into()),
                };
                let idx = self.add_const(c);
                self.ops.push(Op::LoadConst(idx));
            }
            Expression::Identifier(id) => self.emit_load_ident(*id),
            Expression::Parenthesized(p) => self.compile_expr(p.expression())?,
            Expression::Unary(u) => self.compile_unary(u)?,
            Expression::Update(u) => self.compile_update(u)?,
            Expression::Binary(b) => self.compile_binary(b)?,
            Expression::Assign(a) => self.compile_assign(a)?,
            Expression::Conditional(c) => {
                self.compile_expr(c.condition())?;
                let j_false = self.emit_jump(Op::JumpIfFalse(0));
                self.compile_expr(c.if_true())?;
                let j_end = self.emit_jump(Op::Jump(0));
                self.patch_jump(j_false);
                self.compile_expr(c.if_false())?;
                self.patch_jump(j_end);
            }
            Expression::ArrayLiteral(arr) => {
                let elems = arr.as_ref();
                for elem in elems {
                    if let Some(e) = elem {
                        self.compile_expr(e)?;
                    } else {
                        let idx = self.add_const(ConstVal::Undefined);
                        self.ops.push(Op::LoadConst(idx));
                    }
                }
                self.ops.push(Op::NewArray(elems.len() as u16));
            }
            Expression::ObjectLiteral(obj) => {
                self.ops.push(Op::NewObject);
                for prop in obj.properties() {
                    let boa_ast::expression::literal::PropertyDefinition::Property(key, val) = prop else {
                        return Err("unsupported object property".into());
                    };
                    let name = match key {
                        boa_ast::property::PropertyName::Literal(s) => self.sym_str(s.sym()),
                        _ => return Err("unsupported computed property key".into()),
                    };
                    let name_idx = self.intern_name(&name);
                    self.ops.push(Op::Dup);
                    self.compile_expr(val)?;
                    self.ops.push(Op::DefineLiteralProp(name_idx));
                }
            }
            Expression::PropertyAccess(PropertyAccess::Simple(prop)) => {
                self.compile_expr(prop.target())?;
                match prop.field() {
                    PropertyAccessField::Const(id) => {
                        let idx = self.intern_name(&self.sym_str(id.sym()));
                        self.ops.push(Op::GetProp(idx));
                    }
                    PropertyAccessField::Expr(e) => {
                        self.compile_expr(e)?;
                        self.ops.push(Op::GetElem);
                    }
                }
            }
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let PropertyAccessField::Const(id) = prop.field()
                {
                    self.compile_expr(prop.target())?;
                    for arg in call.args() {
                        self.compile_expr(arg)?;
                    }
                    let idx = self.intern_name(&self.sym_str(id.sym()));
                    self.ops.push(Op::CallMethod(idx, call.args().len() as u16));
                } else {
                    self.compile_expr(call.function())?;
                    for arg in call.args() {
                        self.compile_expr(arg)?;
                    }
                    self.ops.push(Op::Call(call.args().len() as u16));
                }
            }
            Expression::New(n) => {
                let call = n.call();
                self.compile_expr(call.function())?;
                for arg in call.args() {
                    self.compile_expr(arg)?;
                }
                self.ops.push(Op::New(call.args().len() as u16));
            }
            Expression::ArrowFunction(f) => {
                let params: Vec<String> = f
                    .parameters()
                    .as_ref()
                    .iter()
                    .map(|p| match p.variable().binding() {
                        AstBinding::Identifier(id) => Ok(self.sym_str(id.sym())),
                        _ => Err("unsupported arrow param".to_string()),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let sub_bc = compile_body(
                    f.body().statement_list().statements(),
                    &params,
                    &[],
                    FunctionKind::Normal,
                    self.strict,
                    None,
                    self.interner,
                )?;
                let c_idx = self.add_const(ConstVal::Fn(Rc::new(sub_bc)));
                self.ops.push(Op::MakeClosure(c_idx));
            }
            Expression::Yield(y) => {
                if let Some(target) = y.target() {
                    self.compile_expr(target)?;
                } else {
                    let idx = self.add_const(ConstVal::Undefined);
                    self.ops.push(Op::LoadConst(idx));
                }
                self.ops.push(Op::Yield);
            }
            Expression::Await(a) => {
                self.compile_expr(a.target())?;
                self.ops.push(Op::Await);
            }
            _ => return Err("unsupported expression in FerricVM".into()),
        }
        Ok(())
    }

    pub(super) fn emit_load_ident(&mut self, id: Identifier) {
        let sym = id.sym();
        if let Some(&slot) = self.locals.get(&sym) {
            self.ops.push(Op::LoadLocal(slot));
        } else if let Some(&slot) = self.params.get(&sym) {
            self.ops.push(Op::LoadParam(slot));
        } else if let Some(slot) = self.get_or_capture_binding(sym) {
            self.ops.push(Op::LoadBinding(slot));
        } else {
            let name = self.sym_str(sym);
            let idx = self.intern_name(&name);
            self.ops.push(Op::LoadGlobal(idx));
        }
    }

    pub(super) fn emit_store_ident(&mut self, id: Identifier) {
        let sym = id.sym();
        if let Some(&slot) = self.locals.get(&sym) {
            self.ops.push(Op::StoreLocal(slot));
        } else if let Some(slot) = self.get_or_capture_binding(sym) {
            self.ops.push(Op::StoreBinding(slot));
        } else {
            let name = self.sym_str(sym);
            let idx = self.intern_name(&name);
            self.ops.push(Op::StoreGlobal(idx));
        }
    }

    pub(super) fn compile_unary(&mut self, u: &Unary) -> Result<(), String> {
        if u.op() == UnaryOp::Delete {
            return self.compile_delete(u.target());
        }
        self.compile_expr(u.target())?;
        let op = match u.op() {
            UnaryOp::Minus => Op::Neg,
            UnaryOp::Plus => Op::Pos,
            UnaryOp::Not => Op::Not,
            UnaryOp::Tilde => Op::BitNot,
            UnaryOp::TypeOf => Op::TypeOf,
            UnaryOp::Void => {
                self.ops.push(Op::Pop);
                let idx = self.add_const(ConstVal::Undefined);
                Op::LoadConst(idx)
            }
            _ => return Err("unsupported unary op".into()),
        };
        self.ops.push(op);
        Ok(())
    }

    pub(super) fn compile_delete(&mut self, mut target: &Expression) -> Result<(), String> {
        while let Expression::Parenthesized(parenthesized) = target {
            target = parenthesized.expression();
        }
        match target {
            Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
                self.compile_expr(property.target())?;
                match property.field() {
                    PropertyAccessField::Const(name) => {
                        let key = self.interner.resolve_expect(name.sym()).utf16().to_vec();
                        let slot = self.add_const(ConstVal::Text(key));
                        self.ops.push(Op::LoadConst(slot));
                    }
                    PropertyAccessField::Expr(key) => self.compile_expr(key)?,
                }
                self.ops.push(Op::DeleteElem);
                return Ok(());
            }
            Expression::Identifier(_) | Expression::Optional(_) | Expression::PropertyAccess(_) =>
                return Err("unsupported delete reference in FerricVM".into()),
            _ => {
                self.compile_expr(target)?;
                self.ops.push(Op::Pop);
            }
        }
        let slot = self.add_const(ConstVal::Bool(true));
        self.ops.push(Op::LoadConst(slot));
        Ok(())
    }

    pub(super) fn compile_update(&mut self, u: &Update) -> Result<(), String> {
        let boa_ast::expression::operator::update::UpdateTarget::Identifier(id) = u.target() else {
            return Err("unsupported update target".into());
        };
        let delta = match u.op() {
            UpdateOp::IncrementPost | UpdateOp::IncrementPre => 1.0,
            UpdateOp::DecrementPost | UpdateOp::DecrementPre => -1.0,
        };
        let post = matches!(u.op(), UpdateOp::IncrementPost | UpdateOp::DecrementPost);
        self.emit_load_ident(*id);
        if post {
            self.ops.push(Op::Dup);
        }
        let c_idx = self.add_const(ConstVal::Num(delta));
        self.ops.push(Op::LoadConst(c_idx));
        self.ops.push(Op::Add);
        self.emit_store_ident(*id);
        if post {
            self.ops.push(Op::Pop);
        }
        Ok(())
    }

    pub(super) fn compile_binary(&mut self, b: &Binary) -> Result<(), String> {
        match b.op() {
            BinaryOp::Logical(LogicalOp::And) => {
                self.compile_expr(b.lhs())?;
                self.ops.push(Op::Dup);
                let j = self.emit_jump(Op::JumpIfFalse(0));
                self.ops.push(Op::Pop);
                self.compile_expr(b.rhs())?;
                self.patch_jump(j);
                return Ok(());
            }
            BinaryOp::Logical(LogicalOp::Or) => {
                self.compile_expr(b.lhs())?;
                self.ops.push(Op::Dup);
                let j = self.emit_jump(Op::JumpIfTrue(0));
                self.ops.push(Op::Pop);
                self.compile_expr(b.rhs())?;
                self.patch_jump(j);
                return Ok(());
            }
            BinaryOp::Logical(LogicalOp::Coalesce) => {
                self.compile_expr(b.lhs())?;
                let j_null = self.emit_jump(Op::JumpIfNullish(0));
                let j_end = self.emit_jump(Op::Jump(0));
                self.patch_jump(j_null);
                self.ops.push(Op::Pop);
                self.compile_expr(b.rhs())?;
                self.patch_jump(j_end);
                return Ok(());
            }
            _ => {}
        }
        self.compile_expr(b.lhs())?;
        self.compile_expr(b.rhs())?;
        let op = match b.op() {
            BinaryOp::Arithmetic(ArithmeticOp::Add) => Op::Add,
            BinaryOp::Arithmetic(ArithmeticOp::Sub) => Op::Sub,
            BinaryOp::Arithmetic(ArithmeticOp::Mul) => Op::Mul,
            BinaryOp::Arithmetic(ArithmeticOp::Div) => Op::Div,
            BinaryOp::Arithmetic(ArithmeticOp::Mod) => Op::Mod,
            BinaryOp::Arithmetic(ArithmeticOp::Exp) => Op::Pow,
            BinaryOp::Bitwise(BitwiseOp::And) => Op::BitAnd,
            BinaryOp::Bitwise(BitwiseOp::Or) => Op::BitOr,
            BinaryOp::Bitwise(BitwiseOp::Xor) => Op::BitXor,
            BinaryOp::Bitwise(BitwiseOp::Shl) => Op::Shl,
            BinaryOp::Bitwise(BitwiseOp::Shr) => Op::Shr,
            BinaryOp::Bitwise(BitwiseOp::UShr) => Op::UShr,
            BinaryOp::Relational(RelationalOp::LessThan) => Op::Lt,
            BinaryOp::Relational(RelationalOp::LessThanOrEqual) => Op::Le,
            BinaryOp::Relational(RelationalOp::GreaterThan) => Op::Gt,
            BinaryOp::Relational(RelationalOp::GreaterThanOrEqual) => Op::Ge,
            BinaryOp::Relational(RelationalOp::Equal) => Op::Eq,
            BinaryOp::Relational(RelationalOp::NotEqual) => Op::Ne,
            BinaryOp::Relational(RelationalOp::StrictEqual) => Op::StrictEq,
            BinaryOp::Relational(RelationalOp::StrictNotEqual) => Op::StrictNe,
            BinaryOp::Relational(RelationalOp::In) => Op::In,
            BinaryOp::Relational(RelationalOp::InstanceOf) => Op::InstanceOf,
            _ => return Err("unsupported binary op".into()),
        };
        self.ops.push(op);
        Ok(())
    }

    pub(super) fn compile_assign(&mut self, a: &Assign) -> Result<(), String> {
        use boa_ast::expression::operator::assign::AssignTarget;
        let compound = match a.op() {
            AssignOp::Assign => None,
            AssignOp::Add => Some(Op::Add),
            AssignOp::Sub => Some(Op::Sub),
            AssignOp::Mul => Some(Op::Mul),
            AssignOp::Div => Some(Op::Div),
            AssignOp::Mod => Some(Op::Mod),
            AssignOp::And => Some(Op::BitAnd),
            AssignOp::Or => Some(Op::BitOr),
            AssignOp::Xor => Some(Op::BitXor),
            AssignOp::Shl => Some(Op::Shl),
            AssignOp::Shr => Some(Op::Shr),
            AssignOp::Ushr => Some(Op::UShr),
            _ => return Err("unsupported compound assign".into()),
        };
        match a.lhs() {
            AssignTarget::Identifier(id) => {
                if let Some(op) = compound {
                    self.emit_load_ident(*id);
                    self.compile_expr(a.rhs())?;
                    self.ops.push(op);
                } else {
                    self.compile_expr(a.rhs())?;
                }
                self.emit_store_ident(*id);
            }
            AssignTarget::Access(PropertyAccess::Simple(prop)) if compound.is_none() => {
                self.compile_expr(prop.target())?;
                match prop.field() {
                    PropertyAccessField::Const(id) => {
                        let idx = self.intern_name(&self.sym_str(id.sym()));
                        self.compile_expr(a.rhs())?;
                        self.ops.push(Op::SetProp(idx));
                    }
                    PropertyAccessField::Expr(e) => {
                        self.compile_expr(e)?;
                        self.compile_expr(a.rhs())?;
                        self.ops.push(Op::SetElem);
                    }
                }
            }
            _ => return Err("unsupported assignment target".into()),
        }
        Ok(())
    }
}

fn compile_eval_body(
    stmts: &[StatementListItem],
    env: &[(&str, Binding)],
    strict: bool,
    interner: &Interner,
) -> Result<Bytecode, String> {
    let mut env_syms = HashMap::new();
    for (name, _) in env {
        if let Some(sym) = interner.get(*name) {
            env_syms.insert(sym, (*name).to_string());
        }
    }
    let mut emitter = Emitter {
        interner,
        ops: Vec::new(),
        consts: Vec::new(),
        names: Vec::new(),
        name_map: HashMap::new(),
        params: HashMap::new(),
        locals: HashMap::new(),
        env_syms,
        captured: HashMap::new(),
        captured_names: Vec::new(),
        loops: Vec::new(),
        strict,
    };
    emitter.compile_items(stmts, true)?;
    emitter.ops.push(Op::Return);
    Ok(Bytecode {
        ops: emitter.ops,
        consts: emitter.consts,
        names: emitter.names,
        num_params: 0,
        num_locals: emitter.locals.len() as u16,
        kind: FunctionKind::Normal,
        strict,
        source: None,
        captured_names: emitter.captured_names,
    })
}

pub fn compile_body(
    stmts: &[StatementListItem],
    param_names: &[String],
    env: &[(&str, Binding)],
    kind: FunctionKind,
    strict: bool,
    source: Option<String>,
    interner: &Interner,
) -> Result<Bytecode, String> {
    let mut params = HashMap::new();
    for (i, name) in param_names.iter().enumerate() {
        if let Some(sym) = interner.get(name.as_str()) {
            params.insert(sym, i as u16);
        }
    }
    let mut env_syms = HashMap::new();
    for (name, _) in env {
        if let Some(sym) = interner.get(*name) {
            env_syms.insert(sym, (*name).to_string());
        }
    }
    let mut emitter = Emitter {
        interner,
        ops: Vec::new(),
        consts: Vec::new(),
        names: Vec::new(),
        name_map: HashMap::new(),
        params,
        locals: HashMap::new(),
        env_syms,
        captured: HashMap::new(),
        captured_names: Vec::new(),
        loops: Vec::new(),
        strict,
    };
    emitter.compile_items(stmts, false)?;
    let u_idx = emitter.add_const(ConstVal::Undefined);
    emitter.ops.push(Op::LoadConst(u_idx));
    emitter.ops.push(Op::Return);
    Ok(Bytecode {
        ops: emitter.ops,
        consts: emitter.consts,
        names: emitter.names,
        num_params: param_names.len() as u16,
        num_locals: emitter.locals.len() as u16,
        kind,
        strict,
        source,
        captured_names: emitter.captured_names,
    })
}
