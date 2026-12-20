use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn boolean_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()) == Fact::Boolean =>
            {
                return Ok(format!("v{}", name.sym().get()));
            }
            Expression::Literal(literal) => {
                if let LiteralKind::Bool(value) = literal.kind() {
                    return Ok(value.to_string());
                }
            }
            Expression::Parenthesized(inner) => {
                return self.boolean_expression(inner.expression(), locals);
            }
            Expression::Unary(unary) if unary.op() == UnaryOp::Not => {
                if self.specialize && self.facts.expression(unary.target()) == Fact::Boolean {
                    return Ok(format!(
                        "!({})",
                        self.boolean_expression(unary.target(), locals)?
                    ));
                }
            }
            Expression::Binary(binary) if self.specialize => {
                if let Some(code) = self.boolean_binary_expression(expr, binary, locals)? {
                    return Ok(code);
                }
            }
            Expression::Call(call) if self.specialize => {
                if let Some((generated, Fact::Boolean)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
            }
            _ => {}
        }
        Ok(format!("({}).truthy()", self.expression(expr, locals)?))
    }


    fn boolean_binary_expression(
        &self,
        expr: &Expression,
        binary: &boa_ast::expression::operator::Binary,
        locals: &Locals,
    ) -> Result<Option<String>> {
                let lf = self.expr_fact(binary.lhs());
                let rf = self.expr_fact(binary.rhs());
                match binary.op() {
                    BinaryOp::Relational(op) if lf == Fact::Int && rf == Fact::Int => {
                        if let Some(cmp) = numeric_comparison(op) {
                            let l = self.int_expression(binary.lhs(), locals)?;
                            let r = self.int_expression(binary.rhs(), locals)?;
                            return Ok(Some(format!("({l} {cmp} {r})")));
                        }
                    }
                    BinaryOp::Relational(op) if lf.is_number() && rf.is_number() => {
                        if let Some(cmp) = numeric_comparison(op) {
                            let l = self.number_expression(binary.lhs(), locals)?;
                            let r = self.number_expression(binary.rhs(), locals)?;
                            return Ok(Some(format!("({l} {cmp} {r})")));
                        }
                    }
                    BinaryOp::Relational(op)
                        if lf.is_numeric_or_undef() && rf.is_numeric_or_undef() =>
                    {
                        if let Some(sym) = aot_inference::narrow_defined(expr, self.intrinsics)
                            && locals.contains_key(&sym)
                            && self.facts.binding(sym) == Fact::NumberOrUndefined
                        {
                            return Ok(Some(format!("v{}.is_some()", sym.get())));
                        }
                        if matches!(
                            op,
                            RelationalOp::LessThan
                                | RelationalOp::LessThanOrEqual
                                | RelationalOp::GreaterThan
                                | RelationalOp::GreaterThanOrEqual
                        ) && let Some(cmp) = numeric_comparison(op)
                        {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(Some(format!(
                                "matches!(({l}, {r}), (Some(a), Some(b)) if a {cmp} b)"
                            )));
                        }
                        if op == RelationalOp::StrictEqual {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(Some(format!("({l} == {r})")));
                        }
                        if op == RelationalOp::StrictNotEqual {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(Some(format!("({l} != {r})")));
                        }
                    }
                    BinaryOp::Logical(LogicalOp::And)
                        if lf == Fact::Boolean && rf == Fact::Boolean =>
                    {
                        let l = self.boolean_expression(binary.lhs(), locals)?;
                        let r = self.boolean_expression(binary.rhs(), locals)?;
                        return Ok(Some(format!("({l} && {r})")));
                    }
                    BinaryOp::Logical(LogicalOp::Or)
                        if lf == Fact::Boolean && rf == Fact::Boolean =>
                    {
                        let l = self.boolean_expression(binary.lhs(), locals)?;
                        let r = self.boolean_expression(binary.rhs(), locals)?;
                        return Ok(Some(format!("({l} || {r})")));
                    }
                    _ => {}
                }
        Ok(None)
    }

    pub(super) fn array_ref_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()).is_array() =>
            {
                let sym = name.sym();
                if self.borrowed_arrays.contains(&sym) {
                    return Ok(format!("v{}", sym.get()));
                }
                return Ok(format!("&v{}", sym.get()));
            }
            Expression::Parenthesized(inner) => {
                return self.array_ref_expression(inner.expression(), locals);
            }
            _ => {}
        }
        Ok(format!("&({})", self.array_expression(expr, locals)?))
    }

    pub(super) fn array_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if let Some((sym, mode)) = self.vec_mode(expr) {
            return Ok(match mode {
                VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                    "runtime::ArrayHandle::packed(v{}.iter().map(|&x| f64::from(x)).collect())",
                    sym.get()
                ),
                VecMode::I64MutRef => format!(
                    "runtime::ArrayHandle::packed(v{}.iter().map(|&x| x as f64).collect())",
                    sym.get()
                ),
                _ => format!("runtime::ArrayHandle::packed(v{}.to_vec())", sym.get()),
            });
        }
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.facts.binding(name.sym()).is_array() =>
            {
                return Ok(format!("v{}.clone()", name.sym().get()));
            }
            Expression::Parenthesized(inner) => {
                return self.array_expression(inner.expression(), locals);
            }
            _ => {}
        }
        Ok(format!(
            "({}).array_handle()?",
            self.expression(expr, locals)?
        ))
    }

    pub(super) fn numeric_array_access(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<Option<(String, String)>> {
        if let PropertyAccess::Simple(property) = property
            && self.facts.expression(property.target()).is_array()
            && let PropertyAccessField::Expr(key) = property.field()
            && self.facts.expression(key).is_numeric_or_undef()
        {
            let receiver = self.array_ref_expression(property.target(), locals)?;
            let index = self.number_expression(key, locals)?;
            return Ok(Some((receiver, index)));
        }
        Ok(None)
    }

    pub(super) fn matrix_number_access(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<Option<(String, String, String)>> {
        if let PropertyAccess::Simple(outer) = property
            && let PropertyAccessField::Expr(col_expr) = outer.field()
            && self.facts.expression(col_expr).is_numeric_or_undef()
            && let Expression::PropertyAccess(PropertyAccess::Simple(inner)) =
                unwrap_parens_expr(outer.target())
            && self.facts.expression(inner.target()) == Fact::NumberMatrix
            && let PropertyAccessField::Expr(row_expr) = inner.field()
            && self.facts.expression(row_expr).is_numeric_or_undef()
        {
            let receiver = self.array_ref_expression(inner.target(), locals)?;
            let row = self.number_expression(row_expr, locals)?;
            let col = self.number_expression(col_expr, locals)?;
            return Ok(Some((receiver, row, col)));
        }
        Ok(None)
    }

    pub(super) fn number_opt_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name) => {
                let sym = name.sym();
                if locals.contains_key(&sym) {
                    let fact = self.binding_fact(sym);
                    if fact == Fact::NumberOrUndefined {
                        return Ok(format!("v{}", sym.get()));
                    }
                    if fact == Fact::Int {
                        return Ok(format!("Some(v{} as f64)", sym.get()));
                    } else if fact == Fact::Number {
                        return Ok(format!("Some(v{})", sym.get()));
                    }
                } else if self.name(sym) == Some("undefined") {
                    return Ok("None".into());
                }
            }
            Expression::Parenthesized(inner) => {
                return self.number_opt_expression(inner.expression(), locals);
            }
            Expression::PropertyAccess(property) if self.specialize => {
                if let Some((receiver, row, col)) = self.matrix_number_access(property, locals)? {
                    return Ok(format!("({receiver}).get_nested_number({row}, {col})?"));
                }
                if let PropertyAccess::Simple(prop) = property
                    && self.facts.expression(prop.target()).is_number_array()
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && self.expr_fact(key).is_numeric_or_undef()
                {
                    let target = unwrap_parens_expr(prop.target());
                    let key_is_int = self.expr_fact(key) == Fact::Int;
                    if let Some((sym, mode)) = self.vec_mode(target) {
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        };
                        if mode == VecMode::I64MutRef {
                            if key_is_int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(format!(
                                    "runtime::vec_i64_get_int({ref_code}, {idx}).map(|x| x as f64)"
                                ));
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(format!(
                                "runtime::vec_i64_get({ref_code}, {idx}).map(|x| x as f64)"
                            ));
                        }
                        if matches!(mode, VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef) {
                            if key_is_int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(format!(
                                    "runtime::vec_elem_get_int({ref_code}, {idx}).map(f64::from)"
                                ));
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(format!(
                                "runtime::vec_elem_get({ref_code}, {idx}).map(f64::from)"
                            ));
                        }
                        if key_is_int {
                            let idx = self.int_expression(key, locals)?;
                            return Ok(format!("runtime::vec_get_int({ref_code}, {idx})"));
                        }
                        let idx = self.number_expression(key, locals)?;
                        return Ok(format!("runtime::vec_get({ref_code}, {idx})"));
                    }
                    let receiver = self.array_ref_expression(target, locals)?;
                    if key_is_int {
                        let idx = self.int_expression(key, locals)?;
                        return Ok(format!("({receiver}).get_number_int({idx})?"));
                    }
                    let idx = self.number_expression(key, locals)?;
                    return Ok(format!("({receiver}).get_number({idx})?"));
                }
            }
            Expression::Call(call) if self.specialize => {
                if let Some((generated, Fact::NumberOrUndefined)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
                if let Some((generated, Fact::Number)) = self.named_call(call, locals)? {
                    return Ok(format!("Some({generated})"));
                }
            }
            _ => {}
        }
        if self.facts.expression(expr).is_number() {
            return Ok(format!("Some({})", self.number_expression(expr, locals)?));
        }
        Ok(format!(
            "{{ let _v = {}; match _v {{ Value::Undefined => None, _ => Some(_v.number()?) }} }}",
            self.expression(expr, locals)?
        ))
    }

    pub(super) fn int_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        match expr {
            Expression::Identifier(name)
                if locals.contains_key(&name.sym())
                    && self.binding_fact(name.sym()) == Fact::Int =>
            {
                return Ok(format!("v{}", name.sym().get()));
            }
            Expression::Literal(literal) => {
                if let LiteralKind::Int(value) = literal.kind() {
                    return Ok(format!("({}i64)", *value));
                }
            }
            Expression::Parenthesized(inner) => {
                return self.int_expression(inner.expression(), locals);
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()).is_array() =>
            {
                if let Some((sym, _)) = self.vec_mode(property.target()) {
                    return Ok(format!("(v{}.len() as i64)", sym.get()));
                }
                let receiver = self.array_ref_expression(property.target(), locals)?;
                return Ok(format!("({receiver}).len_int()"));
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if self.specialize
                    && let PropertyAccessField::Expr(key) = property.field()
                    && let Some((sym, mode)) = self.vec_mode(property.target())
                    && matches!(mode, VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef)
                    && self.facts.expression(key).is_numeric_or_undef() =>
            {
                return self.int_unboxed_vec_elem(sym, key, locals);
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()) == Fact::String =>
            {
                let receiver = self.value_ref_expression(property.target(), locals)?;
                return Ok(format!("runtime::str_len_int({receiver})?"));
            }
            Expression::Call(_) if !self.int_overrides.is_empty() && self.is_floor_halving_expr(expr).is_some() => {
                let lhs = self.is_floor_halving_expr(expr).unwrap();
                return Ok(format!("(({}) >> 1)", self.int_expression(lhs, locals)?));
            }
            Expression::Call(call) if self.facts.expression(expr) == Fact::Int => {
                if let Some((generated, Fact::Int)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
            }
            Expression::Unary(unary)
                if matches!(unary.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Tilde) =>
            {
                if let Some(code) = self.int_unary_expression(unary, locals)? {
                    return Ok(code);
                }
            }
            Expression::Conditional(cond)
                if self.specialize
                    && self.expr_fact(cond.condition()) == Fact::Boolean
                    && self.expr_fact(cond.if_true()) == Fact::Int
                    && self.expr_fact(cond.if_false()) == Fact::Int =>
            {
                let c = self.boolean_expression(cond.condition(), locals)?;
                let t = self.int_expression(cond.if_true(), locals)?;
                let f = self.int_expression(cond.if_false(), locals)?;
                return Ok(format!("(if {c} {{ {t} }} else {{ {f} }})"));
            }
            Expression::Update(update) => {
                if let Some(code) = self.int_update_expression(update, locals)? {
                    return Ok(code);
                }
            }
            Expression::Binary(binary) => {
                if let Some(code) = self.int_binary_expression(binary, locals)? {
                    return Ok(code);
                }
            }
            _ => {}
        }
        self.int_fallback_expression(expr, locals)
    }

    fn int_fallback_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if self.specialize {
            match self.facts.expression(expr) {
                Fact::Number => {
                    return Ok(format!(
                        "(runtime::to_i32({}) as i64)",
                        self.number_expression(expr, locals)?
                    ));
                }
                Fact::NumberOrUndefined => {
                    return Ok(format!(
                        "(runtime::to_i32(({}).unwrap_or(0.0)) as i64)",
                        self.number_opt_expression(expr, locals)?
                    ));
                }
                _ => {}
            }
        }
        Ok(format!(
            "(runtime::to_i32(({}).number()?) as i64)",
            self.expression(expr, locals)?
        ))
    }

    fn int_unboxed_vec_elem(
        &self,
        sym: Sym,
        key: &Expression,
        locals: &Locals,
    ) -> Result<String> {
        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
            format!("v{}", sym.get())
        } else {
            format!("&v{}", sym.get())
        };
        if self.expr_fact(key) == Fact::Int {
            let idx = self.int_expression(key, locals)?;
            return Ok(format!(
                "(runtime::vec_elem_get_int({ref_code}, {idx}).unwrap_or(0) as i64)"
            ));
        }
        let idx = self.number_expression(key, locals)?;
        Ok(format!(
            "(runtime::vec_elem_get({ref_code}, {idx}).unwrap_or(0) as i64)"
        ))
    }

    fn int_binary_expression(
        &self,
        binary: &boa_ast::expression::operator::Binary,
        locals: &Locals,
    ) -> Result<Option<String>> {
        let lf = self.expr_fact(binary.lhs());
        let rf = self.expr_fact(binary.rhs());
        match binary.op() {
            BinaryOp::Arithmetic(op) if lf == Fact::Int && rf == Fact::Int => {
                let l = self.int_expression(binary.lhs(), locals)?;
                let r = self.int_expression(binary.rhs(), locals)?;
                match op {
                    ArithmeticOp::Add => return Ok(Some(format!("({l}.wrapping_add({r}))"))),
                    ArithmeticOp::Sub => return Ok(Some(format!("({l}.wrapping_sub({r}))"))),
                    ArithmeticOp::Mul => return Ok(Some(format!("({l}.wrapping_mul({r}))"))),
                    ArithmeticOp::Mod => return Ok(Some(format!("(if {r} == 0 {{ 0 }} else {{ {l} % {r} }})"))),
                    _ => {}
                }
            }
            BinaryOp::Bitwise(bit_op) => {
                use boa_ast::expression::operator::binary::BitwiseOp;
                let l = self.int_expression(binary.lhs(), locals)?;
                let r = self.int_expression(binary.rhs(), locals)?;
                let expr = match bit_op {
                    BitwiseOp::And => format!("((({l} as i32) & ({r} as i32)) as i64)"),
                    BitwiseOp::Or => format!("((({l} as i32) | ({r} as i32)) as i64)"),
                    BitwiseOp::Xor => format!("((({l} as i32) ^ ({r} as i32)) as i64)"),
                    BitwiseOp::Shl => format!("((({l} as i32).wrapping_shl(({r} as u32) & 31)) as i64)"),
                    BitwiseOp::Shr => format!("((({l} as i32).wrapping_shr(({r} as u32) & 31)) as i64)"),
                    BitwiseOp::UShr => format!("((({l} as u32).wrapping_shr(({r} as u32) & 31)) as i64)"),
                };
                return Ok(Some(expr));
            }
            _ => {}
        }
        Ok(None)
    }

}
