use super::*;

impl<'a> Emitter<'a> {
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
            Statement::If(if_stmt) => self.compile_if_stmt(if_stmt, keep_val)?,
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
            Statement::ForLoop(f) => self.compile_for_stmt(f, keep_val)?,
            Statement::Break(_) => {
                let j = self.emit_jump(Op::Jump(0));
                self.loops.last_mut().ok_or("break outside loop")?.breaks.push(j);
            }
            Statement::Continue(_) => {
                let j = self.emit_jump(Op::Jump(0));
                self.loops.last_mut().ok_or("continue outside loop")?.continues.push(j);
            }
            Statement::Try(t) => self.compile_try_stmt(t, keep_val)?,
            _ => return Err("FerricVM: unsupported statement".into()),
        }
        Ok(())
    }


    fn compile_for_stmt(&mut self, f: &boa_ast::statement::ForLoop, keep_val: bool) -> Result<(), String> {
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
        Ok(())
    }

    fn compile_try_stmt(&mut self, t: &boa_ast::statement::Try, keep_val: bool) -> Result<(), String> {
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
        Ok(())
    }

    fn compile_if_stmt(&mut self, if_stmt: &boa_ast::statement::If, keep_val: bool) -> Result<(), String> {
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
        Ok(())
    }
}
