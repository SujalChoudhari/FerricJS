use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn statement(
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

    pub(super) fn statement_inner(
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
            Statement::Expression(expr) => self.expression_statement(expr, locals, out)?,
            Statement::WhileLoop(loop_) => self.while_loop_statement(loop_, locals, in_function, out)?,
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
            Statement::Labelled(labelled) => self.labelled_statement(labelled, locals, in_function, out)?,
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
            Statement::If(branch) => self.if_statement(branch, locals, in_function, out)?,
            Statement::Return(return_) if in_function => self.return_statement(return_, locals, out)?,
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

    fn expression_statement(&mut self, expr: &Expression, locals: &Locals, out: &mut String) -> Result<()> {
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
        writeln!(out, "let _ = {};", self.expression(expr, locals)?).unwrap();
        Ok(())
    }

    fn if_statement(&mut self, branch: &boa_ast::statement::If, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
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
        Ok(())
    }

    fn return_statement(&self, return_: &boa_ast::statement::Return, locals: &Locals, out: &mut String) -> Result<()> {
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
        Ok(())
    }

    pub(super) fn loop_body(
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

    pub(super) fn transfer(&self, transfer: Transfer, label: Option<Sym>) -> Option<String> {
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

    fn while_loop_statement(&mut self, loop_: &boa_ast::statement::iteration::WhileLoop, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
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
        Ok(())
    }

    fn labelled_statement(&mut self, labelled: &boa_ast::statement::Labelled, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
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
        Ok(())
    }
}
