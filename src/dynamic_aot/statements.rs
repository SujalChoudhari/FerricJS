use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn extract_cond_alias(item: &StatementListItem) -> Option<(Sym, &Expression, Sym, Sym, bool)> {
        let StatementListItem::Declaration(declaration) = item else {
            return None;
        };
        let Declaration::Lexical(lex) = declaration.as_ref() else {
            return None;
        };
        let (variables, mutable) = match lex {
            LexicalDeclaration::Let(v) => (v.as_ref(), true),
            LexicalDeclaration::Const(v) => (v.as_ref(), false),
            _ => return None,
        };
        let [variable] = variables else {
            return None;
        };
        let Binding::Identifier(name) = variable.binding() else {
            return None;
        };
        let init = variable.init()?;
        let Expression::Conditional(cond) = unwrap_parens_expr(init) else {
            return None;
        };
        let Expression::Identifier(a) = unwrap_parens_expr(cond.if_true()) else {
            return None;
        };
        let Expression::Identifier(b) = unwrap_parens_expr(cond.if_false()) else {
            return None;
        };
        Some((name.sym(), cond.condition(), a.sym(), b.sym(), mutable))
    }

    pub(super) fn statement_list(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        self.statement_list_with_parameters(items, locals, in_function, out, &Locals::new())
    }

    pub(super) fn statement_list_with_parameters(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
        parameters: &Locals,
    ) -> Result<()> {
        self.declare_shared_scope_with_parameters(items, locals, out, parameters)?;
        let has_using = items.iter().any(|item| {
            matches!(
                item,
                StatementListItem::Declaration(d)
                    if matches!(d.as_ref(), Declaration::Lexical(LexicalDeclaration::Using(_) | LexicalDeclaration::AwaitUsing(_)))
            )
        });
        if has_using {
            writeln!(out, "let mut _using_scope = runtime::extras::UsingScope::new();").unwrap();
        }
        let mut idx = 0;
        while idx < items.len() {
            if self.specialize
                && idx + 1 < items.len()
                && let Some((x, c1, a1, b1, m1)) = Self::extract_cond_alias(&items[idx])
                && let Some((y, c2, a2, b2, m2)) = Self::extract_cond_alias(&items[idx + 1])
                && a1 == b2
                && b1 == a2
                && ((self.facts.is_cond_ref_alias(x) && self.facts.is_cond_mut_alias(y))
                    || (self.facts.is_cond_mut_alias(x) && self.facts.is_cond_ref_alias(y)))
            {
                let cond = if self.facts.expression(c1) == Fact::Boolean {
                    self.boolean_expression(c1, locals)?
                } else {
                    format!("({}).truthy()", self.expression(c1, locals)?)
                };
                let cond2 = if self.facts.expression(c2) == Fact::Boolean {
                    self.boolean_expression(c2, locals)?
                } else {
                    format!("({}).truthy()", self.expression(c2, locals)?)
                };
                if cond == cond2 {
                    let is_u8 = self.facts.is_unboxed_u8_vec(a1);
                    let (ref_ty, mut_ty, ref_mode, mut_mode) = if is_u8 {
                        ("&[u8]", "&mut Vec<u8>", VecMode::U8Ref, VecMode::U8MutRef)
                    } else {
                        ("&[f64]", "&mut Vec<f64>", VecMode::Ref, VecMode::MutRef)
                    };
                    if self.facts.is_cond_ref_alias(x) {
                        writeln!(
                            out,
                            "let (v{}, v{}): ({ref_ty}, {mut_ty}) = if {cond} {{ (&v{}, &mut v{}) }} else {{ (&v{}, &mut v{}) }};",
                            x.get(),
                            y.get(),
                            a1.get(),
                            b1.get(),
                            b1.get(),
                            a1.get()
                        )
                        .unwrap();
                        self.unboxed_vec_params.insert(x, ref_mode);
                        self.unboxed_vec_params.insert(y, mut_mode);
                    } else {
                        writeln!(
                            out,
                            "let (v{}, v{}): ({mut_ty}, {ref_ty}) = if {cond} {{ (&mut v{}, &v{}) }} else {{ (&mut v{}, &v{}) }};",
                            x.get(),
                            y.get(),
                            a1.get(),
                            b1.get(),
                            b1.get(),
                            a1.get()
                        )
                        .unwrap();
                        self.unboxed_vec_params.insert(x, mut_mode);
                        self.unboxed_vec_params.insert(y, ref_mode);
                    }
                    self.binding(locals, x, m1)?;
                    self.binding(locals, y, m2)?;
                    idx += 2;
                    continue;
                }
            }
            self.item(&items[idx], locals, in_function, out)?;
            idx += 1;
        }
        if has_using {
            if self.asynchronous {
                writeln!(out, "_using_scope.dispose_async().await?;").unwrap();
            } else {
                writeln!(out, "_using_scope.dispose()?;").unwrap();
            }
        }
        Ok(())
    }

    pub(super) fn declare_shared_scope(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        out: &mut String,
    ) -> Result<()> {
        self.declare_shared_scope_with_parameters(items, locals, out, &Locals::new())
    }

    pub(super) fn declare_shared_scope_with_parameters(
        &mut self,
        items: &[StatementListItem],
        locals: &mut Locals,
        out: &mut String,
        parameters: &Locals,
    ) -> Result<()> {
        if !self.shared_bindings {
            return Ok(());
        }
        let mut declarations = Locals::new();
        for item in items {
            if let Some((symbol, _, _, _, _)) = general_function(item) {
                if !parameters.contains_key(&symbol) && !declarations.contains_key(&symbol) {
                    self.binding(&mut declarations, symbol, true)?;
                    writeln!(out, "let v{} = runtime::Binding::uninitialized();", symbol.get())
                        .unwrap();
                }
                continue;
            }
            let StatementListItem::Declaration(declaration) = item else {
                continue;
            };
            if let Declaration::ClassDeclaration(class) = declaration.as_ref() {
                let sym = class.name().sym();
                self.binding(&mut declarations, sym, true)?;
                writeln!(out, "let mut v{} = runtime::Binding::uninitialized();", sym.get())
                    .unwrap();
                continue;
            }
            let Declaration::Lexical(lexical) = declaration.as_ref() else {
                continue;
            };
            let (variables, mutable) = match lexical {
                LexicalDeclaration::Let(variables) => (variables, true),
                LexicalDeclaration::Const(variables)
                | LexicalDeclaration::Using(variables)
                | LexicalDeclaration::AwaitUsing(variables) => (variables, false),
            };
            for variable in variables.as_ref() {
                for name in bound_names(variable.binding()) {
                    self.binding(&mut declarations, name, mutable)?;
                    writeln!(out, "let mut v{} = runtime::Binding::uninitialized();", name.get())
                        .unwrap();
                }
            }
        }
        self.record_with_bindings(declarations.keys().copied());
        locals.extend(declarations);
        self.initialize_functions(items, locals, out)
    }

    pub(super) fn initialize_functions(&self, items: &[StatementListItem], locals: &Locals, out: &mut String) -> Result<()> {
        for (symbol, parameters, body, asynchronous, generator) in items.iter().filter_map(general_function) {
            let value = self.closure_gen(parameters, body, locals, asynchronous, generator, FunctionKind::Ordinary, None)?;
            let name = self.text(symbol);
            writeln!(out, "v{}.initialize(({value}).with_function_name({name}));", symbol.get()).unwrap();
        }
        Ok(())
    }

    pub(super) fn declare_var_scope(
        &self,
        names: impl IntoIterator<Item = Sym>,
        items: &[StatementListItem],
        parameters: &Locals,
        locals: &mut Locals,
        out: &mut String,
    ) -> Result<()> {
        let functions: BTreeSet<_> = items.iter().filter_map(general_function)
            .map(|(symbol, _, _, _, _)| symbol).collect();
        for symbol in names.into_iter().collect::<BTreeSet<_>>() {
            if parameters.contains_key(&symbol) || functions.contains(&symbol) {
                continue;
            }
            locals.insert(symbol, true);
            writeln!(out, "let v{} = runtime::Binding::new(Value::Undefined);", symbol.get())
                .unwrap();
        }
        Ok(())
    }

    pub(super) fn variable_statement(&self, declaration: &VarDeclaration, locals: &Locals, out: &mut String) -> Result<()> {
        for variable in declaration.0.as_ref() {
            match variable.binding() {
                Binding::Identifier(name) => {
                    if let Some(initializer) = variable.init() {
                        let value = self.expression(initializer, locals)?;
                        self.emit_bind_identifier(name.sym(), &value, locals, BindMode::AssignVar, out)?;
                    }
                }
                Binding::Pattern(pattern) => {
                    let initializer = variable.init().ok_or("var destructuring requires an initializer")?;
                    let value = self.expression(initializer, locals)?;
                    self.emit_bind_pattern(pattern, &value, locals, BindMode::AssignVar, out)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn item(
        &mut self,
        item: &StatementListItem,
        locals: &mut Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        match item {
            StatementListItem::Statement(statement) => {
                self.statement(statement, locals, in_function, out)
            }
            StatementListItem::Declaration(declaration) => {
                if self.shared_bindings && general_function(item).is_some() {
                    return Ok(());
                }
                if let Declaration::ClassDeclaration(class) = declaration.as_ref() {
                    let sym = class.name().sym();
                    let val = self.compile_class(
                        Some(sym),
                        None,
                        class.super_ref(),
                        class.constructor(),
                        class.elements(),
                        locals,
                    )?;
                    if self.shared_bindings {
                        writeln!(out, "v{}.initialize({val});", sym.get()).unwrap();
                    } else {
                        writeln!(out, "let v{} = {val};", sym.get()).unwrap();
                        self.binding(locals, sym, true)?;
                    }
                    return Ok(());
                }
                let Declaration::Lexical(declaration) = declaration.as_ref() else {
                    return Err(
                        "only top-level functions and lexical declarations can compile directly"
                            .into(),
                    );
                };
                let (variables, mutable, using_async) = match declaration {
                    LexicalDeclaration::Let(variables) => (variables, true, None),
                    LexicalDeclaration::Const(variables) => (variables, false, None),
                    LexicalDeclaration::Using(variables) => (variables, false, Some(false)),
                    LexicalDeclaration::AwaitUsing(variables) => (variables, false, Some(true)),
                };
                for variable in variables.as_ref() {
                    let Binding::Identifier(name) = variable.binding() else {
                        let init = variable.init().ok_or("destructuring declaration needs an initializer")?;
                        let rhs = self.expression(init, locals)?;
                        let Binding::Pattern(pattern) = variable.binding() else { unreachable!() };
                        if !self.shared_bindings {
                            for sym in bound_names(pattern) {
                                let modifier = if mutable { "mut " } else { "" };
                                writeln!(out, "let {modifier}v{};", sym.get()).unwrap();
                            }
                        }
                        self.emit_bind_pattern(pattern, &rhs, locals, BindMode::Initialize, out)?;
                        if !self.shared_bindings {
                            for sym in bound_names(pattern) {
                                self.binding(locals, sym, mutable)?;
                            }
                        }
                        continue;
                    };
                    let sym = name.sym();
                    let modifier = if mutable { "mut " } else { "" };
                    let fact = self.facts.binding(sym);
                    if self.specialize {
                        let explanation = match fact {
                            Fact::Number => "all inferred writes are numeric",
                            Fact::NumberOrUndefined => "all inferred writes are numeric or undefined",
                            Fact::Boolean => "all inferred writes are Boolean",
                            Fact::U8Array | Fact::NumberArray => "all inferred writes are numeric arrays",
                            Fact::NumberMatrix => "all inferred writes are 2D numeric arrays",
                            Fact::Array => {
                                "all inferred writes are arrays; the shared storage can change layout"
                            }
                            Fact::Mixed => "multiple types reach this binding",
                            _ => "no specialized representation proved",
                        };
                        writeln!(out, "// v{}: {explanation}", sym.get()).unwrap();
                    }
                    if fact == Fact::Int
                        || (!self.int_overrides.is_empty()
                            && fact == Fact::Number
                            && variable
                                .init()
                                .is_some_and(|init| self.expr_fact(init) == Fact::Int))
                    {
                        if !self.int_overrides.is_empty() && fact == Fact::Number {
                            self.int_overrides.insert(sym);
                        }
                        let init = variable
                            .init()
                            .ok_or("integer binding needs an initializer")?;
                        let rhs = self.int_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: i64 = {rhs};", sym.get()).unwrap();
                    } else if fact == Fact::Number {
                        let init = variable
                            .init()
                            .ok_or("numeric binding needs an initializer")?;
                        let rhs = self.number_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: f64 = {rhs};", sym.get()).unwrap();
                    } else if fact == Fact::NumberOrUndefined {
                        let rhs = variable
                            .init()
                            .map(|init| self.number_opt_expression(init, locals))
                            .transpose()?
                            .unwrap_or_else(|| "None".into());
                        writeln!(out, "let {modifier}v{}: Option<f64> = {rhs};", sym.get())
                            .unwrap();
                    } else if fact == Fact::Boolean {
                        let init = variable
                            .init()
                            .ok_or("Boolean binding needs an initializer")?;
                        let rhs = self.boolean_expression(init, locals)?;
                        writeln!(out, "let {modifier}v{}: bool = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_u8_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_typed_vec_init(init, locals, "u8")?;
                        writeln!(out, "let mut v{}: Vec<u8> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_i64_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_typed_vec_init(init, locals, "i64")?;
                        writeln!(out, "let mut v{}: Vec<i64> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_i32_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_typed_vec_init(init, locals, "i32")?;
                        writeln!(out, "let mut v{}: Vec<i32> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize && self.facts.is_unboxed_vec(sym) {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.unboxed_vec_init(init, locals)?;
                        writeln!(out, "let mut v{}: Vec<f64> = {rhs};", sym.get()).unwrap();
                    } else if self.specialize
                        && self.facts.is_cond_ref_alias(sym)
                        && let Some(init) = variable.init()
                        && let Expression::Conditional(cond) = unwrap_parens_expr(init)
                        && let Expression::Identifier(a) = unwrap_parens_expr(cond.if_true())
                        && let Expression::Identifier(b) = unwrap_parens_expr(cond.if_false())
                    {
                        let c = if self.facts.expression(cond.condition()) == Fact::Boolean {
                            self.boolean_expression(cond.condition(), locals)?
                        } else {
                            format!("({}).truthy()", self.expression(cond.condition(), locals)?)
                        };
                        let is_u8 = self.facts.is_unboxed_u8_vec(a.sym());
                        let slice_ty = if is_u8 { "&[u8]" } else { "&[f64]" };
                        writeln!(
                            out,
                            "let v{}: {slice_ty} = if {c} {{ &v{} }} else {{ &v{} }};",
                            sym.get(),
                            a.sym().get(),
                            b.sym().get()
                        )
                        .unwrap();
                        if is_u8 {
                            self.unboxed_vec_params.insert(sym, VecMode::U8Ref);
                        } else {
                            self.unboxed_vec_params.insert(sym, VecMode::Ref);
                        }
                    } else if fact.is_array() {
                        let init = variable
                            .init()
                            .ok_or("array binding needs an initializer")?;
                        let rhs = self.array_expression(init, locals)?;
                        writeln!(
                            out,
                            "let {modifier}v{}: runtime::ArrayHandle = {rhs};",
                            sym.get()
                        )
                        .unwrap();
                    } else {
                        let init = variable
                            .init()
                            .map(|expr| self.expression(expr, locals))
                            .transpose()?
                            .unwrap_or_else(|| "Value::Undefined".into());
                        let init = if let Some(is_async) = using_async {
                            format!("_using_scope.push({init}, {is_async})?")
                        } else {
                            init
                        };
                        if self.shared_bindings {
                            writeln!(out, "v{}.initialize({init});", sym.get())
                                .unwrap();
                        } else {
                            writeln!(out, "let {modifier}v{} = {init};", sym.get()).unwrap();
                        }
                    }
                    if !self.shared_bindings {
                        self.binding(locals, sym, mutable)?;
                    }
                }
                Ok(())
            }
        }
    }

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
            Statement::Expression(expr) => {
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
                writeln!(out, "let _ = {};", self.expression(expr, locals)?).unwrap()
            }
            Statement::WhileLoop(loop_) => {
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
            }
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
            Statement::Labelled(labelled) => {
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
            }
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
            Statement::If(branch) => {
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
            }
            Statement::Return(return_) if in_function => {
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
            }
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
