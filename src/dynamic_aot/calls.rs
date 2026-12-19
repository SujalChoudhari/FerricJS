use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn call_expression(
        &self,
        expr: &Expression,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<String> {
        if let Some((generated, ret_fact)) = self.named_call(call, locals)? {
            return Ok(match ret_fact {
                Fact::Int => format!("Value::Number(({generated}) as f64)"),
                Fact::Number => format!("Value::Number({generated})"),
                Fact::NumberOrUndefined => {
                    format!("({generated}).map_or(Value::Undefined, Value::Number)")
                }
                Fact::Boolean => format!("Value::Bool({generated})"),
                _ => generated,
            });
        }
        if self.specialize
            && let Expression::PropertyAccess(PropertyAccess::Simple(property)) =
                call.function()
            && let PropertyAccessField::Const(name) = property.field()
            && self.facts.expression(property.target()) == Fact::String
        {
            if Some(name.sym()) == self.intrinsics.trim && call.args().is_empty() {
                let receiver = self.value_ref_expression(property.target(), locals)?;
                return Ok(format!("runtime::str_trim({receiver})?"));
            }
            if Some(name.sym()) == self.intrinsics.char_code_at
                && let [arg] = call.args()
                && self.facts.expression(arg) == Fact::Int
            {
                let receiver = self.value_ref_expression(property.target(), locals)?;
                let idx = self.int_expression(arg, locals)?;
                return Ok(format!(
                    "Value::Number(runtime::str_char_code_at({receiver}, {idx})?)"
                ));
            }
        }
        if !self.allow_ferric_vm
            && let Expression::Identifier(name) = unwrap_parens_expr(call.function())
            && !locals.contains_key(&name.sym())
            && !self.functions.contains_key(&name.sym())
            && self.with_objects(name.sym()).is_empty()
            && self.name(name.sym()) == Some("Function")
        {
            return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
        }
        if let Some(code) = self.call_eval_or_spread(expr, call, locals)? {
            return Ok(code);
        }
        let args = call
            .args()
            .iter()
            .map(|arg| self.expression(arg, locals))
            .collect::<Result<Vec<_>>>()?;
        Ok(match unwrap_parens_expr(call.function()) {
            Expression::Identifier(name) => self.call_identifier_expression(call, *name, &args, locals)?,
            Expression::PropertyAccess(property) => self.call_member_expression(expr, property, &args, call.args(), locals)?,
            function => {
                let target = self.expression(function, locals)?;
                format!("({target}).call(&[{}])?", args.join(", "))
            }
        })
    }

    fn call_eval_or_spread(
        &self,
        expr: &Expression,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<Option<String>> {
        let has_spread = call.args().iter().any(|arg| matches!(arg, Expression::Spread(_)));
        if let Expression::Identifier(name) = unwrap_parens_expr(call.function())
            && !locals.contains_key(&name.sym())
            && self.name(name.sym()) == Some("eval")
        {
            if !self.allow_ferric_vm {
                return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
            }
            if !has_spread {
                self.uses_ferric_vm.set(true);
                self.vm_needs_parser.set(true);
                let args = call.args().iter()
                    .map(|arg| self.expression(arg, locals))
                    .collect::<Result<Vec<_>>>()?;
                let mut env_pairs = Vec::new();
                for sym in locals.keys() {
                    if let Some(ident) = self.name(*sym) {
                        env_pairs.push(format!("({ident:?}, v{}.clone())", sym.get()));
                    }
                }
                return Ok(Some(format!(
                    "ferric_vm::direct_eval(&[{}], &[{}], {}, {})?",
                    args.join(", "),
                    env_pairs.join(", "),
                    self.strict,
                    self.receiver,
                )));
            }
        }
        if let Expression::Optional(chain) = unwrap_parens_expr(call.function()) {
            let reference = self.optional_chain(chain, locals)?;
            let args = self.build_spread_args(call.args(), locals)?;
            return Ok(Some(format!("{{ let (callee, _call_recv) = {reference}; let call_args = {args}; callee.call_with_receiver(_call_recv, &call_args)? }}")));
        }
        if has_spread {
            let args_vec = self.build_spread_args(call.args(), locals)?;
            return Ok(Some(match unwrap_parens_expr(call.function()) {
                Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
                    let receiver = self.expression(property.target(), locals)?;
                    let key = match property.field() {
                        PropertyAccessField::Const(name) => self.text(name.sym()),
                        PropertyAccessField::Expr(expr) => self.expression(expr, locals)?,
                    };
                    format!(
                        "{{ let _call_recv = {receiver}; let callee = runtime::get(&_call_recv, &({key}))?; let spread_args = {args_vec}; callee.call_with_receiver(_call_recv, &spread_args)? }}"
                    )
                }
                Expression::PropertyAccess(PropertyAccess::Private(access)) => {
                    let id = self.private_ids.get(&access.field().description())
                        .ok_or_else(|| at(expr, "undeclared private field"))?;
                    let receiver = self.expression(access.target(), locals)?;
                    format!("{{ let _priv_recv = {receiver}; let _priv_callee = runtime::get_private_field(&_priv_recv, private_id{id})?; let spread_args = {args_vec}; _priv_callee.call_with_receiver(_priv_recv, &spread_args)? }}")
                }
                Expression::PropertyAccess(PropertyAccess::Super(access)) => {
                    let home = self.home_object.ok_or_else(|| at(expr, "super method call outside method"))?;
                    let key = match access.field() {
                        PropertyAccessField::Const(name) => self.text(name.sym()),
                        PropertyAccessField::Expr(key) => self.expression(key, locals)?,
                    };
                    format!("{{ let _super_recv = {}; let callee = runtime::super_get(&{home}, &({key}), &_super_recv)?; let spread_args = {args_vec}; callee.call_with_receiver(_super_recv, &spread_args)? }}", self.receiver)
                }
                function => {
                    let target = if let Expression::Identifier(name) = function
                        && !self.with_objects(name.sym()).is_empty()
                    {
                        self.with_read(*name, locals)
                    } else {
                        self.expression(function, locals)?
                    };
                    format!("{{ let callee = {target}; let spread_args = {args_vec}; callee.call(&spread_args)? }}")
                }
            }));
        }
        Ok(None)
    }

    fn call_identifier_expression(
        &self,
        call: &boa_ast::expression::Call,
        name: Identifier,
        args: &[String],
        locals: &Locals,
    ) -> Result<String> {
        Ok(match &Expression::Identifier(name) {
            Expression::Identifier(name) if locals.contains_key(&name.sym()) => {
                let callee = self.expression_inner(&Expression::Identifier(*name), locals)?;
                format!("({callee}).call(&[{}])?", args.join(", "))
            }
            Expression::Identifier(name)
                if !locals.contains_key(&name.sym()) && self.error_name(name.sym()).is_some() =>
            {
                let name = self.error_name(name.sym()).unwrap();
                format!("runtime::error_constructor({name:?}).call(&[{}])?", args.join(", "))
            }
            Expression::Identifier(name)
                if self.allow_ferric_vm
                    && !locals.contains_key(&name.sym())
                    && self.name(name.sym()).and_then(dynamic_function_kind).is_some() =>
            {
                let kind = self.name(name.sym()).and_then(dynamic_function_kind).unwrap();
                self.uses_ferric_vm.set(true);
                self.vm_needs_parser.set(true);
                format!(
                    "ferric_vm::dynamic_function({kind}, &[{}])?",
                    args.join(", "),
                )
            }
            Expression::Identifier(name) if !locals.contains_key(&name.sym()) && !self.functions.contains_key(&name.sym()) => {
                match (self.name(name.sym()), args) {
                    (Some("readText"), []) => "runtime::read_text()?".into(),
                    (Some("print"), [value]) if self.test_host => format!("runtime::log({value})?"),
                    (Some("Number"), _) => format!("runtime::number_function().call(&[{}])?", args.join(", ")),
                    (Some("Boolean"), _) => format!("runtime::boolean_function().call(&[{}])?", args.join(", ")),
                    (Some("Object"), _) => format!("runtime::object_function().call(&[{}])?", args.join(", ")),
                    (Some("BigInt"), _) => format!("runtime::bigint_function().call(&[{}])?", args.join(", ")),
                    (Some("Symbol"), _) => format!("runtime::symbol_function().call(&[{}])?", args.join(", ")),
                    (Some("Promise"), _) => format!("runtime::promise::promise_function().call(&[{}])?", args.join(", ")),
                    (Some("DisposableStack" | "AsyncDisposableStack"), _) => {
                        format!("({}).call(&[{}])?", self.expression(call.function(), locals)?, args.join(", "))
                    }
                    (Some("String"), _) => format!("runtime::string_function().call(&[{}])?", args.join(", ")),
                    (Some("parseInt" | "parseFloat" | "isNaN" | "isFinite"
                        | "decodeURI" | "decodeURIComponent" | "encodeURI" | "encodeURIComponent"), _) => {
                        format!("runtime::read_global({}, false)?.call(&[{}])?", self.text(name.sym()), args.join(", "))
                    }
                    (Some("Array"), _) => {
                        format!("runtime::array_new(vec![{}])?", args.join(", "))
                    }
                    _ => {
                        let callee = self.expression_inner(&Expression::Identifier(*name), locals)?;
                        format!("({callee}).call(&[{}])?", args.join(", "))
                    }
                }
            }
            _ => unreachable!(),
        })
    }

    fn call_member_expression(
        &self,
        expr: &Expression,
        property: &PropertyAccess,
        args: &[String],
        raw_args: &[Expression],
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok(match property {
            PropertyAccess::Super(super_acc) => {
                let home = self.home_object.ok_or_else(|| at(expr, "super method call outside method"))?;
                let key = match super_acc.field() {
                    PropertyAccessField::Const(name) => self.text(name.sym()),
                    PropertyAccessField::Expr(e) => self.expression(e, locals)?,
                };
                format!(
                    "{{ let _super_recv = {}; let _super_callee = runtime::super_get(&{home}, &({key}), &_super_recv)?; let _super_args = [{}]; _super_callee.call_with_receiver(_super_recv, &_super_args)? }}",
                    self.receiver,
                    args.join(", "),
                )
            }
            PropertyAccess::Private(priv_acc) => {
                let id = self.private_ids.get(&priv_acc.field().description())
                    .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                let receiver = self.expression(priv_acc.target(), locals)?;
                format!(
                    "{{ let _priv_recv = {receiver}; let _priv_callee = runtime::get_private_field(&_priv_recv, private_id{id})?; let _priv_args = [{}]; _priv_callee.call_with_receiver(_priv_recv, &_priv_args)? }}",
                    args.join(", "),
                )
            }
            PropertyAccess::Simple(property) => {
                let PropertyAccessField::Const(name) = property.field() else {
                    if self.shared_bindings {
                        let PropertyAccessField::Expr(key) = property.field() else {
                            unreachable!();
                        };
                        let receiver = self.expression(property.target(), locals)?;
                        let key = self.expression(key, locals)?;
                        return Ok(format!(
                            "{{ let _call_recv = {receiver}; let _call_callee = runtime::get(&_call_recv, &({key}))?; let _call_args = [{}]; _call_callee.call_with_receiver(_call_recv, &_call_args)? }}",
                            args.join(", "),
                        ));
                    }
                    return Err(unsupported());
                };
                let method = self.name(name.sym()).unwrap_or_default();
                if let Some(code) = self.call_member_builtin(property, Some(method), args, raw_args, locals)? {
                    return Ok(code);
                }
                if let Some(code) = self.call_member_array_fast_path(property, method, args, raw_args, locals)? {
                    code
                } else if matches!(
                    method,
                    "push"
                        | "pop"
                        | "shift"
                        | "split"
                        | "trim"
                        | "charCodeAt"
                        | "charAt"
                        | "slice"
                        | "substring"
                        | "indexOf"
                        | "startsWith"
                        | "endsWith"
                        | "includes"
                        | "replaceAll"
                        | "fill"
                        | "join"
                        | "reverse"
                        | "valueOf"
                        | "propertyIsEnumerable"
                        | "toString"
                        | "toLocaleString"
                        | "then"
                        | "catch"
                ) {
                    let receiver = self.expression(property.target(), locals)?;
                    format!(
                        "runtime::prepare_method({receiver}, {method:?})?.invoke(vec![{}])?",
                        args.join(", ")
                    )
                } else if self.shared_bindings {
                    let receiver = self.expression(property.target(), locals)?;
                    let key = self.text(name.sym());
                    format!(
                        "{{ let _call_recv = {receiver}; let _call_callee = runtime::get(&_call_recv, &({key}))?; let _call_args = [{}]; _call_callee.call_with_receiver(_call_recv, &_call_args)? }}",
                        args.join(", "),
                    )
                } else {
                    return Err(at(expr, "method is outside the native subset"));
                }
            }
        })
    }

    fn call_member_builtin(
        &self,
        property: &boa_ast::expression::access::SimplePropertyAccess,
        method: Option<&str>,
        args: &[String],
        raw_args: &[Expression],
        locals: &Locals,
    ) -> Result<Option<String>> {
        let simple = property;
        let receiver_id = match simple.target() {
            Expression::Identifier(id) => Some(id.sym()),
            _ => None,
        };
        let builtin = match (receiver_id.and_then(|id| self.name(id)), method.unwrap_or_default(), args) {
            (Some("console"), "log", [value]) => Some(format!("runtime::log({value})?")),
            (Some("performance"), "now", []) => Some("runtime::monotonic_millis()".into()),
            (Some("Math"), _, _) if receiver_id.is_some_and(|id| !locals.contains_key(&id)) => {
                math_call(method.unwrap_or_default(), args)
            }
            _ => None,
        };
        if let Some(code) = builtin {
            return Ok(Some(code));
        }
        if let Some(method) = method
            && self.specialize
            && self.facts.expression(simple.target()).is_array()
        {
            match (method, raw_args) {
                ("push", [arg]) => {
                    if let Some((sym, _)) = self.vec_mode(simple.target()) {
                        let value = self.number_expression(arg, locals)?;
                        return Ok(Some(format!("{{ v{}.push({value}); Value::Number(v{}.len() as f64) }}", sym.get(), sym.get())));
                    }
                    let receiver = self.array_ref_expression(simple.target(), locals)?;
                    let value = self.number_expression(arg, locals)?;
                    return Ok(Some(format!("({receiver}).push_numeric({value})?")));
                }
                ("pop", []) => {
                    if let Some((sym, _)) = self.vec_mode(simple.target()) {
                        return Ok(Some(format!("v{}.pop().map_or(Value::Undefined, Value::Number)", sym.get())));
                    }
                    let receiver = self.array_ref_expression(simple.target(), locals)?;
                    return Ok(Some(format!("({receiver}).pop_numeric()?")));
                }
                ("slice", [start, end]) if self.facts.expression(start) == Fact::Int && self.facts.expression(end) == Fact::Int => {
                    let receiver = self.array_ref_expression(simple.target(), locals)?;
                    let start = self.int_expression(start, locals)?;
                    let end = self.int_expression(end, locals)?;
                    return Ok(Some(format!("({receiver}).slice_numeric_int({start}, {end})?")));
                }
                ("slice", [start]) if self.facts.expression(start) == Fact::Int => {
                    let receiver = self.array_ref_expression(simple.target(), locals)?;
                    let start = self.int_expression(start, locals)?;
                    return Ok(Some(format!("({receiver}).slice_numeric_from_int({start})?")));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    pub(super) fn new_expression(
        &self,
        expr: &Expression,
        new_expr: &boa_ast::expression::New,
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok({
        let call = new_expr.call();
        if let Expression::Identifier(name) = unwrap_parens_expr(call.function())
            && !locals.contains_key(&name.sym())
            && self.with_objects(name.sym()).is_empty()
            && let Some(kind) = self.name(name.sym()).and_then(dynamic_function_kind)
        {
            if self.allow_ferric_vm {
                self.uses_ferric_vm.set(true);
                self.vm_needs_parser.set(true);
                let args = call
                    .args()
                    .iter()
                    .map(|arg| self.expression(arg, locals))
                    .collect::<Result<Vec<_>>>()?;
                return Ok(format!(
                    "ferric_vm::dynamic_function({kind}, &[{}])?",
                    args.join(", "),
                ));
            }
            if self.name(name.sym()) == Some("Function") {
                return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
            }
        }
        if let Expression::Identifier(name) = call.function()
            && self.with_objects(name.sym()).is_empty()
            && self.name(name.sym()) == Some("Array")
        {
            let args = call
                .args()
                .iter()
                .map(|arg| self.expression(arg, locals))
                .collect::<Result<Vec<_>>>()?;
            format!("runtime::array_new(vec![{}])?", args.join(", "))
        } else if self.shared_bindings || matches!(unwrap_parens_expr(call.function()),
            Expression::Identifier(name) if matches!(self.name(name.sym()), Some("Number" | "BigInt" | "Boolean" | "String" | "Object" | "Symbol" | "Promise")))
        {
            let target = self.expression(call.function(), locals)?;
            if call.args().iter().any(|arg| matches!(arg, Expression::Spread(_))) {
                let args_vec = self.build_spread_args(call.args(), locals)?;
                format!("{{ let spread_args = {args_vec}; ({target}).construct(&spread_args)? }}")
            } else {
                let args = call.args().iter().map(|arg| self.expression(arg, locals))
                    .collect::<Result<Vec<_>>>()?;
                format!("({target}).construct(&[{}])?", args.join(", "))
            }
        } else {
            return Err(unsupported());
        }
        })
    }


    fn call_member_array_fast_path(
        &self,
        property: &boa_ast::expression::access::SimplePropertyAccess,
        method: &str,
        args: &[String],
        raw_args: &[Expression],
        locals: &Locals,
    ) -> Result<Option<String>> {
        Ok(Some(if method == "push"
                    && self.facts.expression(property.target()).is_array()
                    && let [arg] = raw_args
                    && (self.facts.expression(arg).is_number()
                        || (self.facts.expression(arg).is_numeric_or_undef()
                            && matches!(
                                self.vec_mode(property.target()),
                                Some((_, VecMode::MutRef))
                            )))
                {
                    let number = self.number_expression(arg, locals)?;
                    if let Some((sym, VecMode::MutRef)) = self.vec_mode(property.target()) {
                        let id = sym.get();
                        format!("{{ v{id}.push({number}); Value::Number(v{id}.len() as f64) }}")
                    } else {
                        let receiver = self.array_ref_expression(property.target(), locals)?;
                        format!(
                            "{{ let array = {receiver}; if let Some(callee) = array.own_push() {{ callee.call_with_receiver(Value::Array(array.clone()), &[Value::Number({number})])? }} else {{ array.push_number({number})? }} }}"
                        )
                    }
                } else if method == "pop"
                    && args.is_empty()
                    && let Some((sym, VecMode::MutRef)) = self.vec_mode(property.target())
                {
                    format!("v{}.pop().map_or(Value::Undefined, Value::Number)", sym.get())

        } else {
            return Ok(None);
        }))
    }
}
