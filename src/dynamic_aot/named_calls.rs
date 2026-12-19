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
