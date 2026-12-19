use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn function(&mut self, function: &FunctionDeclaration, out: &mut String) -> Result<()> {
        let mut locals = Locals::new();
        let mut parameters = Vec::new();
        for parameter in function.parameters().as_ref() {
            if parameter.init().is_some() || parameter.is_rest_param() {
                return Err("default and rest parameters are outside the native subset".into());
            }
            let Binding::Identifier(name) = parameter.variable().binding() else {
                return Err("destructured parameters are outside the native subset".into());
            };
            self.binding(&mut locals, name.sym(), true)?;
            parameters.push(name.sym());
        }
        let symbol = function.name().sym();
        let signature = self.signatures.get(&symbol);
        let parameter_facts = parameters
            .iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    *name,
                    signature.map_or(Fact::Generic, |signature| signature.parameters[index]),
                )
            })
            .collect::<Vec<_>>();
        self.returns_int = signature.is_some_and(|signature| signature.returns == Fact::Int);
        self.returns_number = signature.is_some_and(|signature| signature.returns == Fact::Number);
        self.returns_number_opt =
            signature.is_some_and(|signature| signature.returns == Fact::NumberOrUndefined);
        self.returns_boolean =
            signature.is_some_and(|signature| signature.returns == Fact::Boolean);
        self.facts = if self.specialize {
            let param_tuples = parameters.iter().enumerate().filter_map(|(index, name)| {
                signature
                    .and_then(|s| s.parameter_tuples.get(index))
                    .and_then(|t| t.as_ref().map(|tup| (*name, tup.clone())))
            });
            Facts::infer_with_tuples(
                function.body().statements(),
                parameter_facts.iter().copied(),
                param_tuples,
                &self.signatures,
                self.intrinsics,
            )
        } else {
            Facts::default()
        };
        self.borrowed_arrays.clear();
        self.unboxed_vec_params.clear();
        self.int_overrides.clear();
        let mut setup = String::new();
        let args = parameter_facts
            .iter()
            .enumerate()
            .map(|(index, (sym, fact))| {
                let name = sym.get();
                if self.shared_bindings {
                    writeln!(setup, "let v{name} = runtime::Binding::new(p{name});").unwrap();
                    return format!("p{name}: Value");
                }
                let vec_mode = signature
                    .and_then(|s| s.param_vec_mode.get(index).copied())
                    .unwrap_or(VecMode::None);
                if vec_mode == VecMode::Ref {
                    self.unboxed_vec_params.insert(*sym, VecMode::Ref);
                    return format!("v{name}: &[f64]");
                }
                if vec_mode == VecMode::MutRef {
                    self.unboxed_vec_params.insert(*sym, VecMode::MutRef);
                    return format!("v{name}: &mut Vec<f64>");
                }
                if vec_mode == VecMode::U8Ref {
                    self.unboxed_vec_params.insert(*sym, VecMode::U8Ref);
                    return format!("v{name}: &[u8]");
                }
                if vec_mode == VecMode::U8MutRef {
                    self.unboxed_vec_params.insert(*sym, VecMode::U8MutRef);
                    return format!("v{name}: &mut Vec<u8>");
                }
                if vec_mode == VecMode::I32MutRef {
                    self.unboxed_vec_params.insert(*sym, VecMode::I32MutRef);
                    return format!("v{name}: &mut Vec<i32>");
                }
                let reassigned = signature
                    .and_then(|s| s.parameter_reassigned.get(index).copied())
                    .unwrap_or(true);
                if fact.is_array() && self.facts.binding(*sym).is_array() && !reassigned {
                    self.borrowed_arrays.insert(*sym);
                    return format!("v{name}: &runtime::ArrayHandle");
                }
                let (representation, variant) = match fact {
                    Fact::Int => ("i64", "Int"),
                    Fact::Number => ("f64", "Number"),
                    Fact::NumberOrUndefined => ("Option<f64>", "NumberOpt"),
                    Fact::Boolean => ("bool", "Bool"),
                    Fact::Array | Fact::U8Array | Fact::NumberArray | Fact::NumberMatrix => {
                        ("runtime::ArrayHandle", "Array")
                    }
                    _ => return format!("mut v{name}: Value"),
                };
                if self.facts.binding(*sym) == *fact
                    || (fact.is_array() && self.facts.binding(*sym).is_array())
                {
                    format!("mut v{name}: {representation}")
                } else {
                    if *fact == Fact::Int {
                        writeln!(setup, "let mut v{name} = Value::Number(p{name} as f64);").unwrap();
                    } else if *fact == Fact::NumberOrUndefined {
                        writeln!(
                            setup,
                            "let mut v{name} = p{name}.map_or(Value::Undefined, Value::Number);"
                        )
                        .unwrap();
                    } else {
                        writeln!(setup, "let mut v{name} = Value::{variant}(p{name});").unwrap();
                    }
                    format!("p{name}: {representation}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let return_type = if self.returns_int {
            "i64"
        } else if self.returns_number {
            "f64"
        } else if self.returns_number_opt {
            "Option<f64>"
        } else if self.returns_boolean {
            "bool"
        } else {
            "Value"
        };
        writeln!(
            out,
            "#[inline]\nfn f{}({args}) -> JsResult<{return_type}> {{",
            symbol.get()
        )
        .unwrap();
        out.push_str(&setup);
        let enclosing_strict = self.strict;
        self.strict |= function.body().strict();
        self.try_emit_u31_mod_fast_path(
            function.body().statements(),
            &parameter_facts,
            &locals,
            out,
        )?;
        let body = self.statement_list(function.body().statements(), &mut locals, true, out);
        self.strict = enclosing_strict;
        body?;
        if self.returns_boolean {
            out.push_str("Ok(false)\n");
        } else if !self.returns_int && !self.returns_number && !self.returns_number_opt {
            out.push_str("Ok(Value::Undefined)\n");
        }
        out.push_str("}\n");
        self.borrowed_arrays.clear();
        self.unboxed_vec_params.clear();
        self.int_overrides.clear();
        Ok(())
    }

    pub(super) fn closure_named(
        &self,
        name: Option<Sym>,
        has_binding_identifier: bool,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        asynchronous: bool,
        generator: bool,
    ) -> Result<String> {
        let kind = FunctionKind::Ordinary;
        let Some(sym) = name else {
            return self.closure_gen(parameters, body, captures, asynchronous, generator, kind, None);
        };
        if !has_binding_identifier {
            let value = self.closure_gen(parameters, body, captures, asynchronous, generator, kind, None)?;
            return Ok(format!("({value}).with_function_name({})", self.text(sym)));
        }
        let mut inner_captures = captures.clone();
        inner_captures.insert(sym, false);
        let fn_expr = self.closure_gen(parameters, body, &inner_captures, asynchronous, generator, kind, Some(sym))?;
        let text = self.text(sym);
        Ok(format!(
            "{{ let v{id} = runtime::Binding::uninitialized(); let fn_val = ({fn_expr}).with_function_name({text}); v{id}.initialize(fn_val.clone()); fn_val }}",
            id = sym.get()
        ))
    }

    pub(super) fn closure(
        &self,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        asynchronous: bool,
        kind: FunctionKind,
    ) -> Result<String> {
        self.closure_gen(parameters, body, captures, asynchronous, false, kind, None)
    }

    pub(super) fn closure_gen(
        &self,
        parameters: &FormalParameterList,
        body: &FunctionBody,
        captures: &Locals,
        asynchronous: bool,
        generator: bool,
        kind: FunctionKind,
        name: Option<Sym>,
    ) -> Result<String> {
        let async_body = asynchronous || generator;
        let mut compiler = Self {
            interner: self.interner,
            intrinsics: self.intrinsics,
            functions: self.functions.clone(),
            facts: Facts::default(),
            signatures: Signatures::default(),
            borrowed_arrays: Default::default(),
            unboxed_vec_params: Default::default(),
            int_overrides: Default::default(),
            returns_int: false,
            returns_number: false,
            returns_number_opt: false,
            returns_boolean: false,
            control_targets: Vec::new(),
            completion_boundary: None,
            specialize: false,
            shared_bindings: true,
            with_scopes: self.with_scopes.clone(),
            with_binding_depths: self.with_binding_depths.clone(),
            asynchronous: async_body,
            in_async_generator: asynchronous && generator,
            strict: self.strict || body.strict(),
            receiver: "js_this.clone()",
            new_target: "js_new_target.clone()",
            home_object: self.home_object,
            super_ctor: None,
            pending_label: None,
            private_ids: self.private_ids.clone(),
            next_private_id: self.next_private_id.clone(),
            test_host: self.test_host,
            module_referrer: self.module_referrer,
            allow_ferric_vm: self.allow_ferric_vm,
            force_ferric_vm: self.force_ferric_vm,
            uses_ferric_vm: std::cell::Cell::new(false),
            vm_needs_parser: std::cell::Cell::new(false),
        };
        let mut scope = captures.clone();
        let mut expression = String::from("{\n");
        let mut names = ReferencedNames::default();
        let _ = body.visit_with(&mut names);
        for parameter in parameters.as_ref() {
            let _ = parameter.visit_with(&mut names);
        }
        if self.allow_ferric_vm {
            let mut eval = EvalOrDynamicFinder { eval: self.interner.get("eval") };
            let uses_eval = body.visit_with(&mut eval).is_break()
                || parameters.as_ref().iter().any(|parameter| {
                    parameter.init().is_some_and(|init| init.visit_with(&mut eval).is_break())
                });
            if uses_eval {
                // Runtime source can refer to any visible binding and to this
                // even when the function's static source does not mention them.
                names.bindings.extend(captures.keys().copied());
                names.receiver = true;
            }
        }
        let arrow = kind == FunctionKind::Arrow;
        let captures_derived_this = arrow && names.receiver && self.super_ctor.is_some();
        if captures_derived_this {
            compiler.receiver = self.receiver;
            compiler.super_ctor = self.super_ctor;
        }
        let arguments_sym = if !arrow { self.interner.get("arguments") } else { None };
        let var_names = var_declared_names(body);
        let lex_names = lexically_declared_names(body);
        let param_bound_names: BTreeSet<Sym> = parameters.as_ref().iter()
            .flat_map(|p| bound_names(p.variable().binding()))
            .collect();
        // Body declarations can shadow arguments after parameter evaluation.
        let needs_arguments = arguments_sym.is_some_and(|sym| {
            (names.bindings.contains(&sym) || (self.allow_ferric_vm && captures.contains_key(&sym)))
                && !param_bound_names.contains(&sym)
                && (parameters.has_expressions() || (!lex_names.contains(&sym)
                    && !body.statements().iter().filter_map(general_function)
                        .any(|(name, _, _, _, _)| name == sym)))
        });
        let captured = names.bindings.iter()
            .filter(|symbol| captures.contains_key(symbol) && !(needs_arguments && arguments_sym == Some(**symbol)))
            .map(|symbol| symbol.get())
            .collect::<Vec<_>>();
        for id in &captured {
            writeln!(expression, "let v{id} = v{id}.clone();").unwrap();
        }
        for object in &compiler.with_scopes {
            writeln!(expression, "let {object} = {object}.clone();").unwrap();
        }
        if self.home_object == Some("home_object") {
            writeln!(expression, "let home_object = home_object.clone();").unwrap();
        }
        if captures_derived_this {
            expression.push_str("let derived_this = derived_this.clone();\n");
        } else if arrow && names.receiver {
            writeln!(expression, "let lexical_this = {};", self.receiver).unwrap();
        }
        if arrow && names.new_target {
            writeln!(expression, "let lexical_new_target = {};", self.new_target).unwrap();
        }
        let constructable = kind == FunctionKind::Ordinary && !asynchronous && !generator;
        let expected_len = parameters.as_ref().iter().take_while(|p| !p.is_rest_param() && p.init().is_none()).count();
        let mapped_arguments = needs_arguments && !compiler.strict && parameters.is_simple();
        if mapped_arguments {
            writeln!(expression, "Value::compiled_function_with_callee({constructable}, {expected_len}, {asynchronous}, {generator}, move |callee, receiver, new_target, args| {{").unwrap();
        } else {
            writeln!(expression, "Value::compiled_function({constructable}, move |receiver, new_target, args| {{").unwrap();
        }
        if names.receiver && !captures_derived_this {
            let receiver = if arrow {
                "lexical_this.clone()"
            } else if compiler.strict {
                "receiver"
            } else {
                "runtime::sloppy_receiver(receiver)"
            };
            writeln!(expression, "let js_this = {receiver};").unwrap();
        }
        if names.new_target {
            let target = if arrow { "lexical_new_target.clone()" } else { "new_target" };
            writeln!(expression, "let js_new_target = {target};").unwrap();
        }
        if async_body {
            if captures_derived_this {
                expression.push_str("let derived_this = derived_this.clone();\n");
            }
            for object in &compiler.with_scopes {
                writeln!(expression, "let {object} = {object}.clone();").unwrap();
            }
            for id in &captured {
                writeln!(expression, "let v{id} = v{id}.clone();").unwrap();
            }
            if self.home_object == Some("home_object") {
                writeln!(expression, "let home_object = home_object.clone();").unwrap();
            }
        }
        compiler.record_with_bindings(param_bound_names.iter().copied().chain(name));
        if needs_arguments {
            compiler.record_with_bindings(arguments_sym);
        }
        let mut declared = Locals::new();
        for (index, parameter) in parameters.as_ref().iter().enumerate() {
            for sym in bound_names(parameter.variable().binding()) {
                if declared.contains_key(&sym) {
                    continue;
                }
                compiler.binding(&mut declared, sym, true)?;
                scope.insert(sym, true);
                writeln!(
                    expression,
                    "let v{} = runtime::Binding::uninitialized();",
                    sym.get(),
                )
                .unwrap();
            }
            let argument = if parameter.is_rest_param() {
                format!("Value::array(args.get({index}..).unwrap_or_default().to_vec())")
            } else {
                format!("args.get({index}).cloned().unwrap_or(Value::Undefined)")
            };
            writeln!(expression, "let arg{index} = {argument};").unwrap();
        }
        if needs_arguments {
            let sym = arguments_sym.unwrap();
            scope.insert(sym, true);
            let arguments = if mapped_arguments {
                let mut seen = BTreeSet::new();
                let aliases = parameters.as_ref().iter().enumerate().rev().filter_map(|(index, parameter)| {
                    let Binding::Identifier(id) = parameter.variable().binding() else { unreachable!() };
                    seen.insert(id.sym()).then(|| format!("({index}, v{}.clone())", id.sym().get()))
                }).collect::<Vec<_>>().join(", ");
                format!("runtime::make_mapped_arguments_object(args, callee, &[{aliases}])")
            } else {
                "runtime::make_arguments_object(args, true)".into()
            };
            writeln!(expression, "let v{} = runtime::Binding::new({arguments});", sym.get()).unwrap();
        }
        let emit_param_binds = |expression: &mut String| -> Result<()> {
            for (index, parameter) in parameters.as_ref().iter().enumerate() {
                let val_expr = if let Some(initializer) = parameter.init() {
                    let initializer = compiler.expression(initializer, &scope)?;
                    let initializer = if let Binding::Identifier(id) = parameter.variable().binding()
                        && is_anonymous_function_def(parameter.init().unwrap())
                    {
                        format!("({initializer}).with_function_name({})", compiler.text(id.sym()))
                    } else {
                        initializer
                    };
                    format!("if matches!(arg{index}, Value::Undefined) {{ {initializer} }} else {{ arg{index} }}")
                } else {
                    format!("arg{index}")
                };
                compiler.emit_bind(parameter.variable().binding(), &val_expr, &scope, BindMode::Initialize, expression)?;
            }
            Ok(())
        };
        if generator {
            emit_param_binds(&mut expression)?;
            expression.push_str("let __gen_ch = std::rc::Rc::new(runtime::generator::GeneratorChannel::default());\n");
            expression.push_str("let __gen_ch_body = __gen_ch.clone();\n");
            let spawn_fn = if asynchronous { "spawn_async_generator" } else { "spawn_generator" };
            writeln!(expression, "Ok(runtime::generator::{spawn_fn}(__gen_ch, async move {{").unwrap();
            if self.home_object == Some("home_object") {
                writeln!(expression, "let home_object = home_object.clone();").unwrap();
            }
            for sym in declared.keys() {
                writeln!(expression, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
            if needs_arguments && let Some(sym) = arguments_sym {
                writeln!(expression, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
        } else if asynchronous {
            expression.push_str("Ok(runtime::promise::spawn(async move {\n");
            if needs_arguments && let Some(sym) = arguments_sym {
                writeln!(expression, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
            emit_param_binds(&mut expression)?;
        } else {
            emit_param_binds(&mut expression)?;
        }
        if needs_arguments {
            declared.insert(arguments_sym.unwrap(), true);
        }
        if parameters.has_expressions() {
            // Parameter-initializer closures retain the parameter environment, even
            // when the body declares a var with the same name.
            for symbol in &var_names {
                if declared.contains_key(symbol) {
                    let id = symbol.get();
                    writeln!(expression, "let v{id} = runtime::Binding::new(v{id}.get()?);")
                        .unwrap();
                }
            }
        }
        compiler.record_with_bindings(var_names.iter().copied().chain(lex_names));
        compiler.declare_var_scope(
            var_names,
            body.statements(),
            &declared,
            &mut scope,
            &mut expression,
        )?;
        compiler.statement_list_with_parameters(body.statements(), &mut scope, true, &mut expression, &declared)?;
        expression.push_str("Ok(Value::Undefined)\n");
        if async_body {
            expression.push_str("}))\n");
        }
        expression.push_str("})");
        if !mapped_arguments {
            write!(expression, ".with_function_length({expected_len})").unwrap();
            if asynchronous || generator {
                write!(expression, ".with_function_kind_prototype({asynchronous}, {generator})").unwrap();
            }
        }
        expression.push_str("\n}");
        if compiler.uses_ferric_vm.get() {
            self.uses_ferric_vm.set(true);
        }
        if compiler.vm_needs_parser.get() {
            self.vm_needs_parser.set(true);
        }
        Ok(expression)
    }

}
