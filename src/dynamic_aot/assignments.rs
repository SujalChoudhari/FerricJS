use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn assign_statement(
        &self,
        assign: &boa_ast::expression::operator::assign::Assign,
        locals: &Locals,
    ) -> Result<Option<String>> {
        match assign.lhs() {
            AssignTarget::Identifier(name) if locals.get(&name.sym()) == Some(&true) => {
                let sym = name.sym();
                let id = sym.get();
                match self.binding_fact(sym) {
                    Fact::Int => {
                        let rhs = self.int_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    Fact::Number => {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    Fact::NumberOrUndefined => {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    Fact::Boolean => {
                        let rhs = self.boolean_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("v{id} = {rhs};")));
                    }
                    _ => {}
                }
            }
            AssignTarget::Access(property) => {
                return self.assign_statement_property(assign, property, locals);
            }
            _ => {}
        }
        Ok(None)
    }

    fn assign_statement_property(
        &self,
        assign: &boa_ast::expression::operator::assign::Assign,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<Option<String>> {
                if let Some((receiver, row, col)) = self.matrix_number_access(property, locals)? {
                    let rhs_fact = self.facts.expression(assign.rhs());
                    if rhs_fact.is_number() {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!(
                            "({receiver}).set_nested_number({row}, {col}, {rhs}, {})?;", self.strict
                        )));
                    }
                    if rhs_fact.is_numeric_or_undef() {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!(
                            "({receiver}).set_nested_number_opt({row}, {col}, {rhs}, {})?;", self.strict
                        )));
                    }
                }
                if let PropertyAccess::Simple(prop) = property
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && let Some((sym, mode)) = self.vec_mode(prop.target())
                    && matches!(
                        mode,
                        VecMode::MutRef | VecMode::U8MutRef | VecMode::I32MutRef | VecMode::I64MutRef
                    )
                    && self.facts.expression(assign.rhs()).is_numeric_or_undef()
                {
                    let mut_code = if self.unboxed_vec_params.contains_key(&sym) {
                        format!("v{}", sym.get())
                    } else {
                        format!("&mut v{}", sym.get())
                    };
                    if mode == VecMode::I64MutRef {
                        let rhs = if let Some(m) = self.facts.i64_vec_mod_bound(sym)
                            && let Expression::Binary(bin) = unwrap_parens_expr(assign.rhs())
                            && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Mod)
                            && let Expression::Binary(add_bin) = unwrap_parens_expr(bin.lhs())
                            && add_bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
                            && let Some(l) = self.try_i64_vec_expr(add_bin.lhs(), locals)?
                            && let Some(r) = self.try_i64_vec_expr(add_bin.rhs(), locals)?
                        {
                            format!(
                                "{{ let _s = ({l}).wrapping_add({r}); if _s >= {m}i64 {{ _s - {m}i64 }} else {{ _s }} }}"
                            )
                        } else {
                            self.try_i64_vec_expr(assign.rhs(), locals)?
                                .ok_or("expected integer expression for i64 vec")?
                        };
                        if self.expr_fact(key) == Fact::Int {
                            let idx = self.int_expression(key, locals)?;
                            return Ok(Some(format!(
                                "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_i64_set_int({mut_code}, _idx, _val)?; }}"
                            )));
                        }
                        let idx = self.number_expression(key, locals)?;
                        return Ok(Some(format!(
                            "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_i64_set({mut_code}, _idx, _val)?; }}"
                        )));
                    }
                    return self.assign_statement_typed_vec(assign, key, mode, &mut_code, locals);
                }
                if let PropertyAccess::Simple(prop) = property
                    && self.facts.expression(prop.target()).is_number_array()
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && self.facts.expression(key).is_numeric_or_undef()
                {
                    let idx = self.number_expression(key, locals)?;
                    let rhs_fact = self.facts.expression(assign.rhs());
                    let receiver = self.array_ref_expression(prop.target(), locals)?;
                    if rhs_fact.is_number() {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("({receiver}).set_number({idx}, {rhs}, {})?;", self.strict)));
                    }
                    if rhs_fact.is_numeric_or_undef() {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        return Ok(Some(format!("({receiver}).set_number_opt({idx}, {rhs}, {})?;", self.strict)));
                    }
                }
        Ok(None)
    }

    fn assign_statement_typed_vec(
        &self,
        assign: &boa_ast::expression::operator::assign::Assign,
        key: &Expression,
        mode: VecMode,
        mut_code: &str,
        locals: &Locals,
    ) -> Result<Option<String>> {
        if matches!(mode, VecMode::U8MutRef | VecMode::I32MutRef) {
            let elem_ty = if mode == VecMode::U8MutRef { "u8" } else { "i32" };
            let rhs = if self.expr_fact(assign.rhs()) == Fact::Int {
                format!("({}) as {elem_ty}", self.int_expression(assign.rhs(), locals)?)
            } else {
                format!(
                    "runtime::to_i32({}) as {elem_ty}",
                    self.number_expression(assign.rhs(), locals)?
                )
            };
            if self.expr_fact(key) == Fact::Int {
                let idx = self.int_expression(key, locals)?;
                return Ok(Some(format!(
                    "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_elem_set_int({mut_code}, _idx, _val)?; }}"
                )));
            }
            let idx = self.number_expression(key, locals)?;
            return Ok(Some(format!(
                "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_elem_set({mut_code}, _idx, _val)?; }}"
            )));
        }
        let rhs = self.number_expression(assign.rhs(), locals)?;
        if self.facts.expression(key) == Fact::Int {
            let idx = self.int_expression(key, locals)?;
            return Ok(Some(format!(
                "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_set_int({mut_code}, _idx, _val)?; }}"
            )));
        }
        let idx = self.number_expression(key, locals)?;
        Ok(Some(format!(
            "{{ let _idx = {idx}; let _val = {rhs}; runtime::vec_set({mut_code}, _idx, _val)?; }}"
        )))
    }


    pub(super) fn emit_bind_identifier(&self, sym: Sym, val_expr: &str, locals: &Locals, mode: BindMode, out: &mut String) -> Result<()> {
        if self.shared_bindings {
            if matches!(mode, BindMode::AssignExpr | BindMode::AssignVar)
                && let Some(lookup) = self.with_lookup(sym)
            {
                let write = self.with_write(sym, locals, val_expr);
                writeln!(out, "{{ {lookup} let _ = {write}; }}").unwrap();
                return Ok(());
            }
            match mode {
                BindMode::Initialize => writeln!(out, "v{}.initialize({val_expr});", sym.get()).unwrap(),
                BindMode::AssignVar => writeln!(out, "v{}.set({val_expr}, true)?;", sym.get()).unwrap(),
                BindMode::AssignExpr => {
                    if let Some(&mutable) = locals.get(&sym) {
                        writeln!(out, "v{}.set({val_expr}, {mutable})?;", sym.get()).unwrap();
                    } else if self.can_resolve_global_property(sym) {
                        writeln!(out, "runtime::write_global({}, {val_expr}, {})?;", self.text(sym), self.strict).unwrap();
                    } else {
                        return Err("unbound identifier in destructuring assignment".into());
                    }
                }
            }
        } else {
            writeln!(out, "v{} = {val_expr};", sym.get()).unwrap();
        }
        Ok(())
    }

    pub(super) fn emit_property_access_assign(&self, access: &PropertyAccess, val_expr: &str, locals: &Locals, out: &mut String) -> Result<()> {
        out.push_str("{\n");
        let assignment = self.emit_assignment_reference(access, val_expr, locals, out)?;
        writeln!(out, "{assignment}\n}}").unwrap();
        Ok(())
    }

    pub(super) fn emit_assignment_reference(&self, access: &PropertyAccess, value: &str, locals: &Locals, out: &mut String) -> Result<String> {
        let property = |field: &PropertyAccessField| match field {
            PropertyAccessField::Const(name) => Ok(self.text(name.sym())),
            PropertyAccessField::Expr(expr) => self.expression(expr, locals),
        };
        Ok(match access {
            PropertyAccess::Simple(access) => {
                let target = self.expression(access.target(), locals)?;
                let key = property(access.field())?;
                writeln!(out, "let assign_target = {target}; let assign_key = {key};").unwrap();
                format!("runtime::set_property(&assign_target, &assign_key, {value}, {})?;", self.strict)
            }
            PropertyAccess::Private(access) => {
                let target = self.expression(access.target(), locals)?;
                let id = self.private_ids.get(&access.field().description()).ok_or("undeclared private field")?;
                writeln!(out, "let assign_target = {target};").unwrap();
                format!("runtime::set_private_field(&assign_target, private_id{id}, {value})?;")
            }
            PropertyAccess::Super(access) => {
                let home = self.home_object.ok_or("super property write outside method")?;
                let key = property(access.field())?;
                writeln!(out, "let assign_target = {}; let assign_key = {key};", self.receiver).unwrap();
                format!("runtime::super_set(&{home}, &assign_key, {value}, &assign_target, {})?;", self.strict)
            }
        })
    }


    pub(super) fn assign_expression(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::Assign,
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        let rhs = || -> Result<String> {
            if let AssignTarget::Identifier(name) = assign.lhs()
                && matches!(assign.op(), AssignOp::Assign | AssignOp::BoolAnd | AssignOp::BoolOr | AssignOp::Coalesce)
            {
                if let Expression::ClassExpression(class) = unwrap_parens_expr(assign.rhs())
                    && class.name_scope().is_none()
                {
                    return self.compile_class(
                        None, Some(self.text(name.sym())), class.super_ref(), class.constructor(),
                        class.elements(), locals,
                    );
                }
                if is_anonymous_function_def(assign.rhs()) {
                    let value = self.expression(assign.rhs(), locals)?;
                    return Ok(format!("({value}).with_function_name({})", self.text(name.sym())));
                }
            }
            self.expression(assign.rhs(), locals)
        };
        if let AssignTarget::Identifier(name) = assign.lhs()
            && let Some(lookup) = self.with_lookup(name.sym())
        {
            let sym = name.sym();
            let rhs = rhs()?;
            let operation = match assign.op() {
                AssignOp::Assign => self.with_write(sym, locals, &rhs),
                op => {
                    let fallback = self.with_read(*name, locals);
                    let read = format!("if let Some(__target) = __object {{
                        runtime::get(__target, &__key)?
                    }} else {{ {fallback} }}");
                    let binary = compound_to_binary(op).ok_or_else(unsupported)?;
                    let result = if matches!(binary, BinaryOp::Logical(_)) {
                        let write = self.with_write(sym, locals, &rhs);
                        binary_code(binary, "__old", &write).ok_or_else(unsupported)?
                    } else {
                        let value = binary_code(binary, "__old", &rhs).ok_or_else(unsupported)?;
                        self.with_write(sym, locals, &value)
                    };
                    format!("let __old = {read}; {result}")
                }
            };
                return Ok(format!("{{ {lookup} {operation} }}"));
        }
        if assign.op() == AssignOp::Assign {
            self.assign_plain_expression(expr, assign, &rhs, locals)
        } else {
            self.assign_compound_expression(expr, assign, &rhs, locals)
        }
    }

    pub(super) fn update_expression(
        &self,
        expr: &Expression,
        update: &boa_ast::expression::operator::Update,
        locals: &Locals,
    ) -> Result<String> {
        Ok({
        use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
        let delta = match update.op() {
            UpdateOp::IncrementPre | UpdateOp::IncrementPost => "1.0",
            UpdateOp::DecrementPre | UpdateOp::DecrementPost => "-1.0",
        };
        let is_post = matches!(
            update.op(),
            UpdateOp::IncrementPost | UpdateOp::DecrementPost
        );
        let result = if is_post { "_old" } else { "_new" };
        match update.target() {
            UpdateTarget::Identifier(name) if !self.with_objects(name.sym()).is_empty() => {
                let sym = name.sym();
                let lookup = self.with_lookup(sym).unwrap();
                let fallback = self.with_read(*name, locals);
                let write = self.with_write(sym, locals, "__new.clone()");
                let result = if is_post { "__old" } else { "__new" };
                format!("{{ {lookup}
                    let __value = if let Some(__target) = __object {{
                        runtime::get(__target, &__key)?
                    }} else {{ {fallback} }};
                    let (__old, __new) = runtime::update_values(__value, {delta})?;
                    let _ = {write};
                    {result}
                }}")
            }
            UpdateTarget::Identifier(name) if self.can_assign_binding(locals, name.sym()) => {
                let sym = name.sym();
                let id = sym.get();
                if self.shared_bindings {
                    let mutable = locals[&sym];
                    return Ok(format!(
                        "{{ let (_old, _new) = runtime::update_values(v{id}.get()?, {delta})?; v{id}.set(_new.clone(), {mutable})?; {result} }}"
                    ));
                }
                if self.facts.binding(sym) == Fact::Int {
                    if is_post {
                        format!(
                            "{{ let _old = v{id}; v{id} = _old.wrapping_add({delta} as i64); Value::Number(_old as f64) }}"
                        )
                    } else {
                        format!(
                            "{{ v{id} = v{id}.wrapping_add({delta} as i64); Value::Number(v{id} as f64) }}"
                        )
                    }
                } else if self.facts.binding(sym) == Fact::Number {
                    if is_post {
                        format!(
                            "{{ let _old = v{id}; v{id} = _old + {delta}; Value::Number(_old) }}"
                        )
                    } else {
                        format!("{{ v{id} = v{id} + {delta}; Value::Number(v{id}) }}")
                    }
                } else if self.facts.binding(sym) == Fact::NumberOrUndefined {
                    if is_post {
                        format!(
                            "{{ let _old = v{id}.unwrap_or(f64::NAN); v{id} = Some(_old + {delta}); Value::Number(_old) }}"
                        )
                    } else {
                        format!(
                            "{{ let _new = v{id}.unwrap_or(f64::NAN) + {delta}; v{id} = Some(_new); Value::Number(_new) }}"
                        )
                    }
                } else {
                    format!(
                        "{{ let (_old, _new) = runtime::update_values(v{id}.clone(), {delta})?; v{id} = _new.clone(); {result} }}"
                    )
                }
            }
            UpdateTarget::Identifier(name) if !locals.contains_key(&name.sym())
                && self.can_resolve_global_property(name.sym()) =>
            {
                let key = self.text(name.sym());
                format!("{{ let _key = {key}; let (_old, _new) = runtime::update_values(runtime::read_global(_key.clone(), false)?, {delta})?; runtime::write_global(_key, _new.clone(), {})?; {result} }}", self.strict)
            }
            UpdateTarget::PropertyAccess(property) => {
                self.update_property_expression(property, delta, result, is_post, locals)?
            }
            _ => return Err(at(expr, "update requires a mutable identifier or property")),
        }
        })
    }


    fn update_property_expression(
        &self,
        property: &PropertyAccess,
        delta: &str,
        result: &str,
        is_post: bool,
        locals: &Locals,
    ) -> Result<String> {
        Ok({
                if let PropertyAccess::Simple(prop) = property
                    && let PropertyAccessField::Expr(key) = prop.field()
                    && let Some((sym, VecMode::MutRef)) = self.vec_mode(prop.target())
                    && self.facts.expression(key).is_numeric_or_undef()
                {
                    let idx = self.number_expression(key, locals)?;
                    let id = sym.get();
                    let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                        format!("v{id}")
                    } else {
                        format!("&mut v{id}")
                    };
                    return Ok(if is_post {
                        format!(
                            "{{ let _idx = {idx}; let _old = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set({ref_code}, _idx, _old + {delta})?; Value::Number(_old) }}"
                        )
                    } else {
                        format!(
                            "{{ let _idx = {idx}; let _new = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; Value::Number(runtime::vec_set({ref_code}, _idx, _new)?) }}"
                        )
                    });
                }
                let (setup, read, write) = self.property_assignment_reference(property, locals)?;
                format!("{{ {setup} let (_old, _new) = runtime::update_values({read}, {delta})?; let _value = _new.clone(); {write}; {result} }}")
        })
    }
}

