use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn precompile_vm_fn(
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

