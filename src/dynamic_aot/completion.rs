use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn switch_statement(
        &mut self,
        switch: &Switch,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        let value = self.expression(switch.val(), locals)?;
        let label = self.control_targets.len();
        writeln!(out, "{{\nlet switch_value = {value};").unwrap();
        let items = switch.cases().iter().flat_map(|case| case.body().statements())
            .cloned().collect::<Vec<_>>();
        let mut scope = locals.clone();
        self.declare_shared_scope(&items, &mut scope, out)?;
        out.push_str("let mut selected = None;\n");
        let mut default = switch.cases().len();
        for (index, case) in switch.cases().iter().enumerate() {
            if let Some(condition) = case.condition() {
                let condition = self.expression(condition, &scope)?;
                writeln!(
                    out,
                    "if selected.is_none() && switch_value.equals(&({condition})) {{ selected = Some({index}); }}"
                )
                .unwrap();
            } else {
                default = index;
            }
        }
        writeln!(out, "let selected = selected.unwrap_or({default});\n'js_target{label}: {{")
            .unwrap();
        self.control_targets.push(ControlTarget::Switch);
        for (index, case) in switch.cases().iter().enumerate() {
            writeln!(out, "if selected <= {index} {{").unwrap();
            for item in case.body().statements() {
                self.item(item, &mut scope, in_function, out)?;
            }
            out.push_str("}\n");
        }
        self.control_targets.pop();
        out.push_str("}\n}\n");
        Ok(())
    }

    pub(super) fn completion_block(
        &mut self,
        block: &Block,
        locals: &Locals,
        in_function: bool,
        parameter: Option<&Binding>,
        out: &mut String,
    ) -> Result<()> {
        let saved_depths = self.with_binding_depths.clone();
        let result = self.completion_block_inner(block, locals, in_function, parameter, out);
        self.with_binding_depths = saved_depths;
        result
    }

    pub(super) fn completion_block_inner(
        &mut self,
        block: &Block,
        locals: &Locals,
        in_function: bool,
        parameter: Option<&Binding>,
        out: &mut String,
    ) -> Result<()> {
        if self.asynchronous {
            out.push_str("(async {\n");
        } else {
            out.push_str("(|| -> JsResult<runtime::Completion> {\n");
        }
        let mut scope = locals.clone();
        if self.shared_bindings {
            self.declare_shared_scope(block.statement_list().statements(), &mut scope, out)?;
        }
        if let Some(parameter) = parameter {
            self.record_with_bindings(bound_names(parameter));
            for symbol in bound_names(parameter) {
                if !self.shared_bindings && (self.reserved(symbol) || self.functions.contains_key(&symbol)) {
                    return Err("catch binding shadows a native function or built-in".into());
                }
                scope.insert(symbol, true);
                if self.shared_bindings {
                    writeln!(out, "let v{} = runtime::Binding::uninitialized();", symbol.get()).unwrap();
                } else {
                    writeln!(out, "let mut v{} = Value::Undefined;", symbol.get()).unwrap();
                }
            }
            self.emit_bind(parameter, "thrown", &scope, BindMode::Initialize, out)?;
        }
        let boundary = self.completion_boundary.replace(self.control_targets.len());
        let result = self.statement_list(
            block.statement_list().statements(),
            &mut scope,
            in_function,
            out,
        );
        self.completion_boundary = boundary;
        result?;
        if self.asynchronous {
            out.push_str("Ok::<_, runtime::JsError>(runtime::Completion::Normal)\n}).await");
        } else {
            out.push_str("Ok(runtime::Completion::Normal)\n})()");
        }
        Ok(())
    }

    pub(super) fn try_statement(
        &mut self,
        statement: &Try,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        out.push_str("{\nlet mut completion = ");
        self.completion_block(statement.block(), locals, in_function, None, out)?;
        out.push_str(";\n");
        if let Some(catch) = statement.catch() {
            out.push_str(
                "if let Err(runtime::JsError::Thrown(thrown)) = completion {\ncompletion = ",
            );
            self.completion_block(catch.block(), locals, in_function, catch.parameter(), out)?;
            out.push_str(";\n}\n");
        }
        if let Some(finally) = statement.finally() {
            out.push_str("let cleanup = ");
            self.completion_block(finally.block(), locals, in_function, None, out)?;
            out.push_str(
                ";\nif !matches!(cleanup, Ok(runtime::Completion::Normal)) { completion = cleanup; }\n",
            );
        }
        self.emit_completion_dispatch(in_function, out);
        out.push_str("}\n");
        Ok(())
    }

    pub(super) fn emit_completion_dispatch(&self, in_function: bool, out: &mut String) {
        out.push_str("match completion? {\nruntime::Completion::Normal => {},\n");
        let return_code = if self.completion_boundary.is_some() {
            "return Ok(runtime::Completion::Return(value))"
        } else if in_function {
            "return Ok(value)"
        } else {
            "unreachable!()"
        };
        writeln!(out, "runtime::Completion::Return(value) => {return_code},").unwrap();
        for (variant, keyword, is_continue) in [("Break", "break", false), ("Continue", "continue", true)] {
            writeln!(out, "runtime::Completion::{variant}(idx) => match idx {{").unwrap();
            for (idx, target) in self.control_targets.iter().enumerate() {
                if is_continue && !matches!(target, ControlTarget::Loop(_)) {
                    continue;
                }
                let action = if self.completion_boundary.is_some_and(|b| idx < b) {
                    format!("return Ok(runtime::Completion::{variant}({idx}))")
                } else {
                    format!("{keyword} 'js_target{idx}")
                };
                writeln!(out, "{idx} => {action},").unwrap();
            }
            out.push_str("_ => unreachable!(),\n},\n");
        }
        out.push_str("}\n");
    }


}
