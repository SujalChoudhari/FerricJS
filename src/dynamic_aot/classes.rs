use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn class_field_value(&self, initializer: Option<&Expression>, key: &str, private: bool, locals: &Locals) -> Result<String> {
        let Some(initializer) = initializer else { return Ok("Value::Undefined".into()); };
        if !is_anonymous_function_def(initializer) {
            return self.expression(initializer, locals);
        }
        let name = if private { key.to_owned() } else { format!("runtime::function_name_for_key(&({key}), None)") };
        if let Expression::ClassExpression(class) = unwrap_parens_expr(initializer) {
            return self.compile_class(None, Some(name), class.super_ref(), class.constructor(), class.elements(), locals);
        }
        let value = self.expression(initializer, locals)?;
        Ok(format!("({value}).with_function_name({name})"))
    }

    pub(super) fn compile_class(
        &self,
        name: Option<Sym>,
        inferred_name: Option<String>,
        super_ref: Option<&Expression>,
        constructor: Option<&FunctionExpression>,
        elements: &[ClassElement],
        locals: &Locals,
    ) -> Result<String> {
        if !self.shared_bindings {
            return Err("class elements require shared lexical bindings".into());
        }
        let mut class_compiler = self.clone_for_body(self.receiver, self.home_object, self.super_ctor);
        class_compiler.asynchronous = self.asynchronous;
        class_compiler.in_async_generator = self.in_async_generator;
        class_compiler.completion_boundary = self.completion_boundary;
        let mut code = String::from("{\n");
        let mut class_scope = locals.clone();
        if let Some(sym) = name {
            class_scope.insert(sym, false);
            class_compiler.record_with_bindings([sym]);
            writeln!(code, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
        }
        let locals = &class_scope;
        let has_super = super_ref.is_some();
        if let Some(super_expr) = super_ref {
            let s = class_compiler.expression(super_expr, locals)?;
            writeln!(code, "let super_ctor = {s};").unwrap();
            writeln!(code, "let proto_parent = runtime::validate_super_constructor(&super_ctor)?;").unwrap();
            writeln!(code, "let proto = runtime::object_create(proto_parent)?;").unwrap();
            writeln!(code, "let ctor_parent = if matches!(super_ctor, Value::Null) {{ None }} else {{ Some(super_ctor.clone()) }};").unwrap();
        } else {
            writeln!(code, "let proto = Value::object();").unwrap();
            writeln!(code, "let ctor_parent: Option<Value> = None;").unwrap();
        }

        let keys = self.compile_class_keys(&mut class_compiler, elements, locals, &mut code)?;
        self.compile_class_instance_init(&class_compiler, elements, &keys, locals, &mut code)?;
        self.compile_class_constructor(&class_compiler, constructor, has_super, locals, &mut code)?;
        if let Some(class_name) = name.map(|sym| self.text(sym)).or(inferred_name) {
            writeln!(code, "let ctor = ctor.with_function_name({class_name});").unwrap();
        }
        if let Some(sym) = name {
            writeln!(code, "v{}.initialize(ctor.clone());", sym.get()).unwrap();
        }

        self.compile_class_statics(&class_compiler, elements, &keys, locals, &mut code)?;
        self.merge_vm_usage(&class_compiler);
        code.push_str("ctor }");
        Ok(code)
    }

    fn compile_class_keys(
        &self,
        class_compiler: &mut Compiler<'a>,
        elements: &[ClassElement],
        locals: &Locals,
        code: &mut String,
    ) -> Result<Vec<String>> {
        let mut declared_private = BTreeSet::new();
        for elem in elements {
            let priv_sym = match elem {
                ClassElement::PrivateFieldDefinition(f) | ClassElement::PrivateStaticFieldDefinition(f) => Some(f.name().description()),
                ClassElement::MethodDefinition(m) => match m.name() {
                    ClassElementName::PrivateName(p) => Some(p.description()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(sym) = priv_sym && declared_private.insert(sym) {
                let id = class_compiler.next_private_id.get();
                class_compiler.next_private_id.set(id + 1);
                class_compiler.private_ids.insert(sym, id);
                writeln!(code, "let private_id{id} = runtime::new_private_name();").unwrap();
            }
        }

        // Resolve keys before running any field initializer or static block.
        let mut keys = Vec::with_capacity(elements.len());
        for (index, elem) in elements.iter().enumerate() {
            let property = match elem {
                ClassElement::FieldDefinition(f) | ClassElement::StaticFieldDefinition(f) => Some(f.name()),
                ClassElement::MethodDefinition(m) => match m.name() {
                    ClassElementName::PropertyName(name) => Some(name),
                    ClassElementName::PrivateName(_) => None,
                },
                _ => None,
            };
            let key = match property {
                Some(PropertyName::Computed(expr)) => {
                    let value = class_compiler.expression(expr, locals)?;
                    writeln!(code, "let class_key{index} = runtime::property_key({value})?;").unwrap();
                    if matches!(elem, ClassElement::StaticFieldDefinition(_))
                        || matches!(elem, ClassElement::MethodDefinition(method) if method.is_static())
                    {
                        writeln!(code, "runtime::check_static_class_key(&class_key{index})?;").unwrap();
                    }
                    format!("class_key{index}.clone()")
                }
                Some(PropertyName::Literal(name)) => {
                    format!("runtime::property_key({})?", self.text(name.sym()))
                }
                None => String::new(),
            };
            keys.push(key);
        }

        Ok(keys)
    }

    fn compile_class_instance_init(
        &self,
        class_compiler: &Compiler<'a>,
        elements: &[ClassElement],
        keys: &[String],
        locals: &Locals,
        code: &mut String,
    ) -> Result<()> {
        let mut init_body = String::new();
        let mut init_refs = ReferencedNames::default();
        for (index, elem) in elements.iter().enumerate() {
            if let ClassElement::MethodDefinition(m) = elem
                && !m.is_static()
                && let ClassElementName::PrivateName(p) = m.name()
            {
                let id = class_compiler.private_ids[&p.description()];
                let mc = class_compiler.clone_for_body("js_this.clone()", Some("home_object"), None);
                let method = mc.closure_gen(
                    m.parameters(),
                    m.body(),
                    locals,
                    matches!(m.kind(), MethodDefinitionKind::Async | MethodDefinitionKind::AsyncGenerator),
                    matches!(m.kind(), MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator),
                    FunctionKind::Method,
                    None,
                )?;
                self.merge_vm_usage(&mc);
                let function_name = self.private_method_name(p.description(), m.kind());
                writeln!(code, "let private_method{index} = {{ let home_object = proto.clone(); ({method}).with_function_name({function_name}) }};").unwrap();
                match m.kind() {
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                        let getter = m.kind() == MethodDefinitionKind::Get;
                        writeln!(init_body, "runtime::define_private_accessor(target, private_id{id}, private_method{index}.clone(), {getter})?;").unwrap();
                    }
                    _ => {
                        writeln!(init_body, "runtime::define_private_method(target, private_id{id}, private_method{index}.clone())?;").unwrap();
                    }
                }
            }
        }
        let mut field_compiler = class_compiler.clone_for_body("target.clone()", Some("home_object"), None);
        field_compiler.new_target = "Value::Undefined";
        for (elem, key) in elements.iter().zip(keys) {
            let (initializer, define, private_name) = match elem {
                ClassElement::FieldDefinition(f) => (f.initializer(), format!("runtime::define_class_field(target, {key}, "), None),
                ClassElement::PrivateFieldDefinition(f) => {
                    let id = class_compiler.private_ids[&f.name().description()];
                    (f.initializer(), format!("runtime::define_private_field(target, private_id{id}, "),
                        Some(self.private_method_name(f.name().description(), MethodDefinitionKind::Ordinary)))
                }
                _ => continue,
            };
            if let Some(init) = initializer {
                let _ = init.visit_with(&mut init_refs);
            }
            let value = field_compiler.class_field_value(initializer, private_name.as_deref().unwrap_or(key), private_name.is_some(), locals)?;
            writeln!(init_body, "{define}{value})?;").unwrap();
        }

        writeln!(code, "let __init_fields = {{").unwrap();
        for object in &self.with_scopes {
            writeln!(code, "let {object} = {object}.clone();").unwrap();
        }
        if field_compiler.uses_ferric_vm.get() {
            init_refs.bindings.extend(locals.keys().copied());
        }
        self.merge_vm_usage(&field_compiler);
        for sym in &init_refs.bindings {
            if locals.contains_key(sym) {
                writeln!(code, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
            }
        }
        writeln!(code, "let home_object = proto.clone();").unwrap();
        writeln!(code, "std::rc::Rc::new(move |target: &Value| -> JsResult<()> {{ {init_body} Ok(()) }}) }};").unwrap();
        Ok(())
    }

    fn compile_class_constructor(
        &self,
        class_compiler: &Compiler<'a>,
        constructor: Option<&boa_ast::function::FunctionExpression>,
        has_super: bool,
        locals: &Locals,
        code: &mut String,
    ) -> Result<()> {
        if let Some(ctor_expr) = constructor {
            self.compile_explicit_constructor(class_compiler, ctor_expr, has_super, locals, code)?;
        } else if has_super {
            writeln!(code, "let ctor = runtime::class_constructor(ctor_parent, proto.clone(), 0, true, move |active_ctor, _, new_target, args| {{").unwrap();
            writeln!(code, "if matches!(new_target, Value::Undefined) {{ return Err(runtime::JsError::Thrown(Value::error(\"TypeError\", \"Class constructor cannot be invoked without 'new'\"))); }}").unwrap();
            writeln!(code, "let res = runtime::get_prototype_of(active_ctor)?.construct_with_target(&new_target, args)?; __init_fields(&res)?; Ok(res) }});").unwrap();
        } else {
            writeln!(code, "let ctor = runtime::class_constructor(ctor_parent, proto.clone(), 0, false, move |_, receiver, new_target, _| {{").unwrap();
            writeln!(code, "if matches!(new_target, Value::Undefined) {{ return Err(runtime::JsError::Thrown(Value::error(\"TypeError\", \"Class constructor cannot be invoked without 'new'\"))); }}").unwrap();
            writeln!(code, "__init_fields(&receiver)?; Ok(receiver) }});").unwrap();
        }
        Ok(())
    }

    fn compile_class_statics(
        &self,
        class_compiler: &Compiler<'a>,
        elements: &[ClassElement],
        keys: &[String],
        locals: &Locals,
        code: &mut String,
    ) -> Result<()> {
        let mut static_code = String::new();
        let mut static_compiler = class_compiler.clone_for_body("ctor.clone()", Some("home_object"), None);
        static_compiler.new_target = "Value::Undefined";
        for (elem, key) in elements.iter().zip(keys) {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if !m.is_static() && matches!(m.name(), ClassElementName::PrivateName(_)) {
                        continue;
                    }
                    let target = if m.is_static() { "ctor" } else { "proto" };
                    let home_setup = if m.is_static() { "let home_object = ctor.clone();" } else { "let home_object = proto.clone();" };
                    let mc = class_compiler.clone_for_body("js_this.clone()", Some("home_object"), None);
                    let method = mc.closure_gen(
                        m.parameters(),
                        m.body(),
                        locals,
                        matches!(m.kind(), MethodDefinitionKind::Async | MethodDefinitionKind::AsyncGenerator),
                        matches!(m.kind(), MethodDefinitionKind::Generator | MethodDefinitionKind::AsyncGenerator),
                        FunctionKind::Method,
                        None,
                    )?;
                    self.merge_vm_usage(&mc);
                    let accessor = match m.kind() {
                        MethodDefinitionKind::Get => "Some(true)",
                        MethodDefinitionKind::Set => "Some(false)",
                        _ => "None",
                    };
                    match m.name() {
                        ClassElementName::PropertyName(_) => {
                            writeln!(code, "{{ {home_setup} runtime::define_class_method(&{target}, {key}, {method}, {accessor})?; }}").unwrap();
                        }
                        ClassElementName::PrivateName(p) if m.is_static() => {
                            let id = class_compiler.private_ids[&p.description()];
                            let function_name = self.private_method_name(p.description(), m.kind());
                            let method = format!("({method}).with_function_name({function_name})");
                            match m.kind() {
                                MethodDefinitionKind::Get => {
                                    writeln!(code, "{{ {home_setup} runtime::define_private_accessor(&ctor, private_id{id}, {method}, true)?; }}").unwrap();
                                }
                                MethodDefinitionKind::Set => {
                                    writeln!(code, "{{ {home_setup} runtime::define_private_accessor(&ctor, private_id{id}, {method}, false)?; }}").unwrap();
                                }
                                _ => {
                                    writeln!(code, "{{ {home_setup} runtime::define_private_method(&ctor, private_id{id}, {method})?; }}").unwrap();
                                }
                            }
                        }
                        ClassElementName::PrivateName(_) => {}
                    }
                }
                ClassElement::StaticFieldDefinition(f) => {
                    let val = static_compiler.class_field_value(f.initializer(), key, false, locals)?;
                    writeln!(static_code, "runtime::define_class_field(&ctor, {key}, {val})?;").unwrap();
                }
                ClassElement::PrivateStaticFieldDefinition(f) => {
                    let id = class_compiler.private_ids[&f.name().description()];
                    let name = self.private_method_name(f.name().description(), MethodDefinitionKind::Ordinary);
                    let val = static_compiler.class_field_value(f.initializer(), &name, true, locals)?;
                    writeln!(static_code, "runtime::define_private_field(&ctor, private_id{id}, {val})?;").unwrap();
                }
                ClassElement::StaticBlock(block) => {
                    let mut sc = static_compiler.clone_for_body("ctor.clone()", Some("home_object"), None);
                    sc.new_target = "Value::Undefined";
                    let mut scope = locals.clone();
                    writeln!(static_code, "{{").unwrap();
                    let statements = block.statements().statement_list().statements();
                    let vars = var_declared_names(block.statements());
                    sc.record_with_bindings(vars.iter().copied());
                    sc.declare_var_scope(vars, statements, &Locals::new(), &mut scope, &mut static_code)?;
                    sc.declare_shared_scope(statements, &mut scope, &mut static_code)?;
                    sc.statement_list(statements, &mut scope, false, &mut static_code)?;
                    writeln!(static_code, "}}").unwrap();
                    self.merge_vm_usage(&sc);
                }
                ClassElement::FieldDefinition(_) | ClassElement::PrivateFieldDefinition(_) => {}
            }
        }
        writeln!(code, "{{ let home_object = ctor.clone(); {static_code} }}").unwrap();
        self.merge_vm_usage(&static_compiler);
        Ok(())
    }

    fn compile_explicit_constructor(
        &self,
        class_compiler: &Compiler<'a>,
        ctor_expr: &boa_ast::function::FunctionExpression,
        has_super: bool,
        locals: &Locals,
        code: &mut String,
    ) -> Result<()> {
            let length = ctor_expr.parameters().as_ref().iter()
                .take_while(|p| !p.is_rest_param() && p.init().is_none()).count();
            let mut cc = class_compiler.clone_for_body(
                if has_super { "derived_this.get()?" } else { "js_constructor_this.clone()" },
                Some("home_object"),
                if has_super { Some("derived_this") } else { None },
            );
            cc.new_target = "js_new_target.clone()";
            let mut scope = locals.clone();
            let mut body_code = String::new();
            body_code.push_str("if matches!(new_target, Value::Undefined) { return Err(runtime::JsError::Thrown(Value::error(\"TypeError\", \"Class constructor cannot be invoked without 'new'\"))); }\n");
            if has_super {
                body_code.push_str("let derived_this = runtime::DerivedThis::new(active_ctor, new_target, __init_fields.clone());\n");
            } else {
                body_code.push_str("__init_fields(&js_constructor_this)?;\n");
            }
            cc.record_with_bindings(ctor_expr.parameters().as_ref().iter()
                .flat_map(|parameter| bound_names(parameter.variable().binding())));
            let mut ctor_refs = ReferencedNames::default();
            let _ = ctor_expr.parameters().visit_with(&mut ctor_refs);
            let _ = ctor_expr.body().visit_with(&mut ctor_refs);
            if let Some(sym) = self.interner.get("arguments")
                && ctor_refs.bindings.contains(&sym)
                && !ctor_expr.parameters().as_ref().iter().any(|parameter| bound_names(parameter.variable().binding()).contains(&sym))
                && !lexically_declared_names(ctor_expr.body()).contains(&sym)
            {
                scope.insert(sym, true);
                cc.record_with_bindings([sym]);
                writeln!(body_code, "let v{} = runtime::Binding::new(runtime::make_arguments_object(args, true));", sym.get()).unwrap();
            }
            for (index, parameter) in ctor_expr.parameters().as_ref().iter().enumerate() {
                for sym in bound_names(parameter.variable().binding()) {
                    cc.binding(&mut scope, sym, true)?;
                    writeln!(body_code, "let v{} = runtime::Binding::uninitialized();", sym.get()).unwrap();
                }
                let argument = if parameter.is_rest_param() {
                    format!("Value::array(args.get({index}..).unwrap_or_default().to_vec())")
                } else {
                    format!("args.get({index}).cloned().unwrap_or(Value::Undefined)")
                };
                writeln!(body_code, "let arg{index} = {argument};").unwrap();
            }
            for (index, parameter) in ctor_expr.parameters().as_ref().iter().enumerate() {
                let val_expr = if let Some(initializer) = parameter.init() {
                    let init_code = cc.expression(initializer, &scope)?;
                    format!("if matches!(arg{index}, Value::Undefined) {{ {init_code} }} else {{ arg{index} }}")
                } else {
                    format!("arg{index}")
                };
                cc.emit_bind(parameter.variable().binding(), &val_expr, &scope, BindMode::Initialize, &mut body_code)?;
            }
            let statements = ctor_expr.body().statement_list().statements();
            let parameters = ctor_expr.parameters().as_ref().iter()
                .flat_map(|parameter| bound_names(parameter.variable().binding()))
                .map(|sym| (sym, true))
                .collect();
            cc.declare_var_scope(var_declared_names(ctor_expr.body()), statements, &parameters, &mut scope, &mut body_code)?;
            cc.declare_shared_scope(statements, &mut scope, &mut body_code)?;
            if has_super {
                body_code.push_str("let result = (|| -> JsResult<Value> {\n");
            }
            cc.statement_list(statements, &mut scope, true, &mut body_code)?;
            body_code.push_str("Ok(Value::Undefined)");
            if has_super {
                body_code.push_str("\n})(); derived_this.finish(result?)");
            }
            if cc.uses_ferric_vm.get() {
                ctor_refs.bindings.extend(locals.keys().copied());
            }
            self.merge_vm_usage(&cc);
            let mut ctor_clones = String::new();
            for object in &self.with_scopes {
                writeln!(ctor_clones, "let {object} = {object}.clone();").unwrap();
            }
            for sym in &ctor_refs.bindings {
                if locals.contains_key(sym) {
                    writeln!(ctor_clones, "let v{} = v{}.clone();", sym.get(), sym.get()).unwrap();
                }
            }
            if has_super {
                writeln!(code, "let home_object = proto.clone();").unwrap();
                writeln!(code, "let ctor = {{ {ctor_clones} runtime::class_constructor(ctor_parent, proto.clone(), {length}, true, move |active_ctor, _, new_target, args| {{ let js_new_target = new_target.clone(); {body_code} }}) }};").unwrap();
            } else {
                writeln!(code, "let home_object = proto.clone();").unwrap();
                writeln!(code, "let ctor = {{ {ctor_clones} runtime::class_constructor(ctor_parent, proto.clone(), {length}, false, move |_, js_constructor_this, new_target, args| {{ let js_new_target = new_target.clone(); {body_code} }}) }};").unwrap();
            }
        Ok(())
    }
}
