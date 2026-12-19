use super::*;

fn scan_expr(
    expr: &Expression,
    loop_sym: Sym,
    facts: &Facts,
    locals: &Locals,
    candidates: &mut Vec<Sym>,
    has_mul: &mut bool,
    ok: &mut bool,
) {
    if !*ok {
        return;
    }
    match expr {
        Expression::Identifier(id) => {
            let s = id.sym();
            if s != loop_sym
                && locals.get(&s) == Some(&false)
                && matches!(facts.binding(s), Fact::Number | Fact::NumberOrUndefined)
                && !candidates.contains(&s)
            {
                candidates.push(s);
            }
        }
        Expression::Literal(lit) => {
            if !matches!(lit.kind(), LiteralKind::Int(_) | LiteralKind::Bool(_)) {
                *ok = false;
            }
        }
        Expression::Parenthesized(p) => {
            scan_expr(p.expression(), loop_sym, facts, locals, candidates, has_mul, ok)
        }
        Expression::Unary(u) => {
            if !matches!(u.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Not | UnaryOp::Tilde) {
                *ok = false;
            }
            scan_expr(u.target(), loop_sym, facts, locals, candidates, has_mul, ok);
        }
        Expression::Binary(b) => {
            match b.op() {
                BinaryOp::Arithmetic(ArithmeticOp::Add | ArithmeticOp::Sub | ArithmeticOp::Mod)
                | BinaryOp::Relational(_)
                | BinaryOp::Logical(
                    boa_ast::expression::operator::binary::LogicalOp::And
                        | boa_ast::expression::operator::binary::LogicalOp::Or,
                )
                | BinaryOp::Bitwise(_) => {}
                BinaryOp::Arithmetic(ArithmeticOp::Mul) => {
                    *has_mul = true;
                }
                _ => *ok = false,
            }
            scan_expr(b.lhs(), loop_sym, facts, locals, candidates, has_mul, ok);
            scan_expr(b.rhs(), loop_sym, facts, locals, candidates, has_mul, ok);
        }
        Expression::Conditional(c) => {
            scan_expr(c.condition(), loop_sym, facts, locals, candidates, has_mul, ok);
            scan_expr(c.if_true(), loop_sym, facts, locals, candidates, has_mul, ok);
            scan_expr(c.if_false(), loop_sym, facts, locals, candidates, has_mul, ok);
        }
        Expression::PropertyAccess(PropertyAccess::Simple(prop)) => {
            if let PropertyAccessField::Expr(k) = prop.field() {
                scan_expr(k, loop_sym, facts, locals, candidates, has_mul, ok);
            }
        }
        Expression::Assign(a) => {
            if let AssignTarget::Identifier(id) = a.lhs()
                && id.sym() == loop_sym
            {
                *ok = false;
            }
            if let AssignTarget::Access(PropertyAccess::Simple(prop)) = a.lhs()
                && let PropertyAccessField::Expr(k) = prop.field()
            {
                scan_expr(k, loop_sym, facts, locals, candidates, has_mul, ok);
            }
            scan_expr(a.rhs(), loop_sym, facts, locals, candidates, has_mul, ok);
        }
        Expression::Update(u) => {
            if let boa_ast::expression::operator::update::UpdateTarget::Identifier(id) = u.target()
                && candidates.contains(&id.sym())
            {
                *ok = false;
            }
        }
        _ => *ok = false,
    }
}

fn scan_stmt(
    stmt: &Statement,
    loop_sym: Sym,
    facts: &Facts,
    locals: &Locals,
    candidates: &mut Vec<Sym>,
    has_mul: &mut bool,
    ok: &mut bool,
) {
    if !*ok {
        return;
    }
    match stmt {
        Statement::Block(b) => {
            for item in b.statement_list().statements() {
                match item {
                    StatementListItem::Statement(s) => {
                        scan_stmt(s, loop_sym, facts, locals, candidates, has_mul, ok)
                    }
                    StatementListItem::Declaration(d) => {
                        if let boa_ast::Declaration::Lexical(l) = d.as_ref() {
                            for v in l.variable_list().as_ref() {
                                if let Some(init) = v.init() {
                                    scan_expr(init, loop_sym, facts, locals, candidates, has_mul, ok);
                                }
                            }
                        } else {
                            *ok = false;
                        }
                    }
                }
            }
        }
        Statement::If(i) => {
            scan_expr(i.cond(), loop_sym, facts, locals, candidates, has_mul, ok);
            scan_stmt(i.body(), loop_sym, facts, locals, candidates, has_mul, ok);
            if let Some(e) = i.else_node() {
                scan_stmt(e, loop_sym, facts, locals, candidates, has_mul, ok);
            }
        }
        Statement::ForLoop(inner) => {
            if let Some(boa_ast::statement::iteration::ForLoopInitializer::Lexical(l)) = inner.init() {
                for v in l.declaration().variable_list().as_ref() {
                    if let Some(init) = v.init() {
                        scan_expr(init, loop_sym, facts, locals, candidates, has_mul, ok);
                    }
                }
            }
            if let Some(c) = inner.condition() {
                scan_expr(c, loop_sym, facts, locals, candidates, has_mul, ok);
            }
            if let Some(f) = inner.final_expr() {
                scan_expr(f, loop_sym, facts, locals, candidates, has_mul, ok);
            }
            scan_stmt(inner.body(), loop_sym, facts, locals, candidates, has_mul, ok);
        }
        Statement::Expression(e) => {
            scan_expr(e, loop_sym, facts, locals, candidates, has_mul, ok)
        }
        Statement::Empty => {}
        _ => *ok = false,
    }
}


