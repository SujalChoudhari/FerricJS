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
                self.statement(statement, locals, in_function, out)?;
            }
            StatementListItem::Declaration(declaration) => {
                if !self.shared_bindings || general_function(item).is_none() {
                    self.declaration_item(declaration, locals, out)?;
                }
            }
        }
        Ok(())
    }

    fn declaration_item(
        &mut self,
        declaration: &Declaration,
        locals: &mut Locals,
        out: &mut String,
    ) -> Result<()> {
        if let Declaration::ClassDeclaration(class) = declaration {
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
        let Declaration::Lexical(declaration) = declaration else {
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
            self.lexical_variable_item(variable, mutable, using_async, locals, out)?;
        }
        Ok(())
    }

    fn lexical_variable_item(
        &mut self,
        variable: &boa_ast::declaration::Variable,
        mutable: bool,
        using_async: Option<bool>,
        locals: &mut Locals,
        out: &mut String,
    ) -> Result<()> {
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
            return Ok(());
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
        if self.lexical_specialized_binding(variable, sym, fact, modifier, locals, out)?.is_none() {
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
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lexical_specialized_binding(
        &mut self,
        variable: &boa_ast::declaration::Variable,
        sym: Sym,
        fact: Fact,
        modifier: &str,
        locals: &Locals,
        out: &mut String,
    ) -> Result<Option<()>> {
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
            self.emit_cond_ref_alias_binding(out, sym, cond, a.sym(), b.sym(), locals)?;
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
            return Ok(None);
        }
        Ok(Some(()))
    }

    fn emit_cond_ref_alias_binding(
        &mut self,
        out: &mut String,
        sym: Sym,
        cond: &boa_ast::expression::operator::Conditional,
        a_sym: Sym,
        b_sym: Sym,
        locals: &Locals,
    ) -> Result<()> {
        let c = if self.facts.expression(cond.condition()) == Fact::Boolean {
            self.boolean_expression(cond.condition(), locals)?
        } else {
            format!("({}).truthy()", self.expression(cond.condition(), locals)?)
        };
        let is_u8 = self.facts.is_unboxed_u8_vec(a_sym);
        let slice_ty = if is_u8 { "&[u8]" } else { "&[f64]" };
        writeln!(
            out,
            "let v{}: {slice_ty} = if {c} {{ &v{} }} else {{ &v{} }};",
            sym.get(),
            a_sym.get(),
            b_sym.get()
        )
        .unwrap();
        self.unboxed_vec_params
            .insert(sym, if is_u8 { VecMode::U8Ref } else { VecMode::Ref });
        Ok(())
    }
}
