use super::*;

pub(super) struct Body<'a> {
    pub(super) name: Option<Sym>,
    pub(super) parameters: Vec<Option<Sym>>,
    pub(super) returns_on_fallthrough: bool,
    pub(super) writes: Writes<'a>,
}

impl<'a> Body<'a> {
    pub(super) fn new(
        name: Option<Sym>,
        parameters: Vec<Option<Sym>>,
        items: &'a [StatementListItem],
    ) -> Self {
        let mut writes = Writes::default();
        for item in items {
            let _ = item.visit_with(&mut writes);
        }
        let returns_on_fallthrough = !matches!(
            items.last(),
            Some(StatementListItem::Statement(last)) if matches!(last.as_ref(), Statement::Return(_))
        );
        Self {
            name,
            parameters,
            returns_on_fallthrough,
            writes,
        }
    }
}

/// Infer over all statically named call sites in this closed script.
pub fn signatures(
    items: &[StatementListItem],
    functions: &[&FunctionDeclaration],
    intrinsics: Intrinsics,
) -> Signatures {
    let mut bodies = vec![Body::new(None, Vec::new(), items)];
    for function in functions {
        let parameters = function
            .parameters()
            .as_ref()
            .iter()
            .map(|parameter| match parameter.variable().binding() {
                Binding::Identifier(name) => Some(name.sym()),
                _ => None,
            })
            .collect();
        bodies.push(Body::new(
            Some(function.name().sym()),
            parameters,
            function.body().statements(),
        ));
    }
    let mut signatures: Signatures = bodies
        .iter()
        .filter_map(|body| {
            body.name.map(|name| {
                let parameter_reassigned = body
                    .parameters
                    .iter()
                    .map(|param| param.is_some_and(|sym| body.writes.reassigned.contains(&sym)))
                    .collect();
                (
                    name,
                    Signature {
                        parameters: vec![Fact::Pending; body.parameters.len()],
                        parameter_tuples: vec![None; body.parameters.len()],
                        param_vec_mode: vec![VecMode::None; body.parameters.len()],
                        returns: if body.returns_on_fallthrough {
                            Fact::Generic
                        } else {
                            Fact::Pending
                        },
                        return_tuple: None,
                        parameter_reassigned,
                    },
                )
            })
        })
        .collect();

    infer_return_facts(&bodies, intrinsics, &mut signatures);
    for body in &bodies {
        if let Some(name) = body.name {
            let mut sensitive = body.writes.non_numeric_value_uses.clone();
            for (target, args) in &body.writes.calls {
                let sig_target = signatures.get(target);
                for (idx, arg) in args.iter().enumerate() {
                    if let Expression::Identifier(id) = unwrap_parens(arg) {
                        let numeric_param = sig_target
                            .and_then(|s| s.parameters.get(idx))
                            .is_some_and(|f| matches!(f, Fact::Int | Fact::Number));
                        if !numeric_param {
                            sensitive.insert(id.sym());
                        }
                    }
                }
            }
            for _ in 0..8 {
                let mut changed = false;
                for &(dst, src) in &body.writes.value_alias_edges {
                    if sensitive.contains(&dst) && sensitive.insert(src) {
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let sig = signatures.get_mut(&name).unwrap();
            for (i, param_sym) in body.parameters.iter().enumerate() {
                if let Some(sym) = param_sym
                    && sig.parameters[i] == Fact::NumberOrUndefined
                    && !sensitive.contains(sym)
                {
                    sig.parameters[i] = Fact::Number;
                }
            }
        }
    }

    // Converge param_vec_mode downward from Ref/MutRef to None.
    infer_param_vec_modes(&bodies, intrinsics, &mut signatures);
    signatures
}

fn infer_return_facts(
    bodies: &[Body<'_>],
    intrinsics: Intrinsics,
    signatures: &mut Signatures,
) {
    loop {
        let previous = signatures.clone();
        for body in bodies {
            let parameters = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&previous[&name].parameters)
                    .filter_map(|(symbol, fact)| symbol.map(|symbol| (symbol, *fact)))
            });
            let param_tuples = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&previous[&name].parameter_tuples)
                    .filter_map(|(symbol, tup)| symbol.and_then(|s| tup.as_ref().map(|t| (s, t.clone()))))
            });
            let facts = Facts::for_writes_with_tuples(&body.writes, parameters, param_tuples, &previous, intrinsics);

            // If a callee widened an array parameter due to its own element writes, propagate back.
            if let Some(name) = body.name {
                let sig = signatures.get_mut(&name).unwrap();
                for (index, param_sym) in body.parameters.iter().enumerate() {
                    if let Some(sym) = param_sym {
                        let bound = facts.binding(*sym);
                        if sig.parameters[index] != Fact::Pending {
                            sig.parameters[index] = sig.parameters[index].join(bound);
                        }
                    }
                }
            }

            for (target, args) in &body.writes.calls {
                if let Some(callee) = signatures.get_mut(target) {
                    for (index, parameter) in callee.parameters.iter_mut().enumerate() {
                        *parameter = parameter.join(
                            args.get(index)
                                .map_or(Fact::Generic, |arg| facts.expression(arg)),
                        );
                    }
                    for (index, ptup) in callee.parameter_tuples.iter_mut().enumerate() {
                        if let Some(arg) = args.get(index)
                            && let Some(t) = facts.expr_tuple(arg)
                        {
                            match ptup {
                                None => *ptup = Some(t),
                                Some(prev) if prev.len() == t.len() => {
                                    for (a, b) in prev.iter_mut().zip(t) {
                                        *a = a.join(b);
                                    }
                                }
                                Some(_) => *ptup = None,
                            }
                        } else {
                            *ptup = None;
                        }
                    }
                }
            }
            if let Some(name) = body.name {
                let sig = signatures.get_mut(&name).unwrap();
                for expression in &body.writes.returns {
                    sig.returns = sig
                        .returns
                        .join(expression.map_or(Fact::Generic, |expr| facts.expression(expr)));
                }
                if !body.returns_on_fallthrough && !body.writes.returns.is_empty() {
                    let mut joined: Option<Vec<Fact>> = None;
                    let mut ok = true;
                    for expression in &body.writes.returns {
                        if let Some(expr) = expression
                            && let Some(t) = facts.expr_tuple(expr)
                        {
                            match &mut joined {
                                None => joined = Some(t),
                                Some(prev) if prev.len() == t.len() => {
                                    for (a, b) in prev.iter_mut().zip(t) {
                                        *a = a.join(b);
                                    }
                                }
                                _ => {
                                    ok = false;
                                    break;
                                }
                            }
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    sig.return_tuple = if ok { joined } else { None };
                }
            }
        }
        if *signatures == previous {
            break;
        }
    }

    // Narrow NumberOrUndefined parameters to Number when they are only used numerically.
}