impl<'a> Compiler<'a> {
    pub(super) fn is_u31_mod_pure_expr(&self, expr: &Expression, in_mod_lhs: bool) -> bool {
        match unwrap_parens_expr(expr) {
            Expression::Identifier(_) => true,
            Expression::Literal(lit) => {
                matches!(lit.kind(), LiteralKind::Int(v) if *v >= 0 && i32::try_from(*v).is_ok())
            }
            Expression::Call(_) => self.is_floor_halving_expr(expr).is_some_and(|_| true) || {
                // Allow Math.floor(lhs / 2) where lhs is pure
                if let Expression::Call(call) = unwrap_parens_expr(expr)
                    && let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let Expression::Identifier(obj) = unwrap_parens_expr(prop.target())
                    && Some(obj.sym()) == self.intrinsics.math
                    && let PropertyAccessField::Const(method) = prop.field()
                    && self.interner.resolve_expect(method.sym()).utf8() == Some("floor")
                    && let [arg] = call.args()
                    && let Expression::Binary(div) = unwrap_parens_expr(arg)
                    && div.op() == BinaryOp::Arithmetic(ArithmeticOp::Div)
                    && matches!(
                        unwrap_parens_expr(div.rhs()),
                        Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::Int(2))
                    )
                {
                    self.is_u31_mod_pure_expr(div.lhs(), false)
                } else {
                    false
                }
            },
            Expression::Binary(bin) => match bin.op() {
                BinaryOp::Arithmetic(ArithmeticOp::Mod) => {
                    self.is_u31_mod_pure_expr(bin.lhs(), true)
                        && self.is_u31_mod_pure_expr(bin.rhs(), false)
                }
                BinaryOp::Arithmetic(ArithmeticOp::Mul) => {
                    in_mod_lhs
                        && self.is_u31_mod_pure_expr(bin.lhs(), false)
                        && self.is_u31_mod_pure_expr(bin.rhs(), false)
                }
                BinaryOp::Arithmetic(ArithmeticOp::Add | ArithmeticOp::Sub)
                | BinaryOp::Bitwise(
                    boa_ast::expression::operator::binary::BitwiseOp::And
                        | boa_ast::expression::operator::binary::BitwiseOp::Or
                        | boa_ast::expression::operator::binary::BitwiseOp::Xor,
                )
                | BinaryOp::Relational(_) => {
                    self.is_u31_mod_pure_expr(bin.lhs(), false)
                        && self.is_u31_mod_pure_expr(bin.rhs(), false)
                }
                _ => false,
            },
            Expression::Assign(assign) => {
                matches!(assign.lhs(), AssignTarget::Identifier(_))
                    && assign.op() == AssignOp::Assign
                    && self.is_u31_mod_pure_expr(assign.rhs(), false)
            }
            _ => false,
        }
    }

    pub(super) fn is_u31_mod_pure_stmt(&self, stmt: &Statement) -> bool {
        match stmt {
            Statement::Block(b) => self.is_u31_mod_pure_items(b.statement_list().statements()),
            Statement::If(branch) => {
                self.is_u31_mod_pure_expr(branch.cond(), false)
                    && self.is_u31_mod_pure_stmt(branch.body())
                    && branch
                        .else_node()
                        .is_none_or(|e| self.is_u31_mod_pure_stmt(e))
            }
            Statement::WhileLoop(w) => {
                self.is_u31_mod_pure_expr(w.condition(), false)
                    && self.is_u31_mod_pure_stmt(w.body())
            }
            Statement::Return(r) => r
                .target()
                .is_some_and(|e| self.is_u31_mod_pure_expr(e, false)),
            Statement::Expression(e) => self.is_u31_mod_pure_expr(e, false),
            _ => false,
        }
    }

    pub(super) fn is_u31_mod_pure_items(&self, items: &[StatementListItem]) -> bool {
        items.iter().all(|item| match item {
            StatementListItem::Statement(s) => self.is_u31_mod_pure_stmt(s),
            StatementListItem::Declaration(decl) => match decl.as_ref() {
                boa_ast::Declaration::Lexical(lex) => lex.variable_list().as_ref().iter().all(|v| {
                    matches!(v.binding(), Binding::Identifier(id) if matches!(self.facts.binding(id.sym()), Fact::Int | Fact::Number))
                        && v.init().is_some_and(|e| self.is_u31_mod_pure_expr(e, false))
                }),
                _ => false,
            },
        })
    }

    pub(super) fn try_emit_u31_mod_fast_path(
        &mut self,
        items: &[StatementListItem],
        param_facts: &[(Sym, Fact)],
        locals: &Locals,
        out: &mut String,
    ) -> Result<()> {
        if !self.specialize
            || self.shared_bindings
            || self.asynchronous
            || !self.returns_number
            || param_facts.is_empty()
            || !param_facts.iter().all(|(_, f)| *f == Fact::Number)
            || !self.is_u31_mod_pure_items(items)
        {
            return Ok(());
        }
        let pats: Vec<String> = (0..param_facts.len()).map(|i| format!("Some(_p{i})")).collect();
        let checks: Vec<String> = param_facts
            .iter()
            .map(|(sym, _)| format!("runtime::as_u31_int(v{})", sym.get()))
            .collect();
        writeln!(
            out,
            "if let ({}) = ({}) {{",
            pats.join(", "),
            checks.join(", ")
        )
        .unwrap();
        let saved = self.int_overrides.clone();
        for (i, (sym, _)) in param_facts.iter().enumerate() {
            let mut_kw = if locals.get(sym) == Some(&true) {
                "mut "
            } else {
                ""
            };
            writeln!(out, "let {mut_kw}v{}: i64 = _p{i};", sym.get()).unwrap();
            self.int_overrides.insert(*sym);
        }
        let mut fast_locals = locals.clone();
        self.statement_list(items, &mut fast_locals, true, out)?;
        self.int_overrides = saved;
        out.push_str("}\n");
        Ok(())
    }

    pub(super) fn try_emit_for_int_fast_path(
        &mut self,
        loop_: &boa_ast::statement::iteration::ForLoop,
        locals: &Locals,
        in_function: bool,
        out: &mut String,
    ) -> Result<bool> {
        use boa_ast::statement::iteration::ForLoopInitializer;
        let Some(ForLoopInitializer::Lexical(lex)) = loop_.init() else {
            return Ok(false);
        };
        let vars = lex.declaration().variable_list().as_ref();
        if vars.len() != 1 {
            return Ok(false);
        }
        let Binding::Identifier(loop_id) = vars[0].binding() else {
            return Ok(false);
        };
        let loop_sym = loop_id.sym();
        let loop_fact = self.facts.binding(loop_sym);
        if !matches!(loop_fact, Fact::Int | Fact::Number) {
            return Ok(false);
        }
        if loop_fact == Fact::Number {
            let Some(Expression::Update(upd)) = loop_.final_expr() else {
                return Ok(false);
            };
            if !matches!(
                upd.target(),
                boa_ast::expression::operator::update::UpdateTarget::Identifier(id) if id.sym() == loop_sym
            ) {
                return Ok(false);
            }
        }
        let Some(init_expr) = vars[0].init() else {
            return Ok(false);
        };

        // Collect immutable Number / NumberOrUndefined identifiers referenced in cond/final/body
        // and verify only integer-safe operations appear.
        let mut candidates: Vec<Sym> = Vec::new();
        let mut has_mul = false;
        let mut ok = true;

        if loop_fact == Fact::Number {
            scan_expr(init_expr, loop_sym, &self.facts, locals, &mut candidates, &mut has_mul, &mut ok);
        }
        if let Some(c) = loop_.condition() {
            scan_expr(c, loop_sym, &self.facts, locals, &mut candidates, &mut has_mul, &mut ok);
        }
        scan_stmt(loop_.body(), loop_sym, &self.facts, locals, &mut candidates, &mut has_mul, &mut ok);

        if !ok || (loop_fact == Fact::Int && candidates.is_empty()) || (has_mul && candidates.len() > 2) {
            return Ok(false);
        }
        if has_mul && loop_fact == Fact::Number {
            // Avoid overflow if the narrowed loop variable itself is multiplied.
            return Ok(false);
        }

        let mut checks = Vec::new();
        let mut pats = Vec::new();
        for (i, &sym) in candidates.iter().enumerate() {
            pats.push(format!("Some(_c{i})"));
            if self.facts.binding(sym) == Fact::NumberOrUndefined {
                checks.push(format!("v{}.and_then(runtime::as_i32_int)", sym.get()));
            } else {
                checks.push(format!("runtime::as_i32_int(v{})", sym.get()));
            }
        }
        let product_guard = if has_mul && candidates.len() == 2 {
            " && _c0.checked_mul(_c1).and_then(|n| i32::try_from(n).ok()).is_some()".to_owned()
        } else {
            String::new()
        };
        writeln!(
            out,
            "if let ({}) = ({}){product_guard} {{",
            pats.join(", "),
            checks.join(", ")
        )
        .unwrap();

        let saved = self.int_overrides.clone();
        for (i, &sym) in candidates.iter().enumerate() {
            writeln!(out, "let v{}: i64 = _c{i};", sym.get()).unwrap();
            self.int_overrides.insert(sym);
        }
        if loop_fact == Fact::Number {
            self.int_overrides.insert(loop_sym);
        }
        self.for_loop_inner(loop_, locals, in_function, out)?;
        self.int_overrides = saved;
        out.push_str("} else {\n");
        self.for_loop_inner(loop_, locals, in_function, out)?;
        out.push_str("}\n");
        Ok(true)
    }

}
