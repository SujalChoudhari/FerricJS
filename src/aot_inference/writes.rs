use super::*;

#[derive(Default)]
pub(super) struct Writes<'a> {
    pub(super) bindings: BTreeMap<Sym, Vec<Option<&'a Expression>>>,
    pub(super) add_writes: BTreeMap<Sym, Vec<&'a Expression>>,
    pub(super) int_writes: BTreeSet<Sym>,
    pub(super) numeric_writes: BTreeSet<Sym>,
    pub(super) reassigned: BTreeSet<Sym>,
    pub(super) mutated_arrays: BTreeSet<Sym>,
    pub(super) escaped_arrays: BTreeSet<Sym>,
    pub(super) aliased_bindings: BTreeSet<Sym>,
    pub(super) array_method_calls: BTreeMap<Sym, Vec<Sym>>,
    pub(super) element_writes: BTreeMap<Sym, Vec<&'a Expression>>,
    pub(super) element_eq_idents: BTreeMap<Sym, Vec<Sym>>,
    pub(super) matrix_writes: BTreeMap<Sym, Vec<&'a Expression>>,
    pub(super) cond_array_aliases: BTreeMap<Sym, (Sym, Sym)>,
    pub(super) non_i32_array_writes: BTreeSet<Sym>,
    pub(super) non_i64_array_writes: BTreeSet<Sym>,
    pub(super) undef_sensitive: BTreeSet<Sym>,
    pub(super) non_numeric_value_uses: BTreeSet<Sym>,
    pub(super) value_alias_edges: Vec<(Sym, Sym)>,
    pub(super) calls: Vec<(Sym, &'a [Expression])>,
    pub(super) returns: Vec<Option<&'a Expression>>,
}

pub(super) fn unwrap_parens(mut expr: &Expression) -> &Expression {
    while let Expression::Parenthesized(inner) = expr {
        expr = inner.expression();
    }
    expr
}

