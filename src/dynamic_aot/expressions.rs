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
                let lf = self.expr_fact(binary.lhs());
                let rf = self.expr_fact(binary.rhs());
                match binary.op() {
                    BinaryOp::Relational(op) if lf == Fact::Int && rf == Fact::Int => {
                        if let Some(cmp) = numeric_comparison(op) {
                            let l = self.int_expression(binary.lhs(), locals)?;
                            let r = self.int_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} {cmp} {r})"));
                        }
                    }
                    BinaryOp::Relational(op) if lf.is_number() && rf.is_number() => {
                        if let Some(cmp) = numeric_comparison(op) {
                            let l = self.number_expression(binary.lhs(), locals)?;
                            let r = self.number_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} {cmp} {r})"));
                        }
                    }
                    BinaryOp::Relational(op)
                        if lf.is_numeric_or_undef() && rf.is_numeric_or_undef() =>
                    {
                        if let Some(sym) = aot_inference::narrow_defined(expr, self.intrinsics)
                            && locals.contains_key(&sym)
                            && self.facts.binding(sym) == Fact::NumberOrUndefined
                        {
                            return Ok(format!("v{}.is_some()", sym.get()));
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
                            return Ok(format!(
                                "matches!(({l}, {r}), (Some(a), Some(b)) if a {cmp} b)"
                            ));
                        }
                        if op == RelationalOp::StrictEqual {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} == {r})"));
                        }
                        if op == RelationalOp::StrictNotEqual {
                            let l = self.number_opt_expression(binary.lhs(), locals)?;
                            let r = self.number_opt_expression(binary.rhs(), locals)?;
                            return Ok(format!("({l} != {r})"));
                        }
                    }
                    BinaryOp::Logical(LogicalOp::And)
                        if lf == Fact::Boolean && rf == Fact::Boolean =>
                    {
                        let l = self.boolean_expression(binary.lhs(), locals)?;
                        let r = self.boolean_expression(binary.rhs(), locals)?;
                        return Ok(format!("({l} && {r})"));
                    }
                    BinaryOp::Logical(LogicalOp::Or)
                        if lf == Fact::Boolean && rf == Fact::Boolean =>
                    {
                        let l = self.boolean_expression(binary.lhs(), locals)?;
                        let r = self.boolean_expression(binary.rhs(), locals)?;
                        return Ok(format!("({l} || {r})"));
                    }
                    _ => {}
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
                return Ok(format!(
                    "(runtime::vec_elem_get({ref_code}, {idx}).unwrap_or(0) as i64)"
                ));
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
                if unary.op() == UnaryOp::Tilde {
                    let inner = self.int_expression(unary.target(), locals)?;
                    return Ok(format!("(!({inner} as i32) as i64)"));
                }
                if self.expr_fact(unary.target()) == Fact::Int {
                    let inner = self.int_expression(unary.target(), locals)?;
                    return Ok(match unary.op() {
                        UnaryOp::Plus => inner,
                        UnaryOp::Minus => format!("({inner}).wrapping_neg()"),
                        _ => unreachable!(),
                    });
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
                use boa_ast::expression::operator::update::{UpdateOp, UpdateTarget};
                if let UpdateTarget::Identifier(name) = update.target()
                    && locals.get(&name.sym()) == Some(&true)
                    && self.binding_fact(name.sym()) == Fact::Int
                {
                    let id = name.sym().get();
                    return Ok(match update.op() {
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
                    });
                }
            }
            Expression::Binary(binary) => {
                let lf = self.expr_fact(binary.lhs());
                let rf = self.expr_fact(binary.rhs());
                match binary.op() {
                    BinaryOp::Arithmetic(op) if lf == Fact::Int && rf == Fact::Int => {
                        let l = self.int_expression(binary.lhs(), locals)?;
                        let r = self.int_expression(binary.rhs(), locals)?;
                        match op {
                            ArithmeticOp::Add => return Ok(format!("({l}.wrapping_add({r}))")),
                            ArithmeticOp::Sub => return Ok(format!("({l}.wrapping_sub({r}))")),
                            ArithmeticOp::Mul => return Ok(format!("({l}.wrapping_mul({r}))")),
                            ArithmeticOp::Mod => return Ok(format!("(if {r} == 0 {{ 0 }} else {{ {l} % {r} }})")),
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
                        return Ok(expr);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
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
                if matches!(property.field(), PropertyAccessField::Const(name) if Some(name.sym()) == self.intrinsics.length)
                    && self.facts.expression(property.target()).is_array()
                {
                    if let Some((sym, _)) = self.vec_mode(property.target()) {
                        return Ok(format!("(v{}.len() as f64)", sym.get()));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(format!("({receiver}).len()"));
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
                        return Ok(format!("runtime::vec_get({ref_code}, {idx}).unwrap_or(f64::NAN)"));
                    }
                    let receiver = self.array_ref_expression(property.target(), locals)?;
                    return Ok(format!("({receiver}).get_number({idx})?.unwrap_or(f64::NAN)"));
                }
            }
            Expression::Call(call) if self.facts.expression(expr).is_number() => {
                if let Some((generated, Fact::Number)) = self.named_call(call, locals)? {
                    return Ok(generated);
                }
                if let Some((generated, Fact::Int)) = self.named_call(call, locals)? {
                    return Ok(format!("({generated} as f64)"));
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
                    return Ok(format!("runtime::str_char_code_at({receiver}, {idx})?"));
                }
                if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                    && let Expression::Identifier(obj) = prop.target()
                    && Some(obj.sym()) == self.intrinsics.math
                    && let PropertyAccessField::Const(method) = prop.field()
                    && let Some(mname) = self.name(method.sym())
                {
                    match (mname, call.args()) {
                        ("abs", [a]) => {
                            return Ok(format!("({}).abs()", self.number_expression(a, locals)?));
                        }
                        ("floor", [a]) => {
                            if let Expression::Binary(bin) = unwrap_parens_expr(a)
                                && bin.op() == BinaryOp::Arithmetic(ArithmeticOp::Div)
                                && let Expression::Literal(lit) = unwrap_parens_expr(bin.rhs())
                                && let LiteralKind::Int(k) = lit.kind()
                                && *k > 0
                                && !(*k as u64).is_power_of_two()
                            {
                                return Ok(format!(
                                    "runtime::floor_div_const({}, {k}i64)",
                                    self.number_expression(bin.lhs(), locals)?
                                ));
                            }
                            return Ok(format!("({}).floor()", self.number_expression(a, locals)?));
                        }
                        ("ceil", [a]) => {
                            return Ok(format!("({}).ceil()", self.number_expression(a, locals)?));
                        }
                        ("trunc", [a]) => {
                            return Ok(format!("({}).trunc()", self.number_expression(a, locals)?));
                        }
                        ("sqrt", [a]) => {
                            return Ok(format!("({}).sqrt()", self.number_expression(a, locals)?));
                        }
                        _ => {}
                    }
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
                        return Ok(if is_post {
                            format!("{{ let _old = v{id}; v{id} = _old + {delta}; _old }}")
                        } else {
                            format!("{{ v{id} = v{id} + {delta}; v{id} }}")
                        });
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
                                return Ok(if is_post {
                                    format!(
                                        "{{ let _idx = {idx}; let _old = runtime::vec_get_int({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set_int({ref_code}, _idx, _old + {delta})?; _old }}"
                                    )
                                } else {
                                    format!(
                                        "{{ let _idx = {idx}; let _new = runtime::vec_get_int({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; runtime::vec_set_int({ref_code}, _idx, _new)? }}"
                                    )
                                });
                            }
                            let idx = self.number_expression(key, locals)?;
                            return Ok(if is_post {
                                format!(
                                    "{{ let _idx = {idx}; let _old = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN); runtime::vec_set({ref_code}, _idx, _old + {delta})?; _old }}"
                                )
                            } else {
                                format!(
                                    "{{ let _idx = {idx}; let _new = runtime::vec_get({ref_code}, _idx).unwrap_or(f64::NAN) + {delta}; runtime::vec_set({ref_code}, _idx, _new)? }}"
                                )
                            });
                        }
                    }
                    _ => {}
                }
            }
            Expression::Binary(binary)
                if let BinaryOp::Arithmetic(operation) = binary.op()
                    && self.facts.expression(binary.lhs()).is_numeric_or_undef()
                    && self.facts.expression(binary.rhs()).is_numeric_or_undef() =>
            {
                if operation == ArithmeticOp::Exp {
                    let left = self.number_expression(binary.lhs(), locals)?;
                    let right = self.number_expression(binary.rhs(), locals)?;
                    return Ok(format!("runtime::number_pow({left}, {right})"));
                }
                if operation == ArithmeticOp::Mod {
                    let left = self.number_expression(binary.lhs(), locals)?;
                    if self.facts.expression(binary.rhs()) == Fact::Int {
                        let right = self.int_expression(binary.rhs(), locals)?;
                        return Ok(format!("runtime::fmod_fast_int({left}, {right})"));
                    }
                    let right = self.number_expression(binary.rhs(), locals)?;
                    return Ok(format!("runtime::fmod_fast({left}, {right})"));
                }
                if let Some(operator) = arithmetic(operation) {
                    let left = self.number_expression(binary.lhs(), locals)?;
                    let right = self.number_expression(binary.rhs(), locals)?;
                    return Ok(format!("({left} {operator} {right})"));
                }
            }
            Expression::Binary(binary) if let BinaryOp::Bitwise(bit_op) = binary.op() => {
                let left = self.number_expression(binary.lhs(), locals)?;
                let right = self.number_expression(binary.rhs(), locals)?;
                let helper = bitwise_helper(bit_op);
                return Ok(format!("runtime::{helper}({left}, {right})"));
            }
            Expression::Call(call)
                if self.specialize
                    && let Expression::PropertyAccess(PropertyAccess::Simple(property)) =
                        call.function()
                    && let PropertyAccessField::Const(name) = property.field()
                    && Some(name.sym()) == self.intrinsics.char_code_at
                    && let [arg] = call.args()
                    && self.facts.expression(arg) == Fact::Int =>
            {
                let receiver = self.expression(property.target(), locals)?;
                let idx = self.int_expression(arg, locals)?;
                return Ok(format!("runtime::str_char_code_at(&({receiver}), {idx})?"));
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

    pub(super) fn expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        if let Expression::Identifier(name) = expr
            && let Some(lookup) = self.with_lookup(name.sym())
        {
            let fallback = self.with_read(*name, locals);
            return Ok(format!("{{ {lookup} if let Some(__target) = __object {{
                runtime::get(__target, &__key)?
            }} else {{ {fallback} }} }}"));
        }
        if let Expression::Call(call) = expr
            && let Expression::Identifier(name) = unwrap_parens_expr(call.function())
            && let Some(lookup) = self.with_lookup(name.sym())
        {
            let args = self.build_spread_args(call.args(), locals)?;
            let fallback = self.expression_inner(expr, locals).unwrap_or_else(|_| {
                let callee = self.with_read(*name, locals);
                format!("({callee}).call(&({args}))?")
            });
            return Ok(format!("{{ {lookup} if let Some(__target) = __object {{
                let __callee = runtime::get(__target, &__key)?;
                __callee.call_with_receiver(__target.clone(), &({args}))?
            }} else {{ {fallback} }} }}"));
        }
        self.expression_inner(expr, locals)
    }

    pub(super) fn optional_chain(&self, chain: &Optional, locals: &Locals) -> Result<String> {
        let (target, receiver) = match unwrap_parens_expr(chain.target()) {
            Expression::PropertyAccess(PropertyAccess::Simple(access)) => {
                let target = self.expression(access.target(), locals)?;
                let key = match access.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                };
                (format!("runtime::get(&chain_receiver, &({key}))?"), target)
            }
            Expression::PropertyAccess(PropertyAccess::Private(access)) => {
                let target = self.expression(access.target(), locals)?;
                let id = self.private_ids.get(&access.field().description()).ok_or("undeclared private field")?;
                (format!("runtime::get_private_field(&chain_receiver, private_id{id})?"), target)
            }
            Expression::PropertyAccess(PropertyAccess::Super(access)) => {
                let home = self.home_object.ok_or("super property access outside method")?;
                let key = match access.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                };
                (format!("runtime::super_get(&{home}, &({key}), &chain_receiver)?"), self.receiver.into())
            }
            target => (self.expression(target, locals)?, "Value::Undefined".into()),
        };
        let mut code = format!("{{ let chain_receiver = {receiver}; let mut chain_value = {target}; 'optional: {{");
        for operation in chain.chain() {
            if operation.shorted() {
                code.push_str("if matches!(chain_value, Value::Null | Value::Undefined) { break 'optional (Value::Undefined, Value::Undefined); }");
            }
            match operation.kind() {
                OptionalOperationKind::SimplePropertyAccess { field } => {
                    let key = match field {
                        PropertyAccessField::Const(name) => self.text(name.sym()),
                        PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                    };
                    write!(code, "let chain_receiver = chain_value; chain_value = runtime::get(&chain_receiver, &({key}))?;").unwrap();
                }
                OptionalOperationKind::PrivatePropertyAccess { field } => {
                    let id = self.private_ids.get(&field.description()).ok_or("undeclared private field")?;
                    write!(code, "let chain_receiver = chain_value; chain_value = runtime::get_private_field(&chain_receiver, private_id{id})?;").unwrap();
                }
                OptionalOperationKind::Call { args } => {
                    let args = self.build_spread_args(args, locals)?;
                    write!(code, "let chain_args = {args}; chain_value = chain_value.call_with_receiver(chain_receiver, &chain_args)?; let chain_receiver = Value::Undefined;").unwrap();
                }
            }
        }
        code.push_str("(chain_value, chain_receiver) } }");
        Ok(code)
    }

    pub(super) fn expression_inner(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok(match expr {
            Expression::Literal(literal) => match literal.kind() {
                LiteralKind::Int(value) => number(f64::from(*value)),
                LiteralKind::Num(value) => number(*value),
                LiteralKind::BigInt(value) => format!("runtime::bigint_str({:?})", value.to_string()),
                LiteralKind::Bool(value) => format!("Value::Bool({value})"),
                LiteralKind::String(symbol) => self.text(*symbol),
                LiteralKind::Null => "Value::Null".into(),
                _ => return Err(unsupported()),
            },
            Expression::Identifier(name) => self.identifier_expression(expr, *name, locals)?,
            Expression::This(_) if self.shared_bindings => self.receiver.into(),
            Expression::NewTarget(_) if self.shared_bindings => self.new_target.into(),
            Expression::ArrowFunction(function) => {
                self.closure(function.parameters(), function.body(), locals, false, FunctionKind::Arrow)?
            }
            Expression::FunctionExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, false, false,
                )?
            }
            Expression::AsyncArrowFunction(function) => {
                self.closure(function.parameters(), function.body(), locals, true, FunctionKind::Arrow)?
            }
            Expression::AsyncFunctionExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, true, false,
                )?
            }
            Expression::GeneratorExpression(function)
                if self.force_ferric_vm && self.with_scopes.is_empty() && !function.has_binding_identifier() =>
            {
                self.uses_ferric_vm.set(true);
                self.precompile_vm_fn(
                    function.parameters(),
                    function.body(),
                    locals,
                    "ferric_vm::FunctionKind::Generator",
                )?
            }
            Expression::AsyncGeneratorExpression(function)
                if self.force_ferric_vm && self.with_scopes.is_empty() && !function.has_binding_identifier() =>
            {
                self.uses_ferric_vm.set(true);
                self.precompile_vm_fn(
                    function.parameters(),
                    function.body(),
                    locals,
                    "ferric_vm::FunctionKind::AsyncGenerator",
                )?
            }
            Expression::GeneratorExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, false, true,
                )?
            }
            Expression::AsyncGeneratorExpression(function) => {
                self.closure_named(
                    function.name().map(|id| id.sym()), function.has_binding_identifier(),
                    function.parameters(), function.body(), locals, true, true,
                )?
            }
            Expression::Optional(chain) if self.shared_bindings => format!("({}).0", self.optional_chain(chain, locals)?),
            Expression::BinaryInPrivate(b) => {
                let id = self.private_ids.get(&b.lhs().description())
                    .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                let rhs = self.expression(b.rhs(), locals)?;
                format!("Value::Bool(runtime::has_private_field(&({rhs}), private_id{id})?)")
            }
            Expression::TemplateLiteral(tmpl) => self.template_literal_expression(tmpl, locals)?,
            Expression::TaggedTemplate(tagged) => self.tagged_template_expression(tagged, locals)?,
            Expression::Yield(yield_expr) => {
                let target = yield_expr.target()
                    .map(|e| self.expression(e, locals))
                    .transpose()?
                    .unwrap_or_else(|| "Value::Undefined".into());
                let suspension = if yield_expr.delegate() {
                    format!(
                        "runtime::generator::yield_delegate(__gen_ch_body.clone(), {target}, {}).await?",
                        self.in_async_generator
                    )
                } else if self.in_async_generator {
                    format!("runtime::generator::yield_async_value(__gen_ch_body.clone(), {target}).await?")
                } else {
                    format!("runtime::generator::yield_value(__gen_ch_body.clone(), {target}).await?")
                };
                let completion = if self.completion_boundary.is_some() {
                    "runtime::Completion::Return(value)"
                } else {
                    "value"
                };
                format!("match {suspension} {{ runtime::generator::Resume::Next(value) => value, runtime::generator::Resume::Return(value) => return Ok({completion}), }}")
            }
            Expression::ImportCall(call) if call.phase() == ImportPhase::Evaluation => self.import_call_expression(call, locals)?,
            Expression::ImportMeta(_) => {
                let referrer = self.module_referrer.ok_or_else(unsupported)?;
                format!("runtime::modules::import_meta({referrer})?")
            }
            Expression::Await(await_) if self.asynchronous => {
                let operand = self.expression(await_.target(), locals)?;
                format!("runtime::promise::await_value({operand}).await?")
            }
            Expression::Parenthesized(inner) => self.expression(inner.expression(), locals)?,
            Expression::ArrayLiteral(array) => self.array_literal_expression(array, locals)?,
            Expression::ObjectLiteral(object) => self.object_literal_expression(expr, object, locals)?,
            Expression::RegExpLiteral(re) => {
                let pat = self.name(re.pattern()).unwrap_or("");
                let flags = self.name(re.flags()).unwrap_or("");
                format!("runtime::regexp::make_regexp({pat:?}, {flags:?})?")
            }
            Expression::ClassExpression(class) => {
                let name = class.name().map(|name| name.sym());
                let (binding_name, inferred_name) = if class.name_scope().is_some() {
                    (name, None)
                } else {
                    (None, name)
                };
                self.compile_class(
                    binding_name,
                    inferred_name.map(|sym| self.text(sym)),
                    class.super_ref(),
                    class.constructor(),
                    class.elements(),
                    locals,
                )?
            }
            Expression::SuperCall(call) => {
                let super_ctor = self.super_ctor.ok_or_else(|| at(expr, "super() call outside derived constructor"))?;
                let args = if call.arguments().iter().any(|a| matches!(a, Expression::Spread(_))) {
                    self.build_spread_args(call.arguments(), locals)?
                } else {
                    let list = call.arguments().iter().map(|a| self.expression(a, locals)).collect::<Result<Vec<_>>>()?;
                    format!("vec![{}]", list.join(", "))
                };
                format!(
                    "{{ let super_constructor = {super_ctor}.super_constructor()?; let super_args = {args}; {super_ctor}.construct(super_constructor, &super_args)? }}"
                )
            }
            Expression::PropertyAccess(property) => self.property_access_expression(expr, property, locals)?,
            Expression::Assign(assign) => self.assign_expression(expr, assign, locals)?,
            Expression::Update(update) => self.update_expression(expr, update, locals)?,
            Expression::Conditional(cond) => {
                let c = if self.specialize && self.facts.expression(cond.condition()) == Fact::Boolean {
                    self.boolean_expression(cond.condition(), locals)?
                } else {
                    format!("({}).truthy()", self.expression(cond.condition(), locals)?)
                };
                let t = self.expression(cond.if_true(), locals)?;
                let f = self.expression(cond.if_false(), locals)?;
                format!("(if {c} {{ {t} }} else {{ {f} }})")
            }
            Expression::Unary(unary) => self.unary_expression(expr, unary, locals)?,
            Expression::Binary(binary) => self.binary_expression(expr, binary, locals)?,
            Expression::Call(call) => self.call_expression(expr, call, locals)?,
            Expression::New(new_expr) => self.new_expression(expr, new_expr, locals)?,
            _ => return Err(unsupported()),
        })
    }

    fn identifier_expression(&self, expr: &Expression, name: Identifier, locals: &Locals) -> Result<String> {
        Ok({
        let symbol = name.sym();
        if locals.contains_key(&symbol) {
            if self.shared_bindings {
                return Ok(format!("v{}.get()?", symbol.get()));
            }
            let fact = self.facts.binding(symbol);
            if fact == Fact::Int {
                format!("Value::Number(v{} as f64)", symbol.get())
            } else if fact == Fact::Number {
                format!("Value::Number(v{})", symbol.get())
            } else if fact == Fact::NumberOrUndefined {
                format!(
                    "v{}.map_or(Value::Undefined, Value::Number)",
                    symbol.get()
                )
            } else if fact == Fact::Boolean {
                format!("Value::Bool(v{})", symbol.get())
            } else if self.specialize && let Some((_, mode)) = self.vec_mode(expr) {
                match mode {
                    VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                        "Value::Array(runtime::ArrayHandle::packed(v{}.iter().map(|&x| f64::from(x)).collect()))",
                        symbol.get()
                    ),
                    VecMode::I64MutRef => format!(
                        "Value::Array(runtime::ArrayHandle::packed(v{}.iter().map(|&x| x as f64).collect()))",
                        symbol.get()
                    ),
                    _ => format!(
                        "Value::Array(runtime::ArrayHandle::packed(v{}.to_vec()))",
                        symbol.get()
                    ),
                }
            } else if fact.is_array() {
                format!("Value::Array(v{}.clone())", symbol.get())
            } else {
                format!("v{}.clone()", symbol.get())
            }
        } else {
            if let Some(name) = self.error_name(symbol) {
                return Ok(format!("runtime::error_constructor({name:?})"));
            }
            match self.name(symbol) {
                Some("undefined") => "Value::Undefined".into(),
                Some("Infinity") => number(f64::INFINITY),
                Some("NaN") => number(f64::NAN),
                Some("globalThis") if self.shared_bindings => "runtime::global_this()".into(),
                Some("$262") if self.shared_bindings => "runtime::test262_object()".into(),
                Some("JSON") => "runtime::json_object()".into(),
                Some("Symbol") => "runtime::symbol_function()".into(),
                Some("Reflect") => "runtime::reflect_object()".into(),
                Some("Proxy") => "runtime::proxy_function()".into(),
                Some("Map") => "runtime::collections::map_function()".into(),
                Some("Set") => "runtime::collections::set_function()".into(),
                Some("WeakMap") => "runtime::collections::weakmap_function()".into(),
                Some("WeakSet") => "runtime::collections::weakset_function()".into(),
                Some("WeakRef") => "runtime::collections::weakref_function()".into(),
                Some("FinalizationRegistry") => "runtime::collections::finalization_registry_function()".into(),
                Some("RegExp") => "runtime::regexp::regexp_function()".into(),
                Some("Date") => "runtime::date::date_function()".into(),
                Some("Promise") => "runtime::promise::promise_function()".into(),
                Some("Atomics") => "runtime::typed_array::atomics_object()".into(),
                Some("Temporal") => "runtime::temporal::temporal_object()".into(),
                Some("Iterator") => "runtime::extras::iterator_function()".into(),
                Some("DisposableStack") => "runtime::extras::disposable_stack_function()".into(),
                Some("AsyncDisposableStack") => "runtime::extras::async_disposable_stack_function()".into(),
                Some("AggregateError") => "runtime::date::aggregate_error_constructor()".into(),
                Some("SuppressedError") => "runtime::date::suppressed_error_constructor()".into(),
                Some("parseInt" | "parseFloat" | "isNaN" | "isFinite"
                    | "decodeURI" | "decodeURIComponent" | "encodeURI" | "encodeURIComponent") => {
                    format!("runtime::read_global({}, false)?", self.text(symbol))
                }
                Some("ArrayBuffer") => "runtime::typed_array::array_buffer_function()".into(),
                Some("SharedArrayBuffer") => "runtime::typed_array::shared_array_buffer_function()".into(),
                Some("DataView") => "runtime::typed_array::data_view_function()".into(),
                Some("Int8Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Int8)".into(),
                Some("Uint8Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint8)".into(),
                Some("Uint8ClampedArray") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint8Clamped)".into(),
                Some("Int16Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Int16)".into(),
                Some("Uint16Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint16)".into(),
                Some("Int32Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Int32)".into(),
                Some("Uint32Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Uint32)".into(),
                Some("Float16Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Float16)".into(),
                Some("Float32Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Float32)".into(),
                Some("Float64Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::Float64)".into(),
                Some("BigInt64Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::BigInt64)".into(),
                Some("BigUint64Array") => "runtime::typed_array::typed_array_function(runtime::typed_array::TypedArrayKind::BigUint64)".into(),
                Some("Object") => "runtime::object_function()".into(),
                Some("String") => "runtime::string_function()".into(),
                Some("Number") => "runtime::number_function()".into(),
                Some("Array") => "runtime::array_function()".into(),
                Some("Math") => "runtime::math_object()".into(),
                Some("BigInt") => "runtime::bigint_function()".into(),
                Some("Boolean") => "runtime::boolean_function()".into(),
                Some("eval") if self.allow_ferric_vm => {
                    self.uses_ferric_vm.set(true);
                    self.vm_needs_parser.set(true);
                    "Value::compiled_function(false, |_, _, args| ferric_vm::indirect_eval(args))".into()
                }
                Some("eval") if self.shared_bindings => {
                    "Value::compiled_function(false, |_, _, _| Err(\"runtime-created JavaScript source is outside the native subset\".into()))".into()
                }
                Some(ctor_name) if self.allow_ferric_vm && dynamic_function_kind(ctor_name).is_some() => {
                    let kind = dynamic_function_kind(ctor_name).unwrap();
                    self.uses_ferric_vm.set(true);
                    self.vm_needs_parser.set(true);
                    format!("Value::compiled_function(true, |_, _, args| ferric_vm::dynamic_function({kind}, args))")
                }
                Some("Function") => "runtime::function_constructor()".into(),
                _ if self.can_resolve_global_property(symbol) => {
                    format!("runtime::read_global({}, false)?", self.text(symbol))
                }
                _ => return Err(at(expr, "unbound identifier or unsupported capture")),
            }
        }
        })
    }

    fn template_literal_expression(&self, tmpl: &boa_ast::expression::literal::TemplateLiteral, locals: &Locals) -> Result<String> {
        Ok({
        let mut parts = Vec::new();
        for elem in tmpl.elements() {
            match elem {
                boa_ast::expression::literal::TemplateElement::String(sym) => {
                    let s = self.text(*sym);
                    if !s.is_empty() {
                        parts.push(s);
                    }
                }
                boa_ast::expression::literal::TemplateElement::Expr(e) => {
                    let ev = self.expression(e, locals)?;
                    parts.push(format!("runtime::to_string({ev})?"));
                }
            }
        }
        if parts.is_empty() {
            "Value::static_text(&[])".into()
        } else if parts.len() == 1 {
            parts.into_iter().next().unwrap()
        } else {
            format!("runtime::concat_strings(&[{}])?", parts.join(", "))
        }
        })
    }

    fn tagged_template_expression(&self, tagged: &boa_ast::expression::TaggedTemplate, locals: &Locals) -> Result<String> {
        Ok({
        let mut cooked_parts = Vec::new();
        for c in tagged.cookeds() {
            match c {
                Some(sym) => cooked_parts.push(self.text(*sym)),
                None => cooked_parts.push("Value::Undefined".into()),
            }
        }
        let mut raw_parts = Vec::new();
        for r in tagged.raws() {
            raw_parts.push(self.text(*r));
        }
        let mut arg_exprs = Vec::new();
        for e in tagged.exprs() {
            arg_exprs.push(self.expression(e, locals)?);
        }
        let tag_call = match unwrap_parens_expr(tagged.tag()) {
            Expression::PropertyAccess(prop) => {
                let (recv, key) = self.property(prop, locals)?;
                format!("{{ let _recv = {recv}; let _key = {key}; let _fn = runtime::get(&_recv, &_key)?; _fn.call_with_receiver(_recv, &_targs)? }}")
            }
            other => {
                let callee = self.expression(other, locals)?;
                format!("({callee}).call(&_targs)?")
            }
        };
        format!(
            "{{ let _raw = Value::array(vec![{}]); runtime::freeze_array(&_raw)?; let _tmpl = Value::array(vec![{}]); runtime::set_template_raw(&_tmpl, _raw)?; let mut _targs = vec![_tmpl]; _targs.extend([{}]); {tag_call} }}",
            raw_parts.join(", "),
            cooked_parts.join(", "),
            arg_exprs.join(", "),
        )
        })
    }

    fn import_call_expression(&self, call: &boa_ast::expression::ImportCall, locals: &Locals) -> Result<String> {
        Ok({
        let referrer = self.module_referrer;
        if referrer.is_some() && self.allow_ferric_vm
            && !matches!(
                unwrap_parens_expr(call.specifier()),
                Expression::Literal(lit) if matches!(lit.kind(), LiteralKind::String(_))
            )
        {
            self.uses_ferric_vm.set(true);
            self.vm_needs_parser.set(true);
        }
        let has_operand = |symbol| {
            contains(call.specifier(), symbol)
                || call.options().is_some_and(|options| contains(options, symbol))
        };
        let yields = has_operand(ContainsSymbol::YieldExpression);
        let suspends = yields || has_operand(ContainsSymbol::AwaitExpression);
        let specifier = self.expression(call.specifier(), locals)?;
        let options = call.options().map(|options| self.expression(options, locals))
            .transpose()?.unwrap_or_else(|| "Value::Undefined".into());
        let operands = format!("let specifier = {specifier}; let options = {options};");
        if yields {
            // A generator return resumes at the yield and must leave
            // the generator instead of becoming an import rejection.
            let (outcome, normal) = if self.completion_boundary.is_some() {
                ("runtime::Completion", "runtime::Completion::Normal")
            } else {
                ("Value", "Value::Undefined")
            };
            format!(
                "{{ let mut operands = None; let outcome: JsResult<{outcome}> = async {{
                    {operands} operands = Some((specifier, options)); Ok({normal})
                }}.await; match outcome {{
                    Ok(value) => match operands {{
                        Some(values) => runtime::modules::import({referrer:?}, Ok(values)),
                        None => return Ok(value),
                    }},
                    Err(error) => runtime::modules::import({referrer:?}, Err(error)),
                }} }}"
            )
        } else {
            let evaluate = if suspends {
                format!("async {{ {operands} Ok((specifier, options)) }}.await")
            } else {
                format!("(|| {{ {operands} Ok((specifier, options)) }})()")
            };
            format!("runtime::modules::import({referrer:?}, {evaluate})")
        }
        })
    }

    fn array_literal_expression(&self, array: &boa_ast::expression::literal::ArrayLiteral, locals: &Locals) -> Result<String> {
        Ok({
        if array.as_ref().iter().any(|element| matches!(element, Some(Expression::Spread(_)))) {
            let mut code = String::from("{ let mut items = Vec::new();");
            for element in array.as_ref() {
                match element {
                    Some(Expression::Spread(spread)) => {
                        let target = self.expression(spread.target(), locals)?;
                        write!(code, "let mut iter = runtime::get_iterator(&({target}))?; while let Some(v) = iter.step()? {{ items.push(v); }}").unwrap();
                    }
                    Some(element) => {
                        let val = self.expression(element, locals)?;
                        write!(code, "items.push({val});").unwrap();
                    }
                    None => code.push_str("items.push(Value::Hole);"),
                }
            }
            code.push_str("Value::array(items) }");
            return Ok(code);
        }
        if self.specialize
            && array.as_ref().iter().all(|element| {
                element
                    .as_ref()
                    .is_some_and(|expr| self.facts.expression(expr).is_number())
            })
        {
            let values = array
                .as_ref()
                .iter()
                .flatten()
                .map(|expr| self.number_expression(expr, locals))
                .collect::<Result<Vec<_>>>()?;
            return Ok(format!(
                "Value::Array(runtime::ArrayHandle::packed(vec![{}]))",
                values.join(", ")
            ));
        }
        let values = array
            .as_ref()
            .iter()
            .map(|element| match element {
                Some(element) => self.expression(element, locals),
                None => Ok("Value::Hole".into()),
            })
            .collect::<Result<Vec<_>>>()?;
        format!("Value::array(vec![{}])", values.join(", "))
        })
    }

    fn object_literal_expression(&self, expr: &Expression, object: &boa_ast::expression::literal::ObjectLiteral, locals: &Locals) -> Result<String> {
        Ok({
        let mut code = String::from("{ let object = Value::object();");
        for property in object.properties() {
            if let PropertyDefinition::SpreadObject(spread) = property {
                let source = self.expression(spread, locals)?;
                write!(code, "runtime::copy_data_properties(&object, &({source}), &[])?;").unwrap();
                continue;
            }
            if let PropertyDefinition::IdentifierReference(ident) = property {
                let key = self.text(ident.sym());
                let id_expr = Expression::Identifier(*ident);
                let value = self.expression(&id_expr, locals)?;
                write!(code, "runtime::define_literal_property(&object, runtime::property_key({key})?, {value}, false)?;").unwrap();
                continue;
            }
            let (name, value, prototype_setter, accessor, is_method) = match property {
                PropertyDefinition::Property(name, value) => {
                    (name, self.expression(value, locals)?,
                        matches!(name, PropertyName::Literal(name) if self.name(name.sym()) == Some("__proto__")), None, false)
                }
                PropertyDefinition::MethodDefinition(method)
                    if self.shared_bindings && matches!(
                        method.kind(), MethodDefinitionKind::Ordinary | MethodDefinitionKind::Async
                            | MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator
                            | MethodDefinitionKind::Get | MethodDefinitionKind::Set
                    ) =>
                {
                    let mc = self.clone_for_body(self.receiver, Some("home_object"), self.super_ctor);
                    let value = mc.closure_gen(
                        method.parameters(),
                        method.body(),
                        locals,
                        matches!(method.kind(), MethodDefinitionKind::Async | MethodDefinitionKind::AsyncGenerator),
                        matches!(method.kind(), MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator),
                        FunctionKind::Method,
                        None,
                    )?;
                    let value = format!("{{ let home_object = object.clone(); {value} }}");
                    let accessor = match method.kind() {
                        MethodDefinitionKind::Get => Some(true),
                        MethodDefinitionKind::Set => Some(false),
                        _ => None,
                    };
                    (method.name(), value, false, accessor, true)
                }
                _ => return Err(at(expr, "object literal requires data properties or ordinary methods")),
            };
            let key = match name {
                PropertyName::Literal(name) => self.text(name.sym()),
                PropertyName::Computed(key) => self.expression(key, locals)?,
            };
            if let Some(getter) = accessor {
                let prefix = if getter { "Some(\"get \")" } else { "Some(\"set \")" };
                write!(code, "{{ let __k = runtime::property_key({key})?; let __v = ({value}).with_function_name_for_key(&__k, {prefix}); runtime::define_literal_accessor(&object, __k, __v, {getter}); }}").unwrap();
            } else if is_method {
                write!(code, "{{ let __k = runtime::property_key({key})?; let __v = ({value}).with_function_name_for_key(&__k, None); runtime::define_literal_property(&object, __k, __v, {prototype_setter})?; }}").unwrap();
            } else {
                write!(code, "runtime::define_literal_property(&object, runtime::property_key({key})?, {value}, {prototype_setter})?;").unwrap();
            }
        }
        code.push_str("object }");
        code
        })
    }

    fn property_access_expression(&self, expr: &Expression, property: &PropertyAccess, locals: &Locals) -> Result<String> {
        Ok({
        match property {
            PropertyAccess::Private(priv_acc) => {
                let id = self.private_ids.get(&priv_acc.field().description())
                    .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                let target = self.expression(priv_acc.target(), locals)?;
                return Ok(format!("runtime::get_private_field(&({target}), private_id{id})?"));
            }
            PropertyAccess::Super(super_acc) => {
                let home = self.home_object.ok_or_else(|| at(expr, "super property access outside method"))?;
                let key = match super_acc.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(e) => self.expression(e, locals)?,
                };
                return Ok(format!("runtime::super_get(&{home}, &({key}), &({}))?", self.receiver));
            }
            PropertyAccess::Simple(_) => {}
        }
        if let PropertyAccess::Simple(property) = property
            && let Expression::Identifier(object) = property.target()
            && self.with_objects(object.sym()).is_empty()
            && matches!(self.name(object.sym()), Some("Object" | "Array"))
            && let PropertyAccessField::Const(name) = property.field()
            && self.name(name.sym()) == Some("prototype")
        {
            return Ok(if self.name(object.sym()) == Some("Object") {
                "runtime::object_prototype()".into()
            } else {
                "runtime::array_prototype()".into()
            });
        }
        if self.specialize
            && let Some((receiver, row, col)) = self.matrix_number_access(property, locals)?
        {
            return Ok(format!(
                "({receiver}).get_nested_number({row}, {col})?.map_or(Value::Undefined, Value::Number)"
            ));
        }
        if self.specialize
            && let PropertyAccess::Simple(prop) = property
            && self.facts.expression(prop.target()).is_array()
            && let PropertyAccessField::Expr(key) = prop.field()
            && self.facts.expression(key) == Fact::Int
        {
            let idx = self.int_expression(key, locals)?;
            if let Some((sym, mode)) = self.vec_mode(prop.target()) {
                let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                    format!("v{}", sym.get())
                } else {
                    format!("&v{}", sym.get())
                };
                return Ok(match mode {
                    VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                        "runtime::vec_elem_get_int({ref_code}, {idx}).map_or(Value::Undefined, |x| Value::Number(f64::from(x)))"
                    ),
                    VecMode::I64MutRef => format!(
                        "runtime::vec_i64_get_int({ref_code}, {idx}).map_or(Value::Undefined, |x| Value::Number(x as f64))"
                    ),
                    _ => format!(
                        "runtime::vec_get_int({ref_code}, {idx}).map_or(Value::Undefined, Value::Number)"
                    ),
                });
            }
            let receiver = self.array_ref_expression(prop.target(), locals)?;
            return Ok(format!("({receiver}).get_numeric_int({idx})?"));
        }
        if let Some((receiver, index)) = self.numeric_array_access(property, locals)? {
            if let PropertyAccess::Simple(prop) = property
                && let Some((sym, mode)) = self.vec_mode(prop.target())
            {
                let ref_code = if self.unboxed_vec_params.contains_key(&sym) {
                    format!("v{}", sym.get())
                } else {
                    format!("&v{}", sym.get())
                };
                return Ok(match mode {
                    VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                        "runtime::vec_elem_get({ref_code}, {index}).map_or(Value::Undefined, |x| Value::Number(f64::from(x)))"
                    ),
                    VecMode::I64MutRef => format!(
                        "runtime::vec_i64_get({ref_code}, {index}).map_or(Value::Undefined, |x| Value::Number(x as f64))"
                    ),
                    _ => format!(
                        "runtime::vec_get({ref_code}, {index}).map_or(Value::Undefined, Value::Number)"
                    ),
                });
            }
            return Ok(format!("({receiver}).get_numeric({index})?"));
        }
        if let PropertyAccess::Simple(property) = property
            && self.facts.expression(property.target()).is_array()
            && matches!(property.field(), PropertyAccessField::Const(name) if self.name(name.sym()) == Some("length"))
        {
            if let Some((sym, _)) = self.vec_mode(property.target()) {
                return Ok(format!("Value::Number(v{}.len() as f64)", sym.get()));
            }
            let receiver = self.array_ref_expression(property.target(), locals)?;
            return Ok(format!("Value::Number(({receiver}).len())"));
        }
        let (target, key) = self
            .property_ref(property, locals)
            .map_err(|reason| at(expr, &reason))?;
        format!("runtime::get({target}, {key})?")
        })
    }

    fn unary_expression(&self, expr: &Expression, unary: &boa_ast::expression::operator::Unary, locals: &Locals) -> Result<String> {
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

    fn binary_expression(&self, expr: &Expression, binary: &boa_ast::expression::operator::Binary, locals: &Locals) -> Result<String> {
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

