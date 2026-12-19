use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn template_literal_expression(&self, tmpl: &boa_ast::expression::literal::TemplateLiteral, locals: &Locals) -> Result<String> {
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

    pub(super) fn tagged_template_expression(&self, tagged: &boa_ast::expression::TaggedTemplate, locals: &Locals) -> Result<String> {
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

    pub(super) fn import_call_expression(&self, call: &boa_ast::expression::ImportCall, locals: &Locals) -> Result<String> {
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

    pub(super) fn array_literal_expression(&self, array: &boa_ast::expression::literal::ArrayLiteral, locals: &Locals) -> Result<String> {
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

    pub(super) fn object_literal_expression(&self, expr: &Expression, object: &boa_ast::expression::literal::ObjectLiteral, locals: &Locals) -> Result<String> {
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

    pub(super) fn property_access_expression(&self, expr: &Expression, property: &PropertyAccess, locals: &Locals) -> Result<String> {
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
        if let Some(specialized) = self.specialized_property_access(property, locals)? {
            return Ok(specialized);
        }
        let (target, key) = self
            .property_ref(property, locals)
            .map_err(|reason| at(expr, &reason))?;
        format!("runtime::get({target}, {key})?")
        })
    }

    fn specialized_property_access(
        &self,
        property: &PropertyAccess,
        locals: &Locals,
    ) -> Result<Option<String>> {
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
                return Ok(Some(match mode {
                    VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                        "runtime::vec_elem_get_int({ref_code}, {idx}).map_or(Value::Undefined, |x| Value::Number(f64::from(x)))"
                    ),
                    VecMode::I64MutRef => format!(
                        "runtime::vec_i64_get_int({ref_code}, {idx}).map_or(Value::Undefined, |x| Value::Number(x as f64))"
                    ),
                    _ => format!(
                        "runtime::vec_get_int({ref_code}, {idx}).map_or(Value::Undefined, Value::Number)"
                    ),
                }));
            }
            let receiver = self.array_ref_expression(prop.target(), locals)?;
            return Ok(Some(format!("({receiver}).get_numeric_int({idx})?")));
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
                return Ok(Some(match mode {
                    VecMode::U8Ref | VecMode::U8MutRef | VecMode::I32MutRef => format!(
                        "runtime::vec_elem_get({ref_code}, {index}).map_or(Value::Undefined, |x| Value::Number(f64::from(x)))"
                    ),
                    VecMode::I64MutRef => format!(
                        "runtime::vec_i64_get({ref_code}, {index}).map_or(Value::Undefined, |x| Value::Number(x as f64))"
                    ),
                    _ => format!(
                        "runtime::vec_get({ref_code}, {index}).map_or(Value::Undefined, Value::Number)"
                    ),
                }));
            }
            return Ok(Some(format!("({receiver}).get_numeric({index})?")));
        }
        if let PropertyAccess::Simple(property) = property
            && self.facts.expression(property.target()).is_array()
            && matches!(property.field(), PropertyAccessField::Const(name) if self.name(name.sym()) == Some("length"))
        {
            if let Some((sym, _)) = self.vec_mode(property.target()) {
                return Ok(Some(format!("Value::Number(v{}.len() as f64)", sym.get())));
            }
            let receiver = self.array_ref_expression(property.target(), locals)?;
            return Ok(Some(format!("Value::Number(({receiver}).len())")));
        }
        Ok(None)
    }
}
