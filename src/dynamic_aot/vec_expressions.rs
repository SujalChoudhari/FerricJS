use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn value_ref_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        let u = unwrap_parens_expr(expr);
        if let Expression::Identifier(name) = u {
            let symbol = name.sym();
            if locals.contains_key(&symbol) {
                let fact = self.facts.binding(symbol);
                if !self.shared_bindings && !matches!(
                    fact,
                    Fact::Int
                        | Fact::Number
                        | Fact::NumberOrUndefined
                        | Fact::Boolean
                        | Fact::Array
                        | Fact::U8Array
                        | Fact::NumberArray
                        | Fact::NumberMatrix
                ) {
                    return Ok(format!("&v{}", symbol.get()));
                }
            }
        }
        Ok(format!("&({})", self.expression(expr, locals)?))
    }

    // Prepare a read/write reference before either the read or the RHS.
    pub(super) fn property_assignment_reference(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<(String, String, String)> {
        let strict = self.strict;
        Ok(match property {
            PropertyAccess::Private(access) => {
                let id = self.private_ids.get(&access.field().description())
                    .ok_or("undeclared private field")?;
                let target = self.expression(access.target(), locals)?;
                (
                    format!("let _target = {target};"),
                    format!("runtime::get_private_field(&_target, private_id{id})?"),
                    format!("runtime::set_private_field(&_target, private_id{id}, _value)?"),
                )
            }
            PropertyAccess::Super(access) => {
                let home = self.home_object.ok_or("super property write outside method")?;
                let key = match access.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(expr) => self.expression(expr, locals)?,
                };
                (
                    format!("let _receiver = {}; let _key = runtime::property_key({key})?; let _target = runtime::get_prototype_of({home}.clone())?;", self.receiver),
                    "runtime::get_property_key_with_receiver(&_target, &_key, &_receiver)?".into(),
                    format!("runtime::set_property_key_with_receiver(&_target, _key, _value, &_receiver, {strict})?"),
                )
            }
            PropertyAccess::Simple(access) => {
                // Reading an unboxed vector as a Value creates a copy, which
                // cannot serve as the target of a property write.
                if self.vec_mode(access.target()).is_some() {
                    return Err("property write requires a boxed array".into());
                }
                let (target, key) = self.property(property, locals)?;
                (
                    format!("let _target = {target}; let _raw_key = {key};
                        let _target = runtime::require_object_coercible(_target)?;
                        let _key = runtime::property_key(_raw_key)?;"),
                    "runtime::get_property_key_with_receiver(&_target, &_key, &_target)?".into(),
                    format!("runtime::set_property_key_with_receiver(&_target, _key, _value, &_target, {strict})?"),
                )
            }
        })
    }

    pub(super) fn property_ref(&self, property: &PropertyAccess, locals: &Locals) -> Result<(String, String)> {
        let PropertyAccess::Simple(property) = property else {
            return Err("unsupported property access".into());
        };
        let target = self.value_ref_expression(property.target(), locals)?;
        let key = match property.field() {
            PropertyAccessField::Const(name) => format!("&{}", self.text(name.sym())),
            PropertyAccessField::Expr(expression) => self.value_ref_expression(expression, locals)?,
        };
        Ok((target, key))
    }

    pub(super) fn property(&self, property: &PropertyAccess, locals: &Locals) -> Result<(String, String)> {
        let PropertyAccess::Simple(property) = property else {
            return Err("unsupported property access".into());
        };
        let target = self.expression(property.target(), locals)?;
        let key = match property.field() {
            PropertyAccessField::Const(name) => self.text(name.sym()),
            PropertyAccessField::Expr(expression) => self.expression(expression, locals)?,
        };
        Ok((target, key))
    }

    pub(super) fn vec_mode(&self, expr: &Expression) -> Option<(Sym, VecMode)> {
        if let Expression::Identifier(id) = unwrap_parens_expr(expr) {
            let sym = id.sym();
            if let Some(&mode) = self.unboxed_vec_params.get(&sym) {
                return Some((sym, mode));
            }
            if self.facts.is_cond_ref_alias(sym) {
                return Some((sym, VecMode::Ref));
            }
            if self.facts.is_cond_mut_alias(sym) {
                return Some((sym, VecMode::MutRef));
            }
            if self.facts.is_unboxed_u8_vec(sym) {
                return Some((sym, VecMode::U8MutRef));
            }
            if self.facts.is_unboxed_i64_vec(sym) {
                return Some((sym, VecMode::I64MutRef));
            }
            if self.facts.is_unboxed_i32_vec(sym) {
                return Some((sym, VecMode::I32MutRef));
            }
            if self.facts.is_unboxed_vec(sym) {
                return Some((sym, VecMode::MutRef));
            }
        }
        None
    }

    pub(super) fn binding_fact(&self, sym: Sym) -> Fact {
        if self.int_overrides.contains(&sym) {
            Fact::Int
        } else {
            self.facts.binding(sym)
        }
    }

    pub(super) fn is_floor_halving_expr<'b>(&self, expr: &'b Expression) -> Option<&'b Expression> {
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
            && self.expr_fact(div.lhs()) == Fact::Int
        {
            return Some(div.lhs());
        }
        None
    }

    pub(super) fn expr_fact(&self, expr: &Expression) -> Fact {
        if self.int_overrides.is_empty() {
            return self.facts.expression(expr);
        }
        match expr {
            Expression::Identifier(id) if self.int_overrides.contains(&id.sym()) => Fact::Int,
            Expression::Parenthesized(inner) => self.expr_fact(inner.expression()),
            Expression::Unary(unary)
                if matches!(unary.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Tilde)
                    && self.expr_fact(unary.target()) == Fact::Int =>
            {
                Fact::Int
            }
            Expression::Binary(bin) => match bin.op() {
                BinaryOp::Arithmetic(
                    ArithmeticOp::Add | ArithmeticOp::Sub | ArithmeticOp::Mul | ArithmeticOp::Mod,
                ) if self.expr_fact(bin.lhs()) == Fact::Int
                    && self.expr_fact(bin.rhs()) == Fact::Int =>
                {
                    Fact::Int
                }
                BinaryOp::Bitwise(_) => Fact::Int,
                BinaryOp::Relational(_)
                    if self.expr_fact(bin.lhs()) == Fact::Int
                        && self.expr_fact(bin.rhs()) == Fact::Int =>
                {
                    Fact::Boolean
                }
                _ => self.facts.expression(expr),
            },
            Expression::Conditional(cond)
                if self.expr_fact(cond.if_true()) == Fact::Int
                    && self.expr_fact(cond.if_false()) == Fact::Int =>
            {
                Fact::Int
            }
            Expression::Update(update) => {
                use boa_ast::expression::operator::update::UpdateTarget;
                if let UpdateTarget::Identifier(id) = update.target()
                    && self.int_overrides.contains(&id.sym())
                {
                    Fact::Int
                } else {
                    self.facts.expression(expr)
                }
            }
            Expression::Call(_) if self.is_floor_halving_expr(expr).is_some() => Fact::Int,
            _ => self.facts.expression(expr),
        }
    }

    pub(super) fn unboxed_typed_vec_init(
        &self,
        expr: &Expression,
        locals: &Locals,
        elem_ty: &str,
    ) -> Result<String> {
        let cast = |code: String| -> String {
            if elem_ty == "i64" {
                code
            } else {
                format!("({code} as {elem_ty})")
            }
        };
        match unwrap_parens_expr(expr) {
            Expression::ArrayLiteral(arr) => {
                let values = arr
                    .as_ref()
                    .iter()
                    .flatten()
                    .map(|e| Ok(cast(self.int_expression(e, locals)?)))
                    .collect::<Result<Vec<_>>>()?;
                Ok(format!("vec![{}]", values.join(", ")))
            }
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let [val_arg] = call.args()
                    && let Some(len_arg) = array_ctor_single_arg(prop.target(), self.intrinsics)
                {
                    let len_code = self.number_expression(len_arg, locals)?;
                    let val_code = cast(self.int_expression(val_arg, locals)?);
                    return Ok(format!(
                        "vec![{val_code}; runtime::to_u32({len_code}) as usize]"
                    ));
                }
                Err(format!("unsupported unboxed {elem_ty} vec initializer").into())
            }
            _ => Err(format!("unsupported unboxed {elem_ty} vec initializer").into()),
        }
    }

    pub(super) fn try_i64_vec_expr(&self, expr: &Expression, locals: &Locals) -> Result<Option<String>> {
        let u = unwrap_parens_expr(expr);
        if self.expr_fact(u) == Fact::Int {
            return Ok(Some(self.int_expression(u, locals)?));
        }
        match u {
            Expression::PropertyAccess(PropertyAccess::Simple(prop))
                if let PropertyAccessField::Expr(key) = prop.field()
                    && let Some((sym, VecMode::I64MutRef)) = self.vec_mode(prop.target())
                    && self.expr_fact(key).is_numeric_or_undef() =>
            {
                let ref_code = format!("&v{}", sym.get());
                if self.expr_fact(key) == Fact::Int {
                    let idx = self.int_expression(key, locals)?;
                    return Ok(Some(format!(
                        "runtime::vec_i64_get_int({ref_code}, {idx}).unwrap_or(0)"
                    )));
                }
                let idx = self.number_expression(key, locals)?;
                return Ok(Some(format!(
                    "runtime::vec_i64_get({ref_code}, {idx}).unwrap_or(0)"
                )));
            }
            Expression::Binary(bin) => {
                if let BinaryOp::Arithmetic(op) = bin.op()
                    && matches!(
                        op,
                        ArithmeticOp::Add | ArithmeticOp::Sub | ArithmeticOp::Mod
                    )
                    && let Some(l) = self.try_i64_vec_expr(bin.lhs(), locals)?
                    && let Some(r) = self.try_i64_vec_expr(bin.rhs(), locals)?
                {
                    let code = match op {
                        ArithmeticOp::Add => format!("({l}.wrapping_add({r}))"),
                        ArithmeticOp::Sub => format!("({l}.wrapping_sub({r}))"),
                        ArithmeticOp::Mod => format!("(if {r} == 0 {{ 0 }} else {{ {l} % {r} }})"),
                        _ => unreachable!(),
                    };
                    return Ok(Some(code));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    pub(super) fn unboxed_vec_init(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match unwrap_parens_expr(expr) {
            Expression::ArrayLiteral(arr) => {
                let values = arr
                    .as_ref()
                    .iter()
                    .flatten()
                    .map(|e| self.number_expression(e, locals))
                    .collect::<Result<Vec<_>>>()?;
                Ok(format!("vec![{}]", values.join(", ")))
            }
            Expression::Call(call) => {
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let [val_arg] = call.args()
                    && let Some(len_arg) = array_ctor_single_arg(prop.target(), self.intrinsics)
                {
                    let len_code = self.number_expression(len_arg, locals)?;
                    let val_code = self.number_expression(val_arg, locals)?;
                    return Ok(format!(
                        "vec![{val_code}; runtime::to_u32({len_code}) as usize]"
                    ));
                }
                Err("unsupported unboxed vec initializer".into())
            }
            _ => Err("unsupported unboxed vec initializer".into()),
        }
    }
}