pub(super) fn compound_assignment_code(op: BinaryOp, read: &str, rhs: &str, write: &str) -> Option<String> {
    if matches!(op, BinaryOp::Logical(_)) {
        binary_code(op, read, &format!("{{ let _value = {rhs}; {write} }}"))
    } else {
        let value = binary_code(op, read, rhs)?;
        Some(format!("let _value = {value}; {write}"))
    }
}


pub(super) fn compound_to_binary(op: AssignOp) -> Option<BinaryOp> {
    use boa_ast::expression::operator::binary::BitwiseOp;
    Some(match op {
        AssignOp::Add => BinaryOp::Arithmetic(ArithmeticOp::Add),
        AssignOp::Sub => BinaryOp::Arithmetic(ArithmeticOp::Sub),
        AssignOp::Mul => BinaryOp::Arithmetic(ArithmeticOp::Mul),
        AssignOp::Div => BinaryOp::Arithmetic(ArithmeticOp::Div),
        AssignOp::Mod => BinaryOp::Arithmetic(ArithmeticOp::Mod),
        AssignOp::Exp => BinaryOp::Arithmetic(ArithmeticOp::Exp),
        AssignOp::And => BinaryOp::Bitwise(BitwiseOp::And),
        AssignOp::Or => BinaryOp::Bitwise(BitwiseOp::Or),
        AssignOp::Xor => BinaryOp::Bitwise(BitwiseOp::Xor),
        AssignOp::Shl => BinaryOp::Bitwise(BitwiseOp::Shl),
        AssignOp::Shr => BinaryOp::Bitwise(BitwiseOp::Shr),
        AssignOp::Ushr => BinaryOp::Bitwise(BitwiseOp::UShr),
        AssignOp::BoolAnd => BinaryOp::Logical(LogicalOp::And),
        AssignOp::BoolOr => BinaryOp::Logical(LogicalOp::Or),
        AssignOp::Coalesce => BinaryOp::Logical(LogicalOp::Coalesce),
        _ => return None,
    })
}

