use super::*;

impl<'a> Emitter<'a> {
    pub(super) fn compile_expr(&mut self, expr: &Expression) -> Result<(), String> {
        match expr {
            Expression::This(_) => self.ops.push(Op::LoadThis),
            Expression::Literal(lit) => self.compile_literal_expr(lit)?,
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
            Expression::Call(call) => self.compile_call_expr(call)?,
            Expression::New(n) => {
                let call = n.call();
                self.compile_expr(call.function())?;
                for arg in call.args() {
                    self.compile_expr(arg)?;
                }
                self.ops.push(Op::New(call.args().len() as u16));
            }
            Expression::ArrowFunction(f) => self.compile_arrow_expr(f)?,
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

    fn compile_call_expr(&mut self, call: &boa_ast::expression::Call) -> Result<(), String> {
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
        Ok(())
    }

    fn compile_arrow_expr(&mut self, f: &boa_ast::function::ArrowFunction) -> Result<(), String> {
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
        Ok(())
    }

    fn compile_literal_expr(&mut self, lit: &boa_ast::expression::literal::Literal) -> Result<(), String> {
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
        Ok(())
    }
}