fn infer_param_vec_modes(bodies: &[Body<'_>], intrinsics: Intrinsics, signatures: &mut Signatures) {
    for body in bodies {
        if let Some(name) = body.name {
            let parameters = body.parameters.iter().zip(&signatures[&name].parameters).filter_map(|(s, f)| s.map(|sym| (sym, *f)));
            let param_tuples = body.parameters.iter().zip(&signatures[&name].parameter_tuples).filter_map(|(s, t)| s.and_then(|sym| t.as_ref().map(|tup| (sym, tup.clone()))));
            let facts = Facts::for_writes_with_tuples(&body.writes, parameters, param_tuples, &signatures, intrinsics);
            let sig = signatures.get_mut(&name).unwrap();
            for (i, param_sym) in body.parameters.iter().enumerate() {
                if let Some(sym) = param_sym
                    && sig.parameters[i].is_number_array()
                    && !sig.parameter_reassigned[i]
                    && facts.can_unbox_param(*sym, &body.writes, intrinsics)
                {
                    sig.param_vec_mode[i] = if body.writes.mutated_arrays.contains(&sym) {
                        if !body.writes.non_i32_array_writes.contains(&sym)
                            && body
                                .writes
                                .array_method_calls
                                .get(&sym)
                                .is_none_or(|m| m.is_empty())
                        {
                            VecMode::I32MutRef
                        } else {
                            VecMode::MutRef
                        }
                    } else {
                        VecMode::Ref
                    };
                }
            }
        }
    }

    loop {
        let prev_modes: Vec<_> = signatures.values().map(|s| s.param_vec_mode.clone()).collect();
        for body in bodies {
            let parameters = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&signatures[&name].parameters)
                    .filter_map(|(symbol, fact)| symbol.map(|symbol| (symbol, *fact)))
            });
            let param_tuples = body.name.into_iter().flat_map(|name| {
                body.parameters
                    .iter()
                    .zip(&signatures[&name].parameter_tuples)
                    .filter_map(|(symbol, tup)| symbol.and_then(|s| tup.as_ref().map(|t| (s, t.clone()))))
            });
            let facts = Facts::for_writes_with_tuples(&body.writes, parameters, param_tuples, &signatures, intrinsics);
            let body_param_modes = body.name.map(|n| signatures[&n].param_vec_mode.clone());
            for (target, args) in &body.writes.calls {
                if let Some(callee) = signatures.get_mut(target) {
                    // Check aliasing of same Sym passed to MutRef
                    for (idx, arg) in args.iter().enumerate() {
                        if idx >= callee.param_vec_mode.len() || callee.param_vec_mode[idx] == VecMode::None {
                            continue;
                        }
                        let mode = callee.param_vec_mode[idx];
                        let is_mut = matches!(mode, VecMode::MutRef | VecMode::I32MutRef);
                        let mut downgrade_to_f64 = false;
                        let ok_arg = if let Expression::Identifier(id) = unwrap_parens(arg) {
                            let s = id.sym();
                            let is_i32_arg = facts.is_unboxed_i32_vec(s)
                                || body.parameters.iter().position(|p| *p == Some(s)).is_some_and(|pi| {
                                    body_param_modes.as_ref().unwrap()[pi] == VecMode::I32MutRef
                                });
                            let is_vec = facts.is_unboxed_vec(s)
                                || body.parameters.iter().position(|p| *p == Some(s)).is_some_and(|pi| {
                                    let pm = body_param_modes.as_ref().unwrap()[pi];
                                    pm == VecMode::MutRef
                                        || pm == VecMode::I32MutRef
                                        || (pm == VecMode::Ref && mode == VecMode::Ref)
                                });
                            let aliased = args.iter().enumerate().any(|(j, other)| {
                                j != idx
                                    && matches!(unwrap_parens(other), Expression::Identifier(oid) if oid.sym() == s)
                                    && (is_mut
                                        || matches!(
                                            callee.param_vec_mode.get(j),
                                            Some(VecMode::MutRef | VecMode::I32MutRef)
                                        ))
                            });
                            if mode == VecMode::I32MutRef && !is_i32_arg {
                                downgrade_to_f64 = true;
                            }
                            is_vec && !aliased
                        } else {
                            false
                        };
                        if !ok_arg {
                            callee.param_vec_mode[idx] = VecMode::None;
                        } else if downgrade_to_f64 {
                            callee.param_vec_mode[idx] = VecMode::MutRef;
                        }
                    }
                }
            }
        }
        let cur_modes: Vec<_> = signatures.values().map(|s| s.param_vec_mode.clone()).collect();
        if cur_modes == prev_modes {
            break;
        }
    }
}