impl<'a> Visitor<'a> for Writes<'a> {
    type BreakTy = ();

    fn visit_if(&mut self, branch: &'a If) -> ControlFlow<Self::BreakTy> {
        match literal_condition(branch.cond()) {
            Some(true) => self.visit_statement(branch.body()),
            Some(false) => {
                if let Some(otherwise) = branch.else_node() {
                    self.visit_statement(otherwise)?;
                }
                ControlFlow::Continue(())
            }
            None => branch.visit_with(self),
        }
    }

    fn visit_while_loop(&mut self, body: &'a WhileLoop) -> ControlFlow<Self::BreakTy> {
        if literal_condition(body.condition()) == Some(false) {
            return ControlFlow::Continue(());
        }
        body.visit_with(self)
    }

    fn visit_function_declaration(
        &mut self,
        _: &'a FunctionDeclaration,
    ) -> ControlFlow<Self::BreakTy> {
        // Named functions get a separate analysis with independent bindings.
        ControlFlow::Continue(())
    }

    fn visit_variable(&mut self, variable: &'a Variable) -> ControlFlow<Self::BreakTy> {
        if let Binding::Identifier(name) = variable.binding() {
            self.bindings
                .entry(name.sym())
                .or_default()
                .push(variable.init());
            if let Some(init) = variable.init()
                && let Expression::Identifier(source) = unwrap_parens(init)
            {
                // Either binding can change elements observed through the other.
                self.aliased_bindings.extend([name.sym(), source.sym()]);
                self.value_alias_edges.push((name.sym(), source.sym()));
            }
            if let Some(init) = variable.init()
                && let Expression::Conditional(cond) = unwrap_parens(init)
                && let Expression::Identifier(a) = unwrap_parens(cond.if_true())
                && let Expression::Identifier(b) = unwrap_parens(cond.if_false())
                && a.sym() != b.sym()
            {
                self.cond_array_aliases
                    .insert(name.sym(), (a.sym(), b.sym()));
                return cond.condition().visit_with(self);
            }
        }
        variable.visit_with(self)
    }

    fn visit_expression(&mut self, expression: &'a Expression) -> ControlFlow<Self::BreakTy> {
        if let Expression::Call(call) = expression {
            for arg in call.args() {
                if let Expression::Identifier(a) = unwrap_parens(arg) {
                    self.undef_sensitive.insert(a.sym());
                }
            }
            if let Expression::Identifier(name) = call.function() {
                self.calls.push((name.sym(), call.args()));
            } else if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                && let PropertyAccessField::Const(method_id) = prop.field()
            {
                let target = unwrap_parens(prop.target());
                if let Expression::Identifier(id) = target {
                    self.mutated_arrays.insert(id.sym());
                    self.array_method_calls
                        .entry(id.sym())
                        .or_default()
                        .push(method_id.sym());
                    for arg in call.args() {
                        self.element_writes.entry(id.sym()).or_default().push(arg);
                        if let Expression::Identifier(a) = unwrap_parens(arg) {
                            self.escaped_arrays.insert(a.sym());
                        }
                    }
                } else {
                    for arg in call.args() {
                        if let Expression::Identifier(a) = unwrap_parens(arg) {
                            self.escaped_arrays.insert(a.sym());
                            self.non_numeric_value_uses.insert(a.sym());
                        }
                    }
                    if let Expression::PropertyAccess(PropertyAccess::Simple(inner)) = target
                        && let Expression::Identifier(id) = unwrap_parens(inner.target())
                    {
                        for arg in call.args() {
                            self.matrix_writes.entry(id.sym()).or_default().push(arg);
                        }
                    }
                }
            } else {
                for arg in call.args() {
                    if let Expression::Identifier(a) = unwrap_parens(arg) {
                        self.escaped_arrays.insert(a.sym());
                        self.non_numeric_value_uses.insert(a.sym());
                    }
                }
            }
        } else if let Expression::ArrayLiteral(arr) = expression {
            for el in arr.as_ref().iter().flatten() {
                if let Expression::Identifier(id) = unwrap_parens(el) {
                    self.escaped_arrays.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
        } else if let Expression::ObjectLiteral(obj) = expression {
            for prop in obj.properties() {
                if let boa_ast::expression::literal::PropertyDefinition::Property(_, val) = prop
                    && let Expression::Identifier(id) = unwrap_parens(val)
                {
                    self.escaped_arrays.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
        } else if let Expression::Conditional(cond) = expression {
            for branch in [cond.if_true(), cond.if_false()] {
                if let Expression::Identifier(id) = unwrap_parens(branch) {
                    self.escaped_arrays.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
        } else if let Expression::Unary(unary) = expression
            && unary.op() == UnaryOp::TypeOf
        {
            if let Expression::Identifier(id) = unwrap_parens(unary.target()) {
                self.non_numeric_value_uses.insert(id.sym());
            }
        } else if let Expression::Binary(binary) = expression
            && matches!(
                binary.op(),
                BinaryOp::Relational(
                    RelationalOp::StrictEqual
                        | RelationalOp::StrictNotEqual
                        | RelationalOp::Equal
                        | RelationalOp::NotEqual
                ) | BinaryOp::Logical(LogicalOp::Coalesce)
            )
        {
            for side in [binary.lhs(), binary.rhs()] {
                if let Expression::Identifier(id) = unwrap_parens(side) {
                    self.undef_sensitive.insert(id.sym());
                    self.non_numeric_value_uses.insert(id.sym());
                }
            }
            for (a, b) in [(binary.lhs(), binary.rhs()), (binary.rhs(), binary.lhs())] {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = unwrap_parens(a)
                    && let Expression::Identifier(arr_id) = unwrap_parens(prop.target())
                    && let Expression::Identifier(rhs_id) = unwrap_parens(b)
                {
                    self.element_eq_idents
                        .entry(arr_id.sym())
                        .or_default()
                        .push(rhs_id.sym());
                }
            }
        } else if let Expression::Update(update) = expression {
            use boa_ast::expression::operator::update::UpdateTarget;
            match update.target() {
                UpdateTarget::Identifier(id) => {
                    self.reassigned.insert(id.sym());
                    self.int_writes.insert(id.sym());
                }
                UpdateTarget::PropertyAccess(PropertyAccess::Simple(prop)) => {
                    if let Expression::Identifier(id) = unwrap_parens(prop.target()) {
                        self.mutated_arrays.insert(id.sym());
                        self.non_i32_array_writes.insert(id.sym());
                        self.non_i64_array_writes.insert(id.sym());
                        self.element_writes.entry(id.sym()).or_default().push(expression);
                    }
                }
                _ => {}
            }
        }
        expression.visit_with(self)
    }

    fn visit_return(&mut self, node: &'a Return) -> ControlFlow<Self::BreakTy> {
        if let Some(expr) = node.target()
            && let Expression::Identifier(id) = unwrap_parens(expr)
        {
            self.escaped_arrays.insert(id.sym());
            self.undef_sensitive.insert(id.sym());
            self.non_numeric_value_uses.insert(id.sym());
        }
        self.returns.push(node.target());
        node.visit_with(self)
    }

    fn visit_assign(&mut self, assign: &'a Assign) -> ControlFlow<Self::BreakTy> {
        if let Expression::Identifier(id) = unwrap_parens(assign.rhs()) {
            self.escaped_arrays.insert(id.sym());
            match assign.lhs() {
                AssignTarget::Identifier(name) => {
                    self.value_alias_edges.push((name.sym(), id.sym()));
                }
                AssignTarget::Access(_) => {
                    self.non_numeric_value_uses.insert(id.sym());
                }
                _ => {}
            }
        }
        match assign.lhs() {
            AssignTarget::Identifier(name) => {
                self.reassigned.insert(name.sym());
                if assign.op() == AssignOp::Assign {
                    self.bindings
                        .entry(name.sym())
                        .or_default()
                        .push(Some(assign.rhs()));
                } else if assign.op() == AssignOp::Add {
                    self.add_writes
                        .entry(name.sym())
                        .or_default()
                        .push(assign.rhs());
                } else if matches!(
                    assign.op(),
                    AssignOp::Sub
                        | AssignOp::Mod
                        | AssignOp::And
                        | AssignOp::Or
                        | AssignOp::Xor
                        | AssignOp::Shl
                        | AssignOp::Shr
                        | AssignOp::Ushr
                ) {
                    self.bindings
                        .entry(name.sym())
                        .or_default()
                        .push(Some(assign.rhs()));
                    self.int_writes.insert(name.sym());
                } else {
                    self.numeric_writes.insert(name.sym());
                }
            }
            AssignTarget::Access(PropertyAccess::Simple(prop)) => {
                let target = unwrap_parens(prop.target());
                if let Expression::Identifier(ident) = target {
                    self.mutated_arrays.insert(ident.sym());
                    let is_i32_write = match assign.op() {
                        AssignOp::Assign => is_i32_expr_ast(assign.rhs()),
                        AssignOp::Or
                        | AssignOp::Xor
                        | AssignOp::And
                        | AssignOp::Shl
                        | AssignOp::Shr => true,
                        _ => false,
                    };
                    if !is_i32_write {
                        self.non_i32_array_writes.insert(ident.sym());
                    }
                    if assign.op() != AssignOp::Assign {
                        self.non_i64_array_writes.insert(ident.sym());
                    }
                    self.element_writes
                        .entry(ident.sym())
                        .or_default()
                        .push(assign.rhs());
                } else if let Expression::PropertyAccess(PropertyAccess::Simple(inner)) = target
                    && let Expression::Identifier(ident) = unwrap_parens(inner.target())
                {
                    self.matrix_writes
                        .entry(ident.sym())
                        .or_default()
                        .push(assign.rhs());
                }
            }
            _ => {}
        }
        assign.visit_with(self)
    }
}

pub(super) fn is_i32_expr_ast(expr: &Expression) -> bool {
    match unwrap_parens(expr) {
        Expression::Literal(lit) => matches!(lit.kind(), LiteralKind::Int(v) if i32::try_from(*v).is_ok()),
        Expression::Binary(bin) => matches!(bin.op(), BinaryOp::Bitwise(_)),
        Expression::Unary(u) => matches!(u.op(), UnaryOp::Tilde),
        _ => false,
    }
}


pub(super) fn is_pos_i32_const_expr(expr: &Expression, writes: &Writes<'_>) -> bool {
    match unwrap_parens(expr) {
        Expression::Literal(lit) => {
            matches!(lit.kind(), LiteralKind::Int(v) if *v > 0 && i32::try_from(*v).is_ok())
        }
        Expression::Identifier(id) => {
            let sym = id.sym();
            !writes.reassigned.contains(&sym)
                && writes.bindings.get(&sym).is_some_and(|b| {
                    matches!(b.as_slice(), [Some(init)] if matches!(
                        unwrap_parens(init),
                        Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::Int(v) if *v > 0 && i32::try_from(*v).is_ok())
                    ))
                })
        }
        _ => false,
    }
}

fn is_self_elem_or_i32(expr: &Expression, arr: Sym) -> bool {
    if is_i32_expr_ast(expr) {
        return true;
    }
    if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = unwrap_parens(expr)
        && let Expression::Identifier(id) = unwrap_parens(prop.target())
        && id.sym() == arr
        && matches!(prop.field(), PropertyAccessField::Expr(_))
    {
        return true;
    }
    false
}

fn non_neg_i32_const_value(expr: &Expression, writes: &Writes<'_>) -> Option<i64> {
    match unwrap_parens(expr) {
        Expression::Literal(lit) => match lit.kind() {
            LiteralKind::Int(v) if *v >= 0 && i32::try_from(*v).is_ok() => Some(i64::from(*v)),
            _ => None,
        },
        Expression::Identifier(id) => {
            let sym = id.sym();
            if writes.reassigned.contains(&sym) {
                return None;
            }
            writes.bindings.get(&sym).and_then(|b| match b.as_slice() {
                [Some(init)] => match unwrap_parens(init) {
                    Expression::Literal(lit) => match lit.kind() {
                        LiteralKind::Int(v) if *v >= 0 && i32::try_from(*v).is_ok() => {
                            Some(i64::from(*v))
                        }
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
        }
        _ => None,
    }
}

fn is_bounded_self_elem_or_const(expr: &Expression, arr: Sym, m: i64, writes: &Writes<'_>) -> bool {
    if non_neg_i32_const_value(expr, writes).is_some_and(|v| v < m) {
        return true;
    }
    matches!(
        unwrap_parens(expr),
        Expression::PropertyAccess(PropertyAccess::Simple(prop))
            if matches!(unwrap_parens(prop.target()), Expression::Identifier(id) if id.sym() == arr)
                && matches!(prop.field(), PropertyAccessField::Expr(_))
    )
}

pub(super) fn compute_i64_vec_mod_bound(
    arr: Sym,
    inits: &[Option<&Expression>],
    writes: &Writes<'_>,
    fill_sym: Option<Sym>,
) -> Option<i64> {
    let elem_writes = writes.element_writes.get(&arr)?;
    let mut mod_bound: Option<i64> = None;
    for &e in elem_writes {
        if let Expression::Binary(bin) = unwrap_parens(e)
            && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
            && let Some(m) = non_neg_i32_const_value(bin.rhs(), writes)
            && m > 0
        {
            match mod_bound {
                None => mod_bound = Some(m),
                Some(prev) if prev == m => {}
                Some(_) => return None,
            }
        }
    }
    let m = mod_bound?;
    let inits_ok = inits.iter().all(|opt| {
        let Some(expr) = opt else { return false };
        match unwrap_parens(expr) {
            Expression::ArrayLiteral(lit) => lit
                .as_ref()
                .iter()
                .all(|el| el.as_ref().is_some_and(|v| non_neg_i32_const_value(v, writes).is_some_and(|x| x < m))),
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let PropertyAccessField::Const(method) = prop.field()
                    && Some(method.sym()) == fill_sym
                    && let [arg] = call.args()
                {
                    non_neg_i32_const_value(arg, writes).is_some_and(|x| x < m)
                } else {
                    false
                }
            }
            _ => false,
        }
    });
    if !inits_ok {
        return None;
    }
    let writes_ok = elem_writes.iter().all(|&e| {
        if non_neg_i32_const_value(e, writes).is_some_and(|x| x < m) {
            return true;
        }
        if let Expression::Binary(bin) = unwrap_parens(e)
            && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
            && non_neg_i32_const_value(bin.rhs(), writes) == Some(m)
            && let Expression::Binary(inner) = unwrap_parens(bin.lhs())
            && inner.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
            && is_bounded_self_elem_or_const(inner.lhs(), arr, m, writes)
            && is_bounded_self_elem_or_const(inner.rhs(), arr, m, writes)
        {
            return true;
        }
        false
    });
    writes_ok.then_some(m)
}

pub(super) fn is_mod_bounded_i64_write(expr: &Expression, arr: Sym, writes: &Writes<'_>) -> bool {
    if is_i32_expr_ast(expr) {
        return true;
    }
    if let Expression::Binary(bin) = unwrap_parens(expr)
        && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
        && is_pos_i32_const_expr(bin.rhs(), writes)
    {
        let lhs = unwrap_parens(bin.lhs());
        if is_self_elem_or_i32(lhs, arr) {
            return true;
        }
        if let Expression::Binary(inner) = lhs
            && matches!(
                inner.op(),
                BinaryOp::Arithmetic(ArithmeticOp::Add | ArithmeticOp::Sub)
            )
            && is_self_elem_or_i32(inner.lhs(), arr)
            && is_self_elem_or_i32(inner.rhs(), arr)
        {
            return true;
        }
    }
    false
}
