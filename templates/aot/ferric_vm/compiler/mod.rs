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


pub(in crate::ferric_vm::compiler) fn compile_script(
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

pub(in crate::ferric_vm::compiler) struct LoopCtx {
    pub(in crate::ferric_vm::compiler) breaks: Vec<usize>,
    pub(in crate::ferric_vm::compiler) continues: Vec<usize>,
}

pub(in crate::ferric_vm::compiler) struct Emitter<'a> {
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
    pub(in crate::ferric_vm::compiler) fn intern_name(&mut self, name: &str) -> u16 {
        if let Some(&idx) = self.name_map.get(name) {
            return idx;
        }
        let idx = self.names.len() as u16;
        self.names.push(name.encode_utf16().collect());
        self.name_map.insert(name.to_string(), idx);
        idx
    }

    pub(in crate::ferric_vm::compiler) fn sym_str(&self, sym: Sym) -> String {
        let s = self.interner.resolve_expect(sym);
        s.utf8()
            .map(str::to_owned)
            .unwrap_or_else(|| String::from_utf16_lossy(s.utf16()))
    }

    pub(in crate::ferric_vm::compiler) fn add_const(&mut self, c: ConstVal) -> u16 {
        let idx = self.consts.len() as u16;
        self.consts.push(c);
        idx
    }

    pub(in crate::ferric_vm::compiler) fn emit_jump(&mut self, op: Op) -> usize {
        let idx = self.ops.len();
        self.ops.push(op);
        idx
    }

    pub(in crate::ferric_vm::compiler) fn patch_jump(&mut self, idx: usize) {
        let target = self.ops.len();
        match &mut self.ops[idx] {
            Op::Jump(t) | Op::JumpIfFalse(t) | Op::JumpIfTrue(t) | Op::JumpIfNullish(t) | Op::PushTry(t) => {
                *t = target;
            }
            _ => {}
        }
    }

    pub(in crate::ferric_vm::compiler) fn alloc_local(&mut self, sym: Sym) -> u16 {
        if let Some(&idx) = self.locals.get(&sym) {
            return idx;
        }
        let idx = self.locals.len() as u16;
        self.locals.insert(sym, idx);
        idx
    }

    pub(in crate::ferric_vm::compiler) fn get_or_capture_binding(&mut self, sym: Sym) -> Option<u16> {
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

    pub(in crate::ferric_vm::compiler) fn compile_items(&mut self, items: &[StatementListItem], keep_last_expr: bool) -> Result<(), String> {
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

    pub(in crate::ferric_vm::compiler) fn compile_decl(&mut self, decl: &Declaration) -> Result<(), String> {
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

}

pub(in crate::ferric_vm::compiler) fn compile_eval_body(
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

mod eval_module;
mod expr;
mod stmt;
pub use eval_module::*;
