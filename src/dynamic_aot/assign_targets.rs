use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn assign_plain_expression(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::Assign,
        rhs: &dyn Fn() -> Result<String>,
        locals: &Locals,
    ) -> Result<String> {
        Ok(match assign.lhs() {
                AssignTarget::Identifier(name)
                    if self.can_assign_binding(locals, name.sym()) =>
                {
                    let sym = name.sym();
                    let name = sym.get();
                    if self.shared_bindings {
                        let rhs = rhs()?;
                        let mutable = locals[&sym];
                        return Ok(format!("v{name}.set({rhs}, {mutable})?"));
                    }
                    let fact = self.facts.binding(sym);
                    if fact == Fact::Int {
                        let rhs = self.int_expression(assign.rhs(), locals)?;
                        format!(
                            "{{ let value = {rhs}; v{name} = value; Value::Number(value as f64) }}"
                        )
                    } else if fact == Fact::Number {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        format!(
                            "{{ let value = {rhs}; v{name} = value; Value::Number(value) }}"
                        )
                    } else if fact == Fact::NumberOrUndefined {
                        let rhs = self.number_opt_expression(assign.rhs(), locals)?;
                        format!(
                            "{{ let value = {rhs}; v{name} = value; value.map_or(Value::Undefined, Value::Number) }}"
                        )
                    } else if fact == Fact::Boolean {
                        let rhs = self.boolean_expression(assign.rhs(), locals)?;
                        format!(
                            "{{ let value = {rhs}; v{name} = value; Value::Bool(value) }}"
                        )
                    } else if fact.is_array() {
                        let rhs = self.array_expression(assign.rhs(), locals)?;
                        format!(
                            "{{ let value = {rhs}; v{name} = value.clone(); Value::Array(value) }}"
                        )
                    } else {
                        let value = rhs()?;
                        format!(
                            "{{ let value = {value}; v{name} = value.clone(); value }}"
                        )
                    }
                }
                AssignTarget::Identifier(name) if !locals.contains_key(&name.sym())
                    && self.can_resolve_global_property(name.sym()) =>
                {
                    let key = self.text(name.sym());
                    let value = rhs()?;
                    format!("runtime::write_global({key}, {value}, {})?", self.strict)
                }
            AssignTarget::Access(property) => self.assign_plain_access(expr, assign, property, rhs, locals)?,
                AssignTarget::Pattern(pattern) => {
                    let rhs = rhs()?;
                    let mut code = format!("{{ let rhs_val = {rhs};\n");
                    self.emit_bind_pattern(pattern, "rhs_val.clone()", locals, BindMode::AssignExpr, &mut code)?;
                    code.push_str("rhs_val }");
                    code
                }
                _ => {
                    return Err(at(
                        expr,
                        "assignment requires a mutable binding or a supported property",
                    ));
                }
        })
    }

    fn assign_plain_access(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::assign::Assign,
        property: &PropertyAccess,
        rhs: &dyn Fn() -> Result<String>,
        locals: &Locals,
    ) -> Result<String> {
        Ok(match property {
            PropertyAccess::Private(priv_acc) => {
                    let id = self.private_ids.get(&priv_acc.field().description())
                        .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                    let target = self.expression(priv_acc.target(), locals)?;
                    let value = rhs()?;
                    format!("runtime::set_private_field(&({target}), private_id{id}, {value})?")
                }
            PropertyAccess::Super(super_acc) => {
                    let home = self.home_object.ok_or_else(|| at(expr, "super property write outside method"))?;
                    let key = match super_acc.field() {
                        PropertyAccessField::Const(name) => self.text(name.sym()),
                        PropertyAccessField::Expr(e) => self.expression(e, locals)?,
                    };
                    let value = rhs()?;
                    format!("runtime::super_set(&{home}, &({key}), {value}, &({}), {})?", self.receiver, self.strict)
                }
            _ => {
                    if let PropertyAccess::Simple(prop) = property
                        && let PropertyAccessField::Expr(key) = prop.field()
                        && let Some((sym, mode)) = self.vec_mode(prop.target())
                        && matches!(mode, VecMode::MutRef | VecMode::U8MutRef | VecMode::I32MutRef)
                    {
                        let mut_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{}", sym.get())
                        } else {
                            format!("&mut v{}", sym.get())
                        };
                        if matches!(mode, VecMode::U8MutRef | VecMode::I32MutRef) {
                            let elem_ty = if mode == VecMode::U8MutRef { "u8" } else { "i32" };
                            let idx = self.number_expression(key, locals)?;
                            let rhs = if self.facts.expression(assign.rhs()) == Fact::Int {
                                format!("({}) as {elem_ty}", self.int_expression(assign.rhs(), locals)?)
                            } else {
                                format!(
                                    "runtime::to_i32({}) as {elem_ty}",
                                    self.number_expression(assign.rhs(), locals)?
                                )
                            };
                            return Ok(format!(
                                "{{ let _idx = {idx}; let _val = {rhs}; Value::Number(f64::from(runtime::vec_elem_set({mut_code}, _idx, _val)?)) }}"
                            ));
                        }
                        let idx = self.number_expression(key, locals)?;
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        return Ok(format!(
                            "{{ let _idx = {idx}; let _val = {rhs}; Value::Number(runtime::vec_set({mut_code}, _idx, _val)?) }}"
                        ));
                    }
                    let value = rhs()?;
                    if let Some((receiver, index)) =
                        self.numeric_array_access(property, locals)?
                    {
                        return Ok(format!("({receiver}).set_numeric({index}, {value}, {})?", self.strict));
                    }
                    let (target, key) = self.property_ref(property, locals)?;
                    format!("runtime::set_property({target}, {key}, {value}, {})?", self.strict)
                }
        })
    }

    pub(super) fn assign_compound_expression(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::Assign,
        rhs: &dyn Fn() -> Result<String>,
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        let bin_op = compound_to_binary(assign.op()).ok_or_else(unsupported)?;
        Ok(match assign.lhs() {
            AssignTarget::Identifier(name) if self.can_assign_binding(locals, name.sym()) => {
                self.assign_compound_identifier(expr, assign, *name, bin_op, rhs, locals)?
            }
            AssignTarget::Identifier(name)
                if !locals.contains_key(&name.sym())
                    && self.can_resolve_global_property(name.sym()) =>
            {
                    let key = self.text(name.sym());
                    let read = "runtime::read_global(_key.clone(), false)?";
                    let write = format!("runtime::write_global(_key, _value, {})?", self.strict);
                    let operation = compound_assignment_code(bin_op, read, &rhs()?, &write)
                        .ok_or_else(unsupported)?;
                    format!("{{ let _key = {key}; {operation} }}")
                }
            AssignTarget::Access(property) => {
                self.assign_compound_access(expr, assign, property, bin_op, rhs, locals)?
            }
            _ => {
                return Err(at(
                    expr,
                    "compound assignment requires a mutable binding or property",
                ));
            }
        })
    }

    fn assign_compound_identifier(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::assign::Assign,
        name: Identifier,
        bin_op: BinaryOp,
        rhs: &dyn Fn() -> Result<String>,
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok({
                    let sym = name.sym();
                    let id = sym.get();
                    if matches!(bin_op, BinaryOp::Logical(_)) {
                        let read = self.with_read(name, locals);
                        let write = if self.shared_bindings {
                            format!("v{id}.set({}, {})?", rhs()?, locals[&sym])
                        } else {
                            let fact = self.facts.binding(sym);
                            if matches!(fact, Fact::Int | Fact::Number | Fact::NumberOrUndefined | Fact::Boolean)
                                || fact.is_array()
                            {
                                return Err(at(expr, "logical assignment requires a dynamic binding"));
                            }
                            format!("{{ let _value = {}; v{id} = _value.clone(); _value }}", rhs()?)
                        };
                        return binary_code(bin_op, &read, &write).ok_or_else(unsupported);
                    }
                    if self.shared_bindings {
                        let rhs = rhs()?;
                        let value = binary_code(bin_op, &format!("v{id}.get()?"), &rhs)
                            .ok_or_else(unsupported)?;
                        let mutable = locals[&sym];
                        return Ok(format!("v{id}.set({value}, {mutable})?"));
                    }
                    if self.facts.binding(sym).is_numeric_or_undef()
                        && !self.facts.expression(assign.rhs()).is_numeric_or_undef()
                    {
                        return Err(at(expr, "compound assignment requires a dynamic binding"));
                    }
                    if self.facts.binding(sym) == Fact::Int {
                        if let Some(int_expr) = int_compound_code(
                            bin_op,
                            &format!("v{id}"),
                            &self.int_expression(assign.rhs(), locals)?,
                        ) {
                            return Ok(format!(
                                "{{ let value = {int_expr}; v{id} = value; Value::Number(value as f64) }}"
                            ));
                        }
                    }
                    if self.facts.binding(sym) == Fact::Number {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        let op_expr = numeric_compound_code(
                            bin_op,
                            &format!("v{id}"),
                            &rhs,
                        )
                        .ok_or_else(unsupported)?;
                        format!("{{ let value = {op_expr}; v{id} = value; Value::Number(value) }}")
                    } else if self.facts.binding(sym) == Fact::NumberOrUndefined {
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        let op_expr = numeric_compound_code(
                            bin_op,
                            &format!("v{id}.unwrap_or(f64::NAN)"),
                            &rhs,
                        )
                        .ok_or_else(unsupported)?;
                        format!("{{ let value = {op_expr}; v{id} = Some(value); Value::Number(value) }}")
                    } else if self.specialize
                        && assign.op() == AssignOp::Add
                        && self.facts.binding(sym) == Fact::String
                    {
                        let parts = self
                            .string_concat_parts_min(assign.rhs(), 2)
                            .unwrap_or_else(|| vec![assign.rhs()]);
                        let rendered = parts
                            .into_iter()
                            .map(|part| self.expression(part, locals))
                            .collect::<Result<Vec<_>>>()?;
                        format!(
                            "{{ runtime::text_append_parts(&mut v{id}, &[{}])?; v{id}.clone() }}",
                            rendered.join(", ")
                        )
                    } else {
                        let rhs = rhs()?;
                        let op_expr = binary_code(bin_op, &format!("v{id}.clone()"), &rhs)
                            .ok_or_else(unsupported)?;
                        format!("{{ let value = {op_expr}; v{id} = value.clone(); value }}")
                    }
        })
    }

    fn assign_compound_access(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::assign::Assign,
        property: &PropertyAccess,
        bin_op: BinaryOp,
        rhs: &dyn Fn() -> Result<String>,
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok({
                    if !matches!(bin_op, BinaryOp::Logical(_))
                        && let PropertyAccess::Simple(prop) = property
                        && let PropertyAccessField::Expr(key) = prop.field()
                        && let Some((sym, mode)) = self.vec_mode(prop.target())
                        && matches!(mode, VecMode::MutRef | VecMode::I32MutRef)
                        && self.facts.expression(key).is_numeric_or_undef()
                        && self.facts.expression(assign.rhs()).is_numeric_or_undef()
                    {
                        if let Some(code) = self.assign_compound_vec(expr, assign, sym, mode, key, bin_op, locals)? {
                            return Ok(code);
                        }
                    }
                    if !matches!(bin_op, BinaryOp::Logical(_))
                        && let PropertyAccess::Simple(prop) = property
                        && self.vec_mode(prop.target()).is_none()
                        && self.facts.expression(prop.target()).is_number_array()
                        && self.facts.expression(assign.rhs()).is_number()
                        && let PropertyAccessField::Expr(key) = prop.field()
                        && self.facts.expression(key).is_numeric_or_undef()
                    {
                        let idx = self.number_expression(key, locals)?;
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        let op_expr =
                            numeric_compound_code(bin_op, "_cur", &rhs)
                                .ok_or_else(unsupported)?;
                        let receiver = self.array_ref_expression(prop.target(), locals)?;
                        return Ok(format!(
                            "{{ let _receiver = ({receiver}).clone(); let _idx = {idx}; let _cur = _receiver.get_number(_idx)?.unwrap_or(f64::NAN); let _nv = {op_expr}; Value::Number(_receiver.set_number(_idx, _nv, {})?) }}", self.strict
                        ));
                    }
                    let (setup, read, write) = self.property_assignment_reference(property, locals)?;
                    let operation = compound_assignment_code(bin_op, &read, &rhs()?, &write)
                        .ok_or_else(unsupported)?;
                    format!("{{ {setup} {operation} }}")
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn assign_compound_vec(
        &self,
        expr: &Expression,
        assign: &boa_ast::expression::operator::assign::Assign,
        sym: Sym,
        mode: VecMode,
        key: &Expression,
        bin_op: BinaryOp,
        locals: &Locals,
    ) -> Result<Option<String>> {
        let unsupported = || at(expr, "expression is outside the native subset");
                        let id = sym.get();
                        let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                            format!("v{id}")
                        } else {
                            format!("&mut v{id}")
                        };
                        if let BinaryOp::Bitwise(bit_op) = bin_op
                            && let Some(op_code) = match bit_op {
                                boa_ast::expression::operator::binary::BitwiseOp::Or => {
                                    Some(0u8)
                                }
                                boa_ast::expression::operator::binary::BitwiseOp::Xor => {
                                    Some(1u8)
                                }
                                boa_ast::expression::operator::binary::BitwiseOp::And => {
                                    Some(2u8)
                                }
                                _ => None,
                            }
                        {
                            let rhs_i32 = if self.facts.expression(assign.rhs()) == Fact::Int
                            {
                                format!("({}) as i32", self.int_expression(assign.rhs(), locals)?)
                            } else {
                                format!(
                                    "runtime::to_i32({})",
                                    self.number_expression(assign.rhs(), locals)?
                                )
                            };
                            if mode == VecMode::I32MutRef {
                                if self.facts.expression(key) == Fact::Int {
                                    let idx = self.int_expression(key, locals)?;
                                    return Ok(Some(format!(
                                        "Value::Number(f64::from(runtime::vec_i32_bit_op_int({ref_code}, {idx}, {rhs_i32}, {op_code})?))"
                                    )));
                                }
                                let idx = self.number_expression(key, locals)?;
                                return Ok(Some(format!(
                                    "Value::Number(f64::from(runtime::vec_i32_bit_op({ref_code}, {idx}, {rhs_i32}, {op_code})?))"
                                )));
                            }
                            if self.facts.expression(key) == Fact::Int {
                                let idx = self.int_expression(key, locals)?;
                                return Ok(Some(format!(
                                    "Value::Number(runtime::vec_bit_op_int({ref_code}, {idx}, {rhs_i32}, {op_code})?)"
                                )));
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(Some(format!(
                                "Value::Number(runtime::vec_bit_op({ref_code}, {idx}, {rhs_i32}, {op_code})?)"
                            )));
                        }
                        let idx = self.number_expression(key, locals)?;
                        let rhs = self.number_expression(assign.rhs(), locals)?;
                        let op_expr =
                            numeric_compound_code(bin_op, "_cur", &rhs)
                                .ok_or_else(unsupported)?;
                        Ok(Some(format!(
                            "{{ let _idx = {idx}; let _cur = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); let _nv = {op_expr}; Value::Number(runtime::vec_set({ref_code}, _idx, _nv)?) }}"
                        )))
    }
}
