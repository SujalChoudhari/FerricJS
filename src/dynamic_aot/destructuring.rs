use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn emit_bind(&self, binding: &Binding, val_expr: &str, locals: &Locals, mode: BindMode, out: &mut String) -> Result<()> {
        match binding {
            Binding::Identifier(ident) => self.emit_bind_identifier(ident.sym(), val_expr, locals, mode, out),
            Binding::Pattern(pattern) => self.emit_bind_pattern(pattern, val_expr, locals, mode, out),
        }
    }

    pub(super) fn emit_bind_pattern(
        &self,
        pattern: &Pattern,
        val_expr: &str,
        locals: &Locals,
        mode: BindMode,
        out: &mut String,
    ) -> Result<()> {
        match pattern {
            Pattern::Object(obj_pat) => self.emit_bind_object_pattern(obj_pat, val_expr, locals, mode, out),
            Pattern::Array(arr_pat) => self.emit_bind_array_pattern(arr_pat, val_expr, locals, mode, out),
        }
    }

    fn emit_bind_object_pattern(
        &self,
        obj_pat: &boa_ast::pattern::ObjectPattern,
        val_expr: &str,
        locals: &Locals,
        mode: BindMode,
        out: &mut String,
    ) -> Result<()> {
                let has_rest = obj_pat.bindings().iter().any(|b| matches!(b, ObjectPatternElement::RestProperty { .. } | ObjectPatternElement::AssignmentRestPropertyAccess { .. }));
                writeln!(out, "{{\nlet obj_val = {val_expr};\nruntime::require_object_coercible(obj_val.clone())?;").unwrap();
                if has_rest {
                    out.push_str("let mut excluded_keys: Vec<Value> = Vec::new();\n");
                }
                for elem in obj_pat.bindings() {
                    match elem {
                        ObjectPatternElement::SingleName { name, ident, default_init } => {
                            let key = self.property_name_expr(name, locals)?;
                            writeln!(out, "let key_val = runtime::property_key({key})?.into_value();").unwrap();
                            if has_rest {
                                out.push_str("excluded_keys.push(key_val.clone());\n");
                            }
                            out.push_str("let mut prop_val = runtime::get(&obj_val, &key_val)?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                let def = if is_anonymous_function_def(init) {
                                    format!("({def}).with_function_name({})", self.text(ident.sym()))
                                } else {
                                    def
                                };
                                writeln!(out, "if matches!(prop_val, Value::Undefined) {{ prop_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_identifier(ident.sym(), "prop_val", locals, mode, out)?;
                        }
                        ObjectPatternElement::Pattern { name, pattern, default_init } => {
                            let key = self.property_name_expr(name, locals)?;
                            writeln!(out, "let key_val = runtime::property_key({key})?.into_value();").unwrap();
                            if has_rest {
                                out.push_str("excluded_keys.push(key_val.clone());\n");
                            }
                            out.push_str("let mut prop_val = runtime::get(&obj_val, &key_val)?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(prop_val, Value::Undefined) {{ prop_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_pattern(pattern, "prop_val", locals, mode, out)?;
                        }
                        ObjectPatternElement::RestProperty { ident } => {
                            out.push_str("let rest_obj = Value::object();\nruntime::copy_data_properties(&rest_obj, &obj_val, &excluded_keys)?;\n");
                            self.emit_bind_identifier(ident.sym(), "rest_obj", locals, mode, out)?;
                        }
                        ObjectPatternElement::AssignmentPropertyAccess { name, access, default_init } => {
                            let key = self.property_name_expr(name, locals)?;
                            writeln!(out, "let key_val = runtime::property_key({key})?.into_value();").unwrap();
                            if has_rest {
                                out.push_str("excluded_keys.push(key_val.clone());\n");
                            }
                            let assignment = self.emit_assignment_reference(access, "prop_val", locals, out)?;
                            out.push_str("let mut prop_val = runtime::get(&obj_val, &key_val)?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(prop_val, Value::Undefined) {{ prop_val = {def}; }}").unwrap();
                            }
                            writeln!(out, "{assignment}").unwrap();
                        }
                        ObjectPatternElement::AssignmentRestPropertyAccess { access } => {
                            let assignment = self.emit_assignment_reference(access, "rest_obj", locals, out)?;
                            out.push_str("let rest_obj = Value::object();\nruntime::copy_data_properties(&rest_obj, &obj_val, &excluded_keys)?;\n");
                            writeln!(out, "{assignment}").unwrap();
                        }
                    }
                }
                out.push_str("}\n");
        Ok(())
    }

    fn emit_bind_array_pattern(
        &self,
        arr_pat: &boa_ast::pattern::ArrayPattern,
        val_expr: &str,
        locals: &Locals,
        mode: BindMode,
        out: &mut String,
    ) -> Result<()> {
                writeln!(out, "{{\nlet mut iterator = runtime::get_iterator(&({val_expr}))?;\nlet mut destructuring = runtime::DestructuringIterator(&mut iterator);\nlet iter = &mut destructuring.0;").unwrap();
                let capture_return = self.asynchronous && self.completion_boundary.is_some();
                if capture_return {
                    out.push_str("let assignment = async {\n");
                }
                for elem in arr_pat.bindings() {
                    match elem {
                        ArrayPatternElement::Elision => {
                            out.push_str("iter.skip()?;\n");
                        }
                        ArrayPatternElement::SingleName { ident, default_init } => {
                            out.push_str("let mut elem_val = iter.step_value()?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                let def = if is_anonymous_function_def(init) {
                                    format!("({def}).with_function_name({})", self.text(ident.sym()))
                                } else {
                                    def
                                };
                                writeln!(out, "if matches!(elem_val, Value::Undefined) {{ elem_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_identifier(ident.sym(), "elem_val", locals, mode, out)?;
                        }
                        ArrayPatternElement::Pattern { pattern, default_init } => {
                            out.push_str("let mut elem_val = iter.step_value()?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(elem_val, Value::Undefined) {{ elem_val = {def}; }}").unwrap();
                            }
                            self.emit_bind_pattern(pattern, "elem_val", locals, mode, out)?;
                        }
                        ArrayPatternElement::PropertyAccess { access, default_init } => {
                            let assignment = self.emit_assignment_reference(access, "elem_val", locals, out)?;
                            out.push_str("let mut elem_val = iter.step_value()?;\n");
                            if let Some(init) = default_init {
                                let def = self.expression(init, locals)?;
                                writeln!(out, "if matches!(elem_val, Value::Undefined) {{ elem_val = {def}; }}").unwrap();
                            }
                            writeln!(out, "{assignment}").unwrap();
                        }
                        ArrayPatternElement::SingleNameRest { ident } => {
                            out.push_str("let rest_arr = iter.step_rest()?;\n");
                            self.emit_bind_identifier(ident.sym(), "rest_arr", locals, mode, out)?;
                        }
                        ArrayPatternElement::PatternRest { pattern } => {
                            out.push_str("let rest_arr = iter.step_rest()?;\n");
                            self.emit_bind_pattern(pattern, "rest_arr", locals, mode, out)?;
                        }
                        ArrayPatternElement::PropertyAccessRest { access } => {
                            let assignment = self.emit_assignment_reference(access, "rest_arr", locals, out)?;
                            out.push_str("let rest_arr = iter.step_rest()?;\n");
                            writeln!(out, "{assignment}").unwrap();
                        }
                    }
                }
                if capture_return {
                    out.push_str("Ok::<_, runtime::JsError>(runtime::Completion::Normal)\n}.await?;\n");
                    out.push_str("iter.close()?;\nif let runtime::Completion::Return(value) = assignment { return Ok(runtime::Completion::Return(value)); }\n}\n");
                } else {
                    out.push_str("iter.close()?;\n}\n");
                }
        Ok(())
    }
}
