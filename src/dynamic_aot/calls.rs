use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn named_call(
        &self,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<Option<(String, Fact)>> {
        let Expression::Identifier(name) = call.function() else {
            return Ok(None);
        };
        if call.args().iter().any(|arg| matches!(arg, Expression::Spread(_))) {
            return Ok(None);
        }
        let symbol = name.sym();
        let Some(&arity) = self.functions.get(&symbol) else {
            return Ok(None);
        };
        let signature = self.signatures.get(&symbol);
        let mut code = String::from("{");
        let mut vec_binds = Vec::new();
        for (index, arg) in call.args().iter().enumerate() {
            let vec_mode = signature
                .and_then(|s| s.param_vec_mode.get(index).copied())
                .unwrap_or(VecMode::None);
            if vec_mode != VecMode::None
                && let Some((sym, local_mode)) = self.vec_mode(arg)
            {
                let arg_code = match (vec_mode, local_mode) {
                    (VecMode::Ref, _) | (VecMode::U8Ref, VecMode::U8Ref | VecMode::U8MutRef) => {
                        if self.unboxed_vec_params.contains_key(&sym) {
                            format!("&*v{}", sym.get())
                        } else {
                            format!("&v{}", sym.get())
                        }
                    }
                    (VecMode::MutRef, VecMode::MutRef)
                    | (VecMode::U8MutRef, VecMode::U8MutRef)
                    | (VecMode::I32MutRef, VecMode::I32MutRef) => {
                        if self.unboxed_vec_params.contains_key(&sym) {
                            format!("&mut *v{}", sym.get())
                        } else {
                            format!("&mut v{}", sym.get())
                        }
                    }
                    _ => unreachable!(),
                };
                vec_binds.push(format!("let _arg{index} = {arg_code};"));
                continue;
            }
            let fact = signature.and_then(|signature| signature.parameters.get(index));
            let reassigned = signature
                .and_then(|s| s.parameter_reassigned.get(index).copied())
                .unwrap_or(true);
            let arg = match fact {
                Some(Fact::Int) => self.int_expression(arg, locals)?,
                Some(Fact::Number) => self.number_expression(arg, locals)?,
                Some(Fact::NumberOrUndefined) => self.number_opt_expression(arg, locals)?,
                Some(Fact::Boolean) => self.boolean_expression(arg, locals)?,
                Some(f) if f.is_array() => {
                    if !reassigned {
                        self.array_ref_expression(arg, locals)?
                    } else {
                        self.array_expression(arg, locals)?
                    }
                }
                _ => self.expression(arg, locals)?,
            };
            write!(code, "let _arg{index} = {arg};").unwrap();
        }
        for bind in vec_binds {
            code.push_str(&bind);
        }
        let arguments = (0..arity)
            .map(|index| {
                if index < call.args().len() {
                    format!("_arg{index}")
                } else {
                    "Value::Undefined".into()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        write!(code, "f{}({arguments})? }}", symbol.get()).unwrap();
        let ret = signature.map_or(Fact::Generic, |s| s.returns);
        Ok(Some((code, ret)))
    }

    pub(super) fn build_spread_args(&self, args: &[Expression], locals: &Locals) -> Result<String> {
        let mut code = String::from("{ let mut spread_args = Vec::new();");
        for arg in args {
            match arg {
                Expression::Spread(spread) => {
                    let target = self.expression(spread.target(), locals)?;
                    write!(code, "let mut iter = runtime::get_iterator(&({target}))?; while let Some(v) = iter.step()? {{ spread_args.push(v); }}").unwrap();
                }
                expr => {
                    let val = self.expression(expr, locals)?;
                    write!(code, "spread_args.push({val});").unwrap();
                }
            }
        }
        code.push_str("spread_args }");
        Ok(code)
    }


    pub(super) fn call_expression(
        &self,
        expr: &Expression,
        call: &boa_ast::expression::Call,
        locals: &Locals,
    ) -> Result<String> {
        let unsupported = || at(expr, "expression is outside the native subset");
        Ok({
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
        let has_spread = call.args().iter().any(|arg| matches!(arg, Expression::Spread(_)));
        if !self.allow_ferric_vm
            && let Expression::Identifier(name) = unwrap_parens_expr(call.function())
            && !locals.contains_key(&name.sym())
            && !self.functions.contains_key(&name.sym())
            && self.with_objects(name.sym()).is_empty()
            && self.name(name.sym()) == Some("Function")
        {
            return Err(at(expr, "runtime-created JavaScript source is outside the native subset"));
        }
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
                return Ok(format!(
                    "ferric_vm::direct_eval(&[{}], &[{}], {}, {})?",
                    args.join(", "),
                    env_pairs.join(", "),
                    self.strict,
                    self.receiver,
                ));
            }
        }
        if let Expression::Optional(chain) = unwrap_parens_expr(call.function()) {
            let reference = self.optional_chain(chain, locals)?;
            let args = self.build_spread_args(call.args(), locals)?;
            return Ok(format!("{{ let (callee, _call_recv) = {reference}; let call_args = {args}; callee.call_with_receiver(_call_recv, &call_args)? }}"));
        }
        if has_spread {
            let args_vec = self.build_spread_args(call.args(), locals)?;
            return Ok(match unwrap_parens_expr(call.function()) {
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
            });
        }
        let args = call
            .args()
            .iter()
            .map(|arg| self.expression(arg, locals))
            .collect::<Result<Vec<_>>>()?;
        match unwrap_parens_expr(call.function()) {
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
                match (self.name(name.sym()), args.as_slice()) {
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
            Expression::PropertyAccess(PropertyAccess::Super(super_acc)) => {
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
            Expression::PropertyAccess(PropertyAccess::Private(priv_acc)) => {
                let id = self.private_ids.get(&priv_acc.field().description())
                    .copied().ok_or_else(|| at(expr, "undeclared private field"))?;
                let receiver = self.expression(priv_acc.target(), locals)?;
                format!(
                    "{{ let _priv_recv = {receiver}; let _priv_callee = runtime::get_private_field(&_priv_recv, private_id{id})?; let _priv_args = [{}]; _priv_callee.call_with_receiver(_priv_recv, &_priv_args)? }}",
                    args.join(", "),
                )
            }
            Expression::PropertyAccess(PropertyAccess::Simple(property)) => {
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
                let method = self.name(name.sym()).ok_or_else(unsupported)?;
                let receiver_id = match property.target() {
                    Expression::Identifier(id) => Some(id.sym()),
                    _ => None,
                };
                let target_name = receiver_id.and_then(|id| self.name(id));
                let shortcut = match (target_name, method, args.as_slice()) {
                    (Some("console"), "log", [value]) => Some(format!("runtime::log({value})?")),
                    (Some("performance"), "now", []) => Some("runtime::monotonic_millis()".into()),
                    (Some("Math"), _, _) if receiver_id.is_some_and(|id| !locals.contains_key(&id)) => {
                        math_call(method, &args)
                    }
                    _ => None,
                };
                if let Some(fallback) = shortcut {
                    if let Some(lookup) = receiver_id.and_then(|id| self.with_lookup(id)) {
                        let key = self.text(name.sym());
                        format!("{{ {lookup} if let Some(__target) = __object {{
                            let _call_recv = runtime::get(__target, &__key)?;
                            let _call_callee = runtime::get(&_call_recv, &({key}))?;
                            let _call_args = [{}];
                            _call_callee.call_with_receiver(_call_recv, &_call_args)?
                        }} else {{ {fallback} }} }}", args.join(", "))
                    } else {
                        fallback
                    }
                } else if matches!(target_name, Some(
                    "Object" | "Number" | "String" | "Array" | "BigInt" | "JSON" | "Symbol" | "Reflect" | "Proxy" | "Math"
                    | "Map" | "Set" | "WeakMap" | "WeakSet" | "WeakRef" | "FinalizationRegistry" | "RegExp" | "Date" | "Atomics" | "Temporal" | "Iterator" | "DisposableStack" | "AsyncDisposableStack"
                    | "ArrayBuffer" | "SharedArrayBuffer" | "DataView"
                    | "Int8Array" | "Uint8Array" | "Uint8ClampedArray"
                    | "Int16Array" | "Uint16Array" | "Int32Array" | "Uint32Array"
                    | "Float16Array" | "Float32Array" | "Float64Array"
                    | "BigInt64Array" | "BigUint64Array"
                )) {
                    let receiver = self.expression(property.target(), locals)?;
                    format!(
                        "runtime::prepare_method({receiver}, {method:?})?.invoke(vec![{}])?",
                        args.join(", ")
                    )
                } else if target_name == Some("Promise")
                    && matches!(method, "resolve" | "reject" | "all" | "race" | "allSettled" | "any" | "withResolvers" | "try")
                {
                    let receiver = self.expression(property.target(), locals)?;
                    format!(
                        "runtime::prepare_method({receiver}, {method:?})?.invoke(vec![{}])?",
                        args.join(", ")
                    )
                } else if self.specialize
                    && method == "fill"
                    && let [val_arg] = call.args()
                    && self.facts.expression(val_arg).is_number()
                    && let Some(len_arg) = array_ctor_single_arg(property.target(), self.intrinsics)
                {
                    let len_code = self.number_expression(len_arg, locals)?;
                    let val_code = self.number_expression(val_arg, locals)?;
                    format!(
                        "Value::Array(runtime::ArrayHandle::filled_number({len_code}, {val_code})?)"
                    )
                } else if method == "push"
                    && self.facts.expression(property.target()).is_array()
                    && let [arg] = call.args()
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
            function => {
                let target = self.expression(function, locals)?;
                format!("({target}).call(&[{}])?", args.join(", "))
            }
        }
        })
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

}

pub(super) fn array_ctor_single_arg(expr: &Expression, intrinsics: Intrinsics) -> Option<&Expression> {
    match unwrap_parens_expr(expr) {
        Expression::New(new_expr) => {
            let call = new_expr.call();
            if let Expression::Identifier(ctor) = call.function()
                && Some(ctor.sym()) == intrinsics.array
                && let [arg] = call.args()
            {
                return Some(arg);
            }
            None
        }
        Expression::Call(call) => {
            if let Expression::Identifier(ctor) = call.function()
                && Some(ctor.sym()) == intrinsics.array
                && let [arg] = call.args()
            {
                return Some(arg);
            }
            None
        }
        _ => None,
    }
}

pub(super) fn math_call(method: &str, args: &[String]) -> Option<String> {
    Some(match (method, args) {
        ("abs", [a]) => format!("Value::Number(({a}).number()?.abs())"),
        ("floor", [a]) => format!("Value::Number(({a}).number()?.floor())"),
        ("ceil", [a]) => format!("Value::Number(({a}).number()?.ceil())"),
        ("trunc", [a]) => format!("Value::Number(({a}).number()?.trunc())"),
        ("round", [a]) => format!("Value::Number(runtime::number_round(({a}).number()?))"),
        ("sqrt", [a]) => format!("Value::Number(({a}).number()?.sqrt())"),
        ("imul", [a, b]) => format!(
            "Value::Number(f64::from(runtime::to_i32(({a}).number()?).wrapping_mul(runtime::to_i32(({b}).number()?))))"
        ),
        _ => return None,
    })
}
