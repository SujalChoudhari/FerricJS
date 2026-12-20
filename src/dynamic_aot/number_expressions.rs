use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn number_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if self.specialize && self.expr_fact(expr) == Fact::Int {
            return Ok(format!("({} as f64)", self.int_expression(expr, locals)?));
        }
        match expr {
            Expression::Identifier(name) if locals.contains_key(&name.sym()) => {
                let fact = self.facts.binding(name.sym());
                if fact == Fact::Number {
                    return Ok(format!("v{}", name.sym().get()));
                }
                if fact == Fact::NumberOrUndefined {
                    return Ok(format!("v{}.unwrap_or(f64::NAN)", name.sym().get()));
                }
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property))
                if self.facts.expression(expr) == Fact::Number =>
            {
                if let Some(code) = self.number_property_expression(property, locals)? {
                    return Ok(code);
                }
            }
            Expression::Call(call) if self.facts.expression(expr).is_number() => {
                if let Some(code) = self.number_call_expression(call, locals)? {
                    return Ok(code);
                }
            }
            Expression::Literal(literal) => {
                let value = match literal.kind() {
                    LiteralKind::Int(value) => Some(f64::from(*value)),
                    LiteralKind::Num(value) => Some(*value),
                    _ => None,
                };
                if let Some(value) = value {
                    return Ok(format!("f64::from_bits({})", value.to_bits()));
                }
            }
            Expression::Parenthesized(inner) => {
                return self.number_expression(inner.expression(), locals);
            }
            Expression::Unary(unary)
                if matches!(unary.op(), UnaryOp::Plus | UnaryOp::Minus | UnaryOp::Tilde) =>
            {
                let inner = self.number_expression(unary.target(), locals)?;
                return Ok(match unary.op() {
                    UnaryOp::Plus => inner,
                    UnaryOp::Minus => format!("(-({inner}))"),
                    UnaryOp::Tilde => format!("runtime::bit_not({inner})"),
                    _ => unreachable!(),
                });
            }
            Expression::Conditional(cond)
                if self.specialize && self.facts.expression(cond.condition()) == Fact::Boolean =>
            {
                let c = self.boolean_expression(cond.condition(), locals)?;
                let t = self.number_expression(cond.if_true(), locals)?;
                let f = self.number_expression(cond.if_false(), locals)?;
                return Ok(format!("(if {c} {{ {t} }} else {{ {f} }})"));
            }
            Expression::Update(update) => {
                if let Some(code) = self.number_update_expression(update, locals)? {
                    return Ok(code);
                }
            }
            Expression::Binary(binary)
                if let BinaryOp::Arithmetic(operation) = binary.op()
                    && self.facts.expression(binary.lhs()).is_numeric_or_undef()
                    && self.facts.expression(binary.rhs()).is_numeric_or_undef() =>
            {
                if let Some(code) = self.number_arithmetic_binary(binary, operation, locals)? {
                    return Ok(code);
                }
            }
            Expression::Binary(binary) if let BinaryOp::Bitwise(bit_op) = binary.op() => {
                let left = self.number_expression(binary.lhs(), locals)?;
                let right = self.number_expression(binary.rhs(), locals)?;
                let helper = bitwise_helper(bit_op);
                return Ok(format!("runtime::{helper}({left}, {right})"));
            }
            Expression::Call(call) if self.specialize => {
                if let Some(code) = self.number_char_code_at(call, locals)? {
                    return Ok(code);
                }
            }
            _ => {}
        }
        if self.facts.expression(expr) == Fact::NumberOrUndefined {
            return Ok(format!(
                "({}).unwrap_or(f64::NAN)",
                self.number_opt_expression(expr, locals)?
            ));
        }
        Ok(format!("({}).number()?", self.expression(expr, locals)?))
    }

    fn number_char_code_at(
        &self,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<Option<String>> {
        if let Expression::PropertyAccess(PropertyAccess::Simple(property)) = call.function()
            && let PropertyAccessField::Const(name) = property.field()
            && Some(name.sym()) == self.intrinsics.char_code_at
            && let [arg] = call.args()
            && self.facts.expression(arg) == Fact::Int
        {
            let receiver = self.expression(property.target(), locals)?;
            let idx = self.int_expression(arg, locals)?;
            return Ok(Some(format!("runtime::str_char_code_at(&({receiver}), {idx})?")));
        }
        Ok(None)
    }

    fn number_arithmetic_binary(
        &self,
        binary: &boa_ast::expression::operator::Binary,
        operation: ArithmeticOp,
        locals: &Locals,
    ) -> Result<Option<String>> {
        if operation == ArithmeticOp::Exp {
            let left = self.number_expression(binary.lhs(), locals)?;
            let right = self.number_expression(binary.rhs(), locals)?;
            return Ok(Some(format!("runtime::number_pow({left}, {right})")));
        }
        if operation == ArithmeticOp::Mod {
            let left = self.number_expression(binary.lhs(), locals)?;
            if self.facts.expression(binary.rhs()) == Fact::Int {
                let right = self.int_expression(binary.rhs(), locals)?;
                return Ok(Some(format!("runtime::fmod_fast_int({left}, {right})")));
            }
            let right = self.number_expression(binary.rhs(), locals)?;
            return Ok(Some(format!("runtime::fmod_fast({left}, {right})")));
        }
        if let Some(operator) = arithmetic(operation) {
            let left = self.number_expression(binary.lhs(), locals)?;
            let right = self.number_expression(binary.rhs(), locals)?;
            return Ok(Some(format!("({left} {operator} {right})")));
        }
        Ok(None)
    }

    fn number_call_expression(
        &self,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<Option<String>> {
                if let Some((generated, Fact::Number)) = self.named_call(call, locals)? {
                    return Ok(Some(generated));
                }
                if let Some((generated, Fact::Int)) = self.named_call(call, locals)? {
                    return Ok(Some(format!("({generated} as f64)")));
                }
                if self.specialize
                    && let Expression::PropertyAccess(PropertyAccess::Simple(property)) =
                        call.function()
                    && let PropertyAccessField::Const(name) = property.field()
                    && Some(name.sym()) == self.intrinsics.char_code_at
                    && let [arg] = call.args()
                    && self.facts.expression(arg) == Fact::Int
                {
                    let receiver = self.value_ref_expression(property.target(), locals)?;
                    let idx = self.int_expression(arg, locals)?;
                    return Ok(Some(format!("runtime::str_char_code_at({receiver}, {idx})?")));
                }
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let Expression::Identifier(obj) = prop.target()
                    && Some(obj.sym()) == self.intrinsics.math
                    && let PropertyAccessField::Const(method) = prop.field()
                    && let Some(mname) = self.name(method.sym())
                {
                    match (mname, call.args()) {
                        ("abs", [a]) => {
                            return Ok(Some(format!("({}).abs()", self.number_expression(a, locals)?)));
                        }
                        ("floor", [a]) => {
                            if let Expression::Binary(bin) = unwrap_parens_expr(a)
                                && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Div)
                                && let Expression::Literal(lit) = unwrap_parens_expr(bin.rhs())
                                && let LiteralKind::Int(k) = lit.kind()
                                && *k > 0
                                && !(*k as u64).is_power_of_two()
                            {
                                return Ok(Some(format!(
                                    "runtime::floor_div_const({}, {k}i64)",
                                    self.number_expression(bin.lhs(), locals)?
                                )));
                            }
                            return Ok(Some(format!("({}).floor()", self.number_expression(a, locals)?)));
                        }
                        ("ceil", [a]) => {
                            return Ok(Some(format!("({}).ceil()", self.number_expression(a, locals)?)));
                        }
                        ("trunc", [a]) => {
                            return Ok(Some(format!("({}).trunc()", self.number_expression(a, locals)?)));
                        }
                        ("sqrt", [a]) => {
                            return Ok(Some(format!("({}).sqrt()", self.number_expression(a, locals)?)));
                        }
                        _ => {}
                    }
                }
        Ok(None)
    }

    fn number_update_expression(
        &self,
        update: &boa_ast::expression::operator::Update,
        locals: &Locals,
    ) -> Result<Option<String>> {
                use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
                let delta = match update.op() {
                    UpdateOp::IncrementPre | UpdateOp::IncrementPost => "1.0",
                    UpdateOp::DecrementPre | UpdateOp::DecrementPost => "-1.0",
                };
                let is_post = matches!(
                    update.op(),
                    UpdateOp::IncrementPost | UpdateOp::DecrementPost
                );
                match update.target() {
                    UpdateTarget::Identifier(name)
                        if locals.get(&name.sym()) == Some(&true)
                            && self.facts.binding(name.sym()) == Fact::Number =>
                    {
                        let id = name.sym().get();
                        return Ok(Some(if is_post {
                            format!("{{ let _old = v{id}; v{id} = _old + {delta}; _old }}")
                        } else {
                            format!("{{ v{id} = v{id} + {delta}; v{id} }}")
                        }));
                    }
                    UpdateTarget::PropertyAccess(PropertyAccess::Simple(prop)) => {
                        if let PropertyAccessField::Expr(key) = prop.field()
                            && let Some((sym, VecMode::MutRef)) = self.vec_mode(prop.target())
                            && self.facts.expression(key).is_numeric_or_undef()
                        {
                            let id = sym.get();
                            let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                                format!("v{id}")
                            } else {
                                format!("&mut v{id}")
                            };
                            if self.facts.expression(key) == Fact::Int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(Some(if is_post {
                                    format!(
                                        "{{ let _idx = {idx}; let _old = runtime::vec_get_int({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set_int({ref_code}, _idx, _old + {delta})?; _old }}"
                                    )
                                } else {
                                    format!(
                                        "{{ let _idx = {idx}; let _new = runtime::vec_get_int({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; runtime::vec_set_int({ref_code}, _idx, _new)? }}"
                                    )
                                }));
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(Some(if is_post {
                                format!(
                                    "{{ let _idx = {idx}; let _old = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set({ref_code}, _idx, _old + {delta})?; _old }}"
                                )
                            } else {
                                format!(
                                    "{{ let _idx = {idx}; let _new = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; runtime::vec_set({ref_code}, _idx, _new)? }}"
                                )
                            }));
                        }
                    }
                    _ => {}
                }
        Ok(None)
    }

    fn number_property_expression(
        &self,
        property: &boa_ast::expression::access::SimplePropertyAccess,
        locals: &Locals,
    ) -> Result<Option<String>> {
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()).is_array()
                {
                    if let Some((sym, _)) = self.vec_mode(property.target()) {
                        return Ok(Some(format!("(v{}.len() as f64)", sym.get())));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(Some(format!("({receiver}).len()")));
                }
                if let PropertyAccessField::Expr(key) = property.field()
                    && self.facts.expression(property.target()).is_array()
                    && self.facts.tuple_element(property.target(), key) == Some(Fact::Number)
                {
                    let idx = self.number_expression(key, locals)?;
                    if let Some((sym, _)) = self.vec_mode(property.target()) {
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        };
                        return Ok(Some(format!("runtime::vec_get({ref_code}, {idx}).unwrap_or(f64::NAN)")));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(Some(format!("({receiver}).get_number({idx})?.unwrap_or(f64::NAN)")));
                }
        Ok(None)
    }

    pub(super) fn int_unary_expression(&self, unary: &boa_ast::expression::operator::Unary, locals: &Locals) -> Result<Option<String>> {
        if unary.op() == UnaryOp::Tilde {
            let inner = self.int_expression(unary.target(), locals)?;
            return Ok(Some(format!("(!({inner} as i32) as i64)")));
        }
        if self.expr_fact(unary.target()) == Fact::Int {
            let inner = self.int_expression(unary.target(), locals)?;
            return Ok(Some(match unary.op() {
                UnaryOp::Plus => inner,
                UnaryOp::Minus => format!("({inner}).wrapping_neg()"),
                _ => unreachable!(),
            }));
        }
        Ok(None)
    }

    pub(super) fn int_update_expression(&self, update: &boa_ast::expression::operator::Update, locals: &Locals) -> Result<Option<String>> {
                use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
                if let UpdateTarget::Identifier(name) = update.target()
                    && locals.get(&name.sym()) == Some(&true)
                    && self.binding_fact(name.sym()) == Fact::Int
                {
                    let id = name.sym().get();
                    return Ok(Some(match update.op() {
                        UpdateOp::IncrementPost => {
                            format!("{{ let _old = v{id}; v{id} = _old.wrapping_add(1); _old }}")
                        }
                        UpdateOp::DecrementPost => {
                            format!("{{ let _old = v{id}; v{id} = _old.wrapping_sub(1); _old }}")
                        }
                        UpdateOp::IncrementPre => {
                            format!("{{ v{id} = v{id}.wrapping_add(1); v{id} }}")
                        }
                        UpdateOp::DecrementPre => {
                            format!("{{ v{id} = v{id}.wrapping_sub(1); v{id} }}")
                        }
                    }));
                }
        Ok(None)
    }
}
