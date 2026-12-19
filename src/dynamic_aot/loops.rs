use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn for_loop_inner(
        &mut self,
        loop_: &boa_ast::statement::iteration::ForLoop,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<()> {
        out.push_str("{\n");
        let mut scope = locals.clone();
        let per_iteration = self.for_loop_init(loop_, &mut scope, in_function, out)?;
        let cond_code = match loop_.condition() {
            None => "true".to_owned(),
            Some(cond) if self.specialize && self.expr_fact(cond) == Fact::Boolean => {
                self.boolean_expression(cond, &scope)?
            }
            Some(cond) => format!("({}).truthy()", self.expression(cond, &scope)?),
        };
        writeln!(
            out,
            "let mut _for_first = true;\n'js_target{}: loop {{",
            self.control_targets.len(),
        )
        .unwrap();
        for name in per_iteration {
            writeln!(out, "v{name} = runtime::Binding::new(v{name}.get()?);").unwrap();
        }
        if let Some(final_expr) = loop_.final_expr() {
            if self.specialize {
                if let Expression::Assign(assign) = final_expr
                    && assign.op() == AssignOp::Assign
                    && let Some(stmt_code) = self.assign_statement(assign, &scope)?
                {
                    writeln!(out, "if !_for_first {{ {stmt_code} }}").unwrap();
                } else if matches!(final_expr, Expression::Update(_))
                    && self.expr_fact(final_expr) == Fact::Int
                {
                    writeln!(
                        out,
                        "if !_for_first {{ let _ = {}; }}",
                        self.int_expression(final_expr, &scope)?
                    )
                    .unwrap();
                } else if matches!(final_expr, Expression::Update(_))
                    && self.expr_fact(final_expr) == Fact::Number
                {
                    writeln!(
                        out,
                        "if !_for_first {{ let _ = {}; }}",
                        self.number_expression(final_expr, &scope)?
                    )
                    .unwrap();
                } else {
                    writeln!(
                        out,
                        "if !_for_first {{ let _ = {}; }}",
                        self.expression(final_expr, &scope)?
                    )
                    .unwrap();
                }
            } else {
                writeln!(
                    out,
                    "if !_for_first {{ let _ = {}; }}",
                    self.expression(final_expr, &scope)?
                )
                .unwrap();
            }
        }
        out.push_str("_for_first = false;\n");
        writeln!(out, "if !({cond_code}) {{ break; }}").unwrap();
        self.loop_body(loop_.body(), &scope, in_function, out)?;
        out.push_str("}\n}\n");
        Ok(())
    }

    pub(super) fn for_in_loop(&mut self, loop_: &boa_ast::statement::iteration::ForInLoop, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
        let target = self.expression(loop_.target(), locals)?;
        writeln!(out, "{{\nlet keys = runtime::for_in_keys({target})?;").unwrap();
        let mut scope = locals.clone();
        let mutable = !matches!(loop_.initializer(), IterableLoopInitializer::Const(_));
        if let IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) = loop_.initializer() {
            self.record_with_bindings(bound_names(binding));
            for sym in bound_names(binding) {
                if !self.shared_bindings && (self.reserved(sym) || self.functions.contains_key(&sym)) {
                    return Err("shadowed or reserved binding is outside the native subset".into());
                }
                scope.insert(sym, mutable);
            }
        }
        writeln!(out, "'js_target{}: for key_val in keys {{", self.control_targets.len()).unwrap();
        match loop_.initializer() {
            IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) => {
                for sym in bound_names(binding) {
                    if self.shared_bindings {
                        writeln!(out, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
                    } else {
                        writeln!(out, "let mut v{} = Value::Undefined;", sym.get()).unwrap();
                    }
                }
                self.emit_bind(binding, "key_val", &scope, BindMode::Initialize, out)?;
            }
            IterableLoopInitializer::Var(var) => {
                self.emit_bind(var.binding(), "key_val", &scope, BindMode::AssignVar, out)?;
            }
            IterableLoopInitializer::Identifier(ident) => {
                self.emit_bind_identifier(ident.sym(), "key_val", &scope, BindMode::AssignExpr, out)?;
            }
            IterableLoopInitializer::Pattern(pattern) => {
                self.emit_bind_pattern(pattern, "key_val", &scope, BindMode::AssignExpr, out)?;
            }
            IterableLoopInitializer::Access(access) => {
                self.emit_property_access_assign(access, "key_val", &scope, out)?;
            }
        }
        self.loop_body(loop_.body(), &scope, in_function, out)?;
        out.push_str("}\n}\n");
        Ok(())
    }

    pub(super) fn for_of_loop(&mut self, loop_: &boa_ast::statement::iteration::ForOfLoop, locals: &Locals, in_function: bool, out: &mut String) -> Result<()> {
        let mut scope = locals.clone();
        let mutable = !matches!(loop_.initializer(), IterableLoopInitializer::Const(_));
        let lexical = match loop_.initializer() {
            IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) => bound_names(binding),
            _ => Vec::new(),
        };
        if !self.shared_bindings && !lexical.is_empty() {
            let mut references = ReferencedNames::default();
            let _ = loop_.iterable().visit_with(&mut references);
            if lexical.iter().any(|name| references.bindings.contains(name)) {
                return Err("for-of iterable references a loop lexical binding".into());
            }
        }
        out.push_str("{\nlet iterable = {\n");
        for sym in &lexical {
            if !self.shared_bindings && (self.reserved(*sym) || self.functions.contains_key(sym)) {
                return Err("shadowed or reserved binding is outside the native subset".into());
            }
            scope.insert(*sym, mutable);
            if self.shared_bindings {
                writeln!(out, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
            }
        }
        self.record_with_bindings(lexical);
        let iterable = self.expression(loop_.iterable(), if self.shared_bindings { &scope } else { locals })?;
        writeln!(out, "{iterable} }};").unwrap();

        let (get_iterator, step, close) = if loop_.r#await() {
            ("get_async_iterator", "step_async().await", "close_async().await")
        } else {
            ("get_iterator", "step()", "close()")
        };
        let index = self.control_targets.len();
        writeln!(out, "let mut iter = runtime::{get_iterator}(&iterable)?;").unwrap();
        writeln!(out, "let completion = loop {{ let Some(elem_val) = iter.{step}? else {{ break Ok(runtime::Completion::Normal); }};").unwrap();
        if self.asynchronous {
            out.push_str("let iteration = async {\n");
        } else {
            out.push_str("let iteration = (|| -> JsResult<runtime::Completion> {\n");
        }
        let boundary = self.completion_boundary.replace(index + 1);
        let body_result = (|| -> Result<()> {
            match loop_.initializer() {
                IterableLoopInitializer::Let(binding) | IterableLoopInitializer::Const(binding) => {
                    for sym in bound_names(binding) {
                        if self.shared_bindings {
                            writeln!(out, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
                        } else {
                            writeln!(out, "let mut v{} = Value::Undefined;", sym.get()).unwrap();
                        }
                    }
                    self.emit_bind(binding, "elem_val", &scope, BindMode::Initialize, out)?;
                }
                IterableLoopInitializer::Var(var) => {
                    self.emit_bind(var.binding(), "elem_val", &scope, BindMode::AssignVar, out)?;
                }
                IterableLoopInitializer::Identifier(ident) => {
                    self.emit_bind_identifier(ident.sym(), "elem_val", &scope, BindMode::AssignExpr, out)?;
                }
                IterableLoopInitializer::Pattern(pattern) => {
                    self.emit_bind_pattern(pattern, "elem_val", &scope, BindMode::AssignExpr, out)?;
                }
                IterableLoopInitializer::Access(access) => {
                    self.emit_property_access_assign(access, "elem_val", &scope, out)?;
                }
            }
            self.loop_body(loop_.body(), &scope, in_function, out)
        })();
        self.completion_boundary = boundary;
        body_result?;
        out.push_str("Ok::<_, runtime::JsError>(runtime::Completion::Normal)\n");
        if self.asynchronous {
            out.push_str("}.await;\n");
        } else {
            out.push_str("})();\n");
        }
        writeln!(out, "match iteration {{ Ok(runtime::Completion::Normal) | Ok(runtime::Completion::Continue({index})) => {{}},").unwrap();
        writeln!(out, "Ok(runtime::Completion::Break({index})) => {{ iter.{close}?; break Ok(runtime::Completion::Normal); }},").unwrap();
        writeln!(out, "Ok(other) => {{ iter.{close}?; break Ok(other); }},").unwrap();
        writeln!(out, "Err(error) => {{ let _ = iter.{close}; break Err(error); }} }} }};").unwrap();
        self.emit_completion_dispatch(in_function, out);
        out.push_str("}\n");
        Ok(())
    }


    fn for_loop_init(&mut self, loop_: &boa_ast::statement::iteration::ForLoop, scope: &mut Locals, in_function: bool, out: &mut String) -> Result<Vec<usize>> {
        use boa_ast::statement::iteration::ForLoopInitializer;
        let mut per_iteration = Vec::new();
        if let Some(init) = loop_.init() {
            match init {
                ForLoopInitializer::Lexical(lex) => {
                    if self.shared_bindings
                        && let LexicalDeclaration::Let(variables) = lex.declaration()
                    {
                        for variable in variables.as_ref() {
                            if let Binding::Identifier(name) = variable.binding() {
                                per_iteration.push(name.sym().get());
                            }
                        }
                    }
                    let item = StatementListItem::Declaration(
                        boa_ast::Declaration::Lexical(lex.declaration().clone()).into(),
                    );
                    self.declare_shared_scope(std::slice::from_ref(&item), scope, out)?;
                    self.item(&item, scope, in_function, out)?;
                }
                ForLoopInitializer::Expression(expr) => {
                    writeln!(out, "let _ = {};", self.expression(expr, &scope)?).unwrap();
                }
                ForLoopInitializer::Var(declaration) if self.shared_bindings => {
                    self.variable_statement(declaration, &scope, out)?;
                }
                ForLoopInitializer::Var(_) => {
                    return Err("var in for-loop is outside the native subset".into());
                }
            }
        }
        Ok(per_iteration)
    }
}

pub(super) fn contains_assign_to(stmt: &Statement, target_sym: Sym) -> bool {
    use boa_ast::visitor::{VisitWith, Visitor};
    use std::ops::ControlFlow;
    struct Finder(Sym);
    impl<'a> Visitor<'a> for Finder {
        type BreakTy = ();
        fn visit_assign(
            &mut self,
            assign: &'a boa_ast::expression::operator::assign::Assign,
        ) -> ControlFlow<Self::BreakTy> {
            if let AssignTarget::Identifier(id) = assign.lhs()
                && id.sym() == self.0
            {
                return ControlFlow::Break(());
            }
            assign.visit_with(self)
        }
    }
    stmt.visit_with(&mut Finder(target_sym)).is_break()
}

