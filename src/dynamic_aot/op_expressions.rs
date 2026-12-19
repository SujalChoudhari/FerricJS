use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn unary_expression(&self, expr: &Expression, unary: &boa_ast::expression::operator::Unary, locals: &Locals) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok({
        if matches!(unary.op(), UnaryOp::Delete | UnaryOp::TypeOf)
            && let Expression::Identifier(name) = unwrap_parens_expr(unary.target())
            && let Some(lookup) = self.with_lookup(name.sym())
        {
            let (property, fallback) = if unary.op() == UnaryOp::Delete {
                let fallback = if locals.contains_key(&name.sym()) || matches!(
                    self.name(name.sym()), Some("undefined" | "NaN" | "Infinity")
                ) {
                    "Value::Bool(false)"
                } else {
                    "runtime::delete_property(runtime::global_this(), __key, false)?"
                };
                ("runtime::delete_property(__target.clone(), __key, false)?", fallback.into())
            } else {
                let fallback = if locals.contains_key(&name.sym()) {
                    format!("v{}.type_of()?", name.sym().get())
                } else if self.can_resolve_global_property(name.sym()) {
                    "runtime::read_global(__key, true)?.type_of()".into()
                } else {
                    match self.expression_inner(&Expression::Identifier(*name), locals) {
                        Ok(read) => format!("({read}).type_of()"),
                        Err(_) => "Value::Undefined.type_of()".into(),
                    }
                };
                ("runtime::get(__target, &__key)?.type_of()", fallback)
            };
            return Ok(format!("{{ {lookup} if let Some(__target) = __object {{
                {property}
            }} else {{ {fallback} }} }}"));
        }
        if unary.op() == UnaryOp::Delete {
            return match unwrap_parens_expr(unary.target()) {
                Expression::PropertyAccess(PropertyAccess::Super(_)) => {
                    Ok("return Err(runtime::JsError::Thrown(Value::error(\"ReferenceError\", \"Unsupported reference to 'super'\")))".into())
                }
                Expression::PropertyAccess(property) => {
                    let (target, key) = self.property(property, locals)?;
                    Ok(format!("runtime::delete_property({target}, {key}, {})?", self.strict))
                }
                Expression::Identifier(name) if locals.contains_key(&name.sym())
                    || self.functions.contains_key(&name.sym()) =>
                {
                    Ok("Value::Bool(false)".into())
                }
                Expression::Identifier(name) if matches!(self.name(name.sym()),
                    Some("undefined" | "NaN" | "Infinity")) =>
                {
                    Ok("Value::Bool(false)".into())
                }
                Expression::Identifier(name) if self.can_resolve_global_property(name.sym()) && !self.strict =>
                    Ok(format!("runtime::delete_property(runtime::global_this(), {}, false)?", self.text(name.sym()))),
                Expression::Identifier(_) | Expression::Optional(_) =>
                    Err(at(expr, "delete of this reference is outside the native subset")),
                _ => {
                    let target = self.expression(unary.target(), locals)?;
                    Ok(format!("{{ let _ = {target}; Value::Bool(true) }}"))
                }
            };
        }
        if self.shared_bindings && unary.op() == UnaryOp::TypeOf
            && let Expression::Identifier(name) = unwrap_parens_expr(unary.target())
        {
            if locals.contains_key(&name.sym()) {
                return Ok(format!("v{}.type_of()?", name.sym().get()));
            }
            if self.can_resolve_global_property(name.sym()) {
                return Ok(format!("runtime::read_global({}, true)?.type_of()", self.text(name.sym())));
            }
            if self.shared_bindings && !self.reserved(name.sym()) && self.error_name(name.sym()).is_none()
                && !matches!(self.name(name.sym()), Some("eval" | "globalThis" | "Function" | "Boolean" | "String" | "BigInt" | "Symbol" | "Reflect"))
            {
                return Ok("Value::static_text(&[117, 110, 100, 101, 102, 105, 110, 101, 100])".into());
            }
        }
        let target = self.expression(unary.target(), locals)?;
        match unary.op() {
            UnaryOp::Plus => format!("Value::Number(({target}).number()?)"),
            UnaryOp::Minus => format!("runtime::unary_neg({target})?"),
            UnaryOp::Tilde => format!("runtime::unary_bitnot({target})?"),
            UnaryOp::Not => format!("Value::Bool(!({target}).truthy())"),
            UnaryOp::TypeOf => format!("({target}).type_of()"),
            UnaryOp::Void => format!("{{ let _ = {target}; Value::Undefined }}"),
            _ => return Err(unsupported()),
        }
        })
    }

    pub(super) fn binary_expression(&self, expr: &Expression, binary: &boa_ast::expression::operator::Binary, locals: &Locals) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok({
        if self.specialize
            && binary.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
            && let Some(parts) = self.string_concat_parts(expr)
        {
            let rendered = parts
                .into_iter()
                .map(|part| self.expression(part, locals))
                .collect::<Result<Vec<_>>>()?;
            return Ok(format!("runtime::concat_text(&[{}])?", rendered.join(", ")));
        }
        if self.specialize
            && self.facts.expression(binary.lhs()).is_number()
            && self.facts.expression(binary.rhs()).is_number()
        {
            let operator = match binary.op() {
                BinaryOp::Arithmetic(operation) => {
                    arithmetic(operation).map(|op| (op, "Number"))
                }
                BinaryOp::Relational(operation) => {
                    numeric_comparison(operation).map(|op| (op, "Bool"))
                }
                _ => None,
            };
            if let Some((operator, result)) = operator {
                let left = self.number_expression(binary.lhs(), locals)?;
                let right = self.number_expression(binary.rhs(), locals)?;
                return Ok(format!("Value::{result}({left} {operator} {right})"));
            }
        }
        let left = self.expression(binary.lhs(), locals)?;
        let right = self.expression(binary.rhs(), locals)?;
        if matches!(binary.op(), BinaryOp::Comma) {
            return Ok(format!("{{ let _ = {left}; {right} }}"));
        }
        binary_code(binary.op(), &left, &right).ok_or_else(unsupported)?
        })
    }

    pub(super) fn property_name_expr(&self, name: &PropertyName, locals: &Locals) -> Result<String> {
        match name {
            PropertyName::Literal(ident) => Ok(self.text(ident.sym())),
            PropertyName::Computed(expr) => self.expression(expr, locals),
        }
    }

}

impl Compiler<'_> {
    pub(super) fn string_concat_parts<'a>(&self, expr: &'a Expression) -> Option<Vec<&'a Expression>> {
        self.string_concat_parts_min(expr, 3)
    }

    pub(super) fn string_concat_parts_min<'a>(
        &self,
        expr: &'a Expression,
        min_parts: usize,
    ) -> Option<Vec<&'a Expression>> {
        let mut parts = Vec::new();
        let mut has_string = false;
        fn collect<'a>(
            compiler: &Compiler,
            e: &'a Expression,
            parts: &mut Vec<&'a Expression>,
            has_string: &mut bool,
        ) -> bool {
            let u = unwrap_parens_expr(e);
            if let Expression::Binary(bin) = u
                && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Add)
            {
                return collect(compiler, bin.lhs(), parts, has_string)
                    && collect(compiler, bin.rhs(), parts, has_string);
            }
            if compiler.facts.expression(u) == Fact::String {
                *has_string = true;
            }
            parts.push(u);
            true
        }
        collect(self, expr, &mut parts, &mut has_string);
        if has_string && parts.len() >= min_parts {
            Some(parts)
        } else {
            None
        }
    }
}
