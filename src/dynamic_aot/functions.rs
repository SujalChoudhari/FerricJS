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
        let signature = self.signatures.get(&symbol).cloned();
        let parameter_facts = parameters
            .iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    *name,
                    signature.as_ref().map_or(Fact::Generic, |signature| signature.parameters[index]),
                )
            })
            .collect::<Vec<_>>();
        self.returns_int = signature.as_ref().is_some_and(|signature| signature.returns == Fact::Int);
        self.returns_number = signature.as_ref().is_some_and(|signature| signature.returns == Fact::Number);
        self.returns_number_opt =
            signature.as_ref().is_some_and(|signature| signature.returns == Fact::NumberOrUndefined);
        self.returns_boolean =
            signature.as_ref().is_some_and(|signature| signature.returns == Fact::Boolean);
        self.facts = if self.specialize {
            let param_tuples = parameters.iter().enumerate().filter_map(|(index, name)| {
                signature.as_ref()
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
            .map(|(index, (sym, fact))| self.format_function_param(index, *sym, *fact, signature.as_ref(), &mut setup))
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


    fn format_function_param(
        &mut self,
        index: usize,
        sym: Sym,
        fact: Fact,
        signature: Option<&aot_inference::Signature>,
        setup: &mut String,
    ) -> String {
                let name = sym.get();
                if self.shared_bindings {
                    writeln!(setup, "let v{name} = runtime::Binding::new(p{name});").unwrap();
                    return format!("p{name}: Value");
                }
                let vec_mode = signature
                    .and_then(|s| s.param_vec_mode.get(index).copied())
                    .unwrap_or(VecMode::None);
                if vec_mode == VecMode::Ref {
                    self.unboxed_vec_params.insert(sym, VecMode::Ref);
                    return format!("v{name}: &[f64]");
                }
                if vec_mode == VecMode::MutRef {
                    self.unboxed_vec_params.insert(sym, VecMode::MutRef);
                    return format!("v{name}: &mut Vec<f64>");
                }
                if vec_mode == VecMode::U8Ref {
                    self.unboxed_vec_params.insert(sym, VecMode::U8Ref);
                    return format!("v{name}: &[u8]");
                }
                if vec_mode == VecMode::U8MutRef {
                    self.unboxed_vec_params.insert(sym, VecMode::U8MutRef);
                    return format!("v{name}: &mut Vec<u8>");
                }
                if vec_mode == VecMode::I32MutRef {
                    self.unboxed_vec_params.insert(sym, VecMode::I32MutRef);
                    return format!("v{name}: &mut Vec<i32>");
                }
                let reassigned = signature
                    .and_then(|s| s.parameter_reassigned.get(index).copied())
                    .unwrap_or(true);
                if fact.is_array() && self.facts.binding(sym).is_array() && !reassigned {
                    self.borrowed_arrays.insert(sym);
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
                if self.facts.binding(sym) == fact
                    || (fact.is_array() && self.facts.binding(sym).is_array())
                {
                    format!("mut v{name}: {representation}")
                } else {
                    if fact == Fact::Int {
                        writeln!(setup, "let mut v{name} = Value::Number(p{name} as f64);").unwrap();
                    } else if fact == Fact::NumberOrUndefined {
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
    }

}
