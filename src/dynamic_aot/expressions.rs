use super::*;

impl<'a> Compiler<'a> {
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
            Expression::ArrowFunction(_)
            | Expression::FunctionExpression(_)
            | Expression::AsyncArrowFunction(_)
            | Expression::AsyncFunctionExpression(_)
            | Expression::GeneratorExpression(_)
            | Expression::AsyncGeneratorExpression(_) => {
                self.function_literal_expression(expr, locals)?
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
            Expression::Yield(yield_expr) => self.yield_expression(yield_expr, locals)?,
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


    fn function_literal_expression(&self, expr: &Expression, locals: &Locals) -> Result<String> {
        Ok(match expr {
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
            _ => unreachable!(),
        })
    }

    fn yield_expression(&self, yield_expr: &boa_ast::expression::Yield, locals: &Locals) -> Result<String> {
        Ok({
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
        })
    }

    fn identifier_expression(&self, expr: &Expression, name: Identifier, locals: &Locals) -> Result<String> {
        let symbol = name.sym();
        if locals.contains_key(&symbol) {
            self.local_identifier_expression(expr, symbol, locals)
        } else {
            self.nonlocal_identifier_expression(expr, name, symbol, locals)
        }
    }

    fn local_identifier_expression(&self, expr: &Expression, symbol: Sym, _locals: &Locals) -> Result<String> {
        Ok({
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
        })
    }

    fn nonlocal_identifier_expression(&self, expr: &Expression, _name: Identifier, symbol: Sym, _locals: &Locals) -> Result<String> {
        Ok({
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
        })
    }
}