pub(super) fn int_compound_code(op: BinaryOp, lhs: &str, rhs: &str) -> Option<String> {
    use boa_ast::expression::operator::binary::BitwiseOp;
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Add) => format!("{lhs}.wrapping_add({rhs})"),
        BinaryOp::Arithmetic(ArithmeticOp::Sub) => format!("{lhs}.wrapping_sub({rhs})"),
        BinaryOp::Arithmetic(ArithmeticOp::Mul) => format!("{lhs}.wrapping_mul({rhs})"),
        BinaryOp::Arithmetic(ArithmeticOp::Mod) => {
            format!("{{ let _lhs = {lhs}; let _rhs = {rhs}; if _rhs == 0 {{ 0 }} else {{ _lhs % _rhs }} }}")
        }
        BinaryOp::Bitwise(BitwiseOp::And) => format!("((({lhs} as i32) & ({rhs} as i32)) as i64)"),
        BinaryOp::Bitwise(BitwiseOp::Or) => format!("((({lhs} as i32) | ({rhs} as i32)) as i64)"),
        BinaryOp::Bitwise(BitwiseOp::Xor) => format!("((({lhs} as i32) ^ ({rhs} as i32)) as i64)"),
        BinaryOp::Bitwise(BitwiseOp::Shl) => {
            format!("((({lhs} as i32).wrapping_shl(({rhs} as u32) & 31)) as i64)")
        }
        BinaryOp::Bitwise(BitwiseOp::Shr) => {
            format!("((({lhs} as i32).wrapping_shr(({rhs} as u32) & 31)) as i64)")
        }
        BinaryOp::Bitwise(BitwiseOp::UShr) => {
            format!("((({lhs} as u32).wrapping_shr(({rhs} as u32) & 31)) as i64)")
        }
        _ => return None,
    })
}

pub(super) fn numeric_compound_code(op: BinaryOp, lhs: &str, rhs: &str) -> Option<String> {
    Some(match op {
        BinaryOp::Arithmetic(ArithmeticOp::Exp) => format!("runtime::number_pow({lhs}, {rhs})"),
        BinaryOp::Arithmetic(a) => format!("({lhs} {} {rhs})", arithmetic(a)?),
        BinaryOp::Bitwise(b) => format!("runtime::{}({lhs}, {rhs})", bitwise_helper(b)),
        _ => return None,
    })
}

