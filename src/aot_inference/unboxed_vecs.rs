use super::*;

impl Facts {
    pub(super) fn can_unbox_methods(&self, sym: Sym, writes: &Writes<'_>) -> bool {
        writes.array_method_calls.get(&sym).is_none_or(|methods| {
            methods
                .iter()
                .all(|m| Some(*m) == self.intrinsics.push || Some(*m) == self.intrinsics.pop)
        })
    }

    pub(super) fn has_undef_element_check(&self, sym: Sym, writes: &Writes<'_>) -> bool {
        writes.element_eq_idents.get(&sym).is_some_and(|idents| {
            idents
                .iter()
                .any(|id| Some(*id) == self.intrinsics.undefined)
        })
    }

    pub(super) fn can_unbox_param(&self, sym: Sym, writes: &Writes<'_>, _intrinsics: Intrinsics) -> bool {
        if !self.binding(sym).is_number_array()
            || writes.reassigned.contains(&sym)
            || writes.escaped_arrays.contains(&sym)
            || writes.matrix_writes.contains_key(&sym)
            || !self.can_unbox_methods(sym, writes)
        {
            return false;
        }
        let allow_undef = !self.has_undef_element_check(sym, writes);
        writes.element_writes.get(&sym).is_none_or(|list| {
            list.iter().all(|e| {
                let f = self.expression(e);
                f.is_number() || (allow_undef && f == Fact::NumberOrUndefined)
            })
        })
    }

    pub(super) fn compute_unboxed_vecs(&mut self, writes: &Writes<'_>, signatures: &Signatures) {
        let keys: Vec<Sym> = writes.bindings.keys().copied().collect();
        for sym in keys {
            if !self.binding(sym).is_number_array()
                || writes.reassigned.contains(&sym)
                || writes.escaped_arrays.contains(&sym)
                || writes.matrix_writes.contains_key(&sym)
                || !self.can_unbox_methods(sym, writes)
            {
                continue;
            }
            let Some(inits) = writes.bindings.get(&sym) else {
                continue;
            };
            let ok_inits = inits.iter().all(|opt| {
                let Some(expr) = opt else { return false; };
                let u = unwrap_parens(expr);
                match u {
                    Expression::ArrayLiteral(arr) => arr.as_ref().iter().all(|el| {
                        el.as_ref().is_some_and(|e| self.expression(e).is_number())
                    }),
                    Expression::Call(call) => {
                        if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) = call.function()
                            && let PropertyAccessField::Const(method) = prop.field()
                            && Some(method.sym()) == self.intrinsics.fill
                            && let [arg] = call.args()
                            && self.expression(arg).is_number()
                        {
                            matches!(
                                unwrap_parens(prop.target()),
                                Expression::New(_) | Expression::Call(_)
                            )
                        } else {
                            false
                        }
                    }
                    _ => false,
                }
            });
            if !ok_inits {
                continue;
            }
            let allow_undef = !self.has_undef_element_check(sym, writes);
            let ok_writes = writes.element_writes.get(&sym).is_none_or(|list| {
                list.iter().all(|e| {
                    let f = self.expression(e);
                    f.is_number() || (allow_undef && f == Fact::NumberOrUndefined)
                })
            });
            if !ok_writes {
                continue;
            }
            // Must not be passed to any callee parameter with VecMode::None, nor aliased with MutRef
            let mut ok_calls = true;
            for (target, args) in &writes.calls {
                let Some(sig) = signatures.get(target) else {
                    if args.iter().any(|a| matches!(unwrap_parens(a), Expression::Identifier(id) if id.sym() == sym)) {
                        ok_calls = false;
                        break;
                    }
                    continue;
                };
                for (idx, arg) in args.iter().enumerate() {
                    if let Expression::Identifier(id) = unwrap_parens(arg)
                        && id.sym() == sym
                    {
                        let mode = sig.param_vec_mode.get(idx).copied().unwrap_or(VecMode::None);
                        if mode == VecMode::None {
                            ok_calls = false;
                            break;
                        }
                        let aliased = args.iter().enumerate().any(|(j, other)| {
                            j != idx
                                && matches!(unwrap_parens(other), Expression::Identifier(oid) if oid.sym() == sym)
                                && (mode == VecMode::MutRef
                                    || sig.param_vec_mode.get(j) == Some(&VecMode::MutRef))
                        });
                        if aliased {
                            ok_calls = false;
                            break;
                        }
                    }
                }
                if !ok_calls {
                    break;
                }
            }
            if ok_calls {
                self.unboxed_vecs.insert(sym);
                let ok_i32_inits = inits.iter().all(|opt| {
                    let Some(expr) = opt else { return false; };
                    match unwrap_parens(expr) {
                        Expression::ArrayLiteral(arr) => arr
                            .as_ref()
                            .iter()
                            .all(|el| el.as_ref().is_some_and(is_i32_expr_ast)),
                        Expression::Call(call) => {
                            if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                                call.function()
                                && let PropertyAccessField::Const(method) = prop.field()
                                && Some(method.sym()) == self.intrinsics.fill
                                && let [arg] = call.args()
                            {
                                is_i32_expr_ast(arg)
                            } else {
                                false
                            }
                        }
                        _ => false,
                    }
                });
                let ok_i32_calls = writes.calls.iter().all(|(target, args)| {
                    let Some(sig) = signatures.get(target) else {
                        return true;
                    };
                    args.iter().enumerate().all(|(idx, arg)| {
                        if matches!(unwrap_parens(arg), Expression::Identifier(id) if id.sym() == sym)
                        {
                            sig.param_vec_mode.get(idx).copied() == Some(VecMode::I32MutRef)
                        } else {
                            true
                        }
                    })
                });
                let in_cond_alias = writes
                    .cond_array_aliases
                    .values()
                    .any(|&(a, b)| a == sym || b == sym);
                let ok_u8_inits = inits.iter().all(|opt| {
                    let Some(expr) = opt else { return false };
                    match unwrap_parens(expr) {
                        Expression::ArrayLiteral(arr) => arr
                            .as_ref()
                            .iter()
                            .all(|el| el.as_ref().is_some_and(|e| self.is_u8_expr(e))),
                        Expression::Call(call) => {
                            if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                                call.function()
                                && let PropertyAccessField::Const(method) = prop.field()
                                && Some(method.sym()) == self.intrinsics.fill
                                && let [arg] = call.args()
                            {
                                self.is_u8_expr(arg)
                            } else {
                                false
                            }
                        }
                        _ => false,
                    }
                });
                let no_calls_with_sym = !writes.calls.iter().any(|(_, args)| {
                    args.iter().any(|a| {
                        matches!(unwrap_parens(a), Expression::Identifier(id) if id.sym() == sym)
                    })
                });
                let no_methods = writes
                    .array_method_calls
                    .get(&sym)
                    .is_none_or(|m| m.is_empty());
                if ok_u8_inits
                    && no_methods
                    && no_calls_with_sym
                    && writes
                        .element_writes
                        .get(&sym)
                        .is_none_or(|list| list.iter().all(|e| self.is_u8_expr(e)))
                {
                    self.unboxed_u8_vecs.insert(sym);
                } else if !in_cond_alias
                    && ok_i32_inits
                    && !writes.non_i32_array_writes.contains(&sym)
                    && no_methods
                    && ok_i32_calls
                {
                    self.unboxed_i32_vecs.insert(sym);
                } else if !in_cond_alias
                    && ok_i32_inits
                    && !writes.non_i64_array_writes.contains(&sym)
                    && no_methods
                    && no_calls_with_sym
                    && writes.element_writes.get(&sym).is_none_or(|list| {
                        list.iter()
                            .all(|e| is_mod_bounded_i64_write(e, sym, writes))
                    })
                {
                    self.unboxed_i64_vecs.insert(sym);
                    if let Some(m) =
                        compute_i64_vec_mod_bound(sym, inits, writes, self.intrinsics.fill)
                    {
                        self.i64_vec_mod_bounds.insert(sym, m);
                    }
                }
            }
        }
        // Validate conditional array aliases (e.g. double-buffering: cur = c ? a : b; nxt = c ? b : a)
        let mut invalidated = Vec::new();
        for (&x, &(a, b)) in &writes.cond_array_aliases {
            let valid_x = self.binding(x).is_number_array()
                && !writes.reassigned.contains(&x)
                && !writes.escaped_arrays.contains(&x)
                && !writes.matrix_writes.contains_key(&x)
                && self.can_unbox_methods(x, writes)
                && {
                    let allow_undef = !self.has_undef_element_check(x, writes);
                    writes.element_writes.get(&x).is_none_or(|list| {
                        list.iter().all(|e| {
                            let f = self.expression(e);
                            f.is_number() || (allow_undef && f == Fact::NumberOrUndefined)
                        })
                    })
                }
                && self.unboxed_vecs.contains(&a)
                && self.unboxed_vecs.contains(&b);
            if !valid_x {
                invalidated.push(a);
                invalidated.push(b);
                continue;
            }
            if !writes.mutated_arrays.contains(&x) {
                self.cond_ref_aliases.insert(x);
            } else {
                let has_swapped_ro = writes.cond_array_aliases.iter().any(|(&y, &(ya, yb))| {
                    y != x
                        && ya == b
                        && yb == a
                        && !writes.mutated_arrays.contains(&y)
                        && !writes.reassigned.contains(&y)
                        && !writes.escaped_arrays.contains(&y)
                });
                if has_swapped_ro {
                    if self.unboxed_u8_vecs.contains(&a) && self.unboxed_u8_vecs.contains(&b) {
                        let ok_u8 = writes
                            .element_writes
                            .get(&x)
                            .is_none_or(|list| list.iter().all(|e| self.is_u8_expr(e)));
                        if !ok_u8 {
                            self.unboxed_u8_vecs.remove(&a);
                            self.unboxed_u8_vecs.remove(&b);
                        }
                    } else {
                        self.unboxed_u8_vecs.remove(&a);
                        self.unboxed_u8_vecs.remove(&b);
                    }
                    self.cond_mut_aliases.insert(x);
                } else {
                    invalidated.push(a);
                    invalidated.push(b);
                }
            }
        }
        for sym in invalidated {
            self.unboxed_vecs.remove(&sym);
            self.unboxed_u8_vecs.remove(&sym);
        }
        self.cond_ref_aliases.retain(|x| {
            let (a, b) = writes.cond_array_aliases[x];
            self.unboxed_vecs.contains(&a) && self.unboxed_vecs.contains(&b)
        });
        self.cond_mut_aliases.retain(|x| {
            let (a, b) = writes.cond_array_aliases[x];
            self.unboxed_vecs.contains(&a) && self.unboxed_vecs.contains(&b)
        });
    }

}
