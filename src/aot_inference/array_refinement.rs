use super::*;

impl Facts {
    pub(super) fn refine_array_fact(
        &self,
        sym: Sym,
        base: Fact,
        writes: &Writes<'_>,
        signatures: &Signatures,
    ) -> Fact {
        if !base.is_array() {
            return base;
        }
        if writes.aliased_bindings.contains(&sym) {
            return Fact::Array;
        }
        // Check if passed to any callee parameter that widened or is not yet proven NumberArray/NumberMatrix.
        for (target, args) in &writes.calls {
            if let Some(sig) = signatures.get(target) {
                for (idx, arg) in args.iter().enumerate() {
                    if let Expression::Identifier(id) = unwrap_parens(arg)
                        && id.sym() == sym
                        && let Some(param_fact) = sig.parameters.get(idx)
                        && matches!(param_fact, Fact::Array | Fact::Mixed | Fact::Generic)
                    {
                        return Fact::Array;
                    }
                }
            }
        }
        if matches!(base, Fact::U8Array | Fact::NumberArray | Fact::NumberMatrix) {
            return base;
        }
        let Some(inits) = writes.bindings.get(&sym) else {
            return base;
        };

        let elem_writes = writes.element_writes.get(&sym);
        let mat_writes = writes.matrix_writes.get(&sym);

        let all_init_empty_or_u8 = inits.iter().all(|opt_expr| match opt_expr {
            Some(expr) => match unwrap_parens(expr) {
                Expression::ArrayLiteral(arr) => arr
                    .as_ref()
                    .iter()
                    .all(|el| el.as_ref().is_some_and(|e| self.is_u8_expr(e))),
                Expression::Identifier(other) => self.binding(other.sym()) == Fact::U8Array,
                Expression::Call(call)
                    if let Expression::PropertyAccess(PropertyAccess::Simple(prop)) =
                        call.function()
                        && let PropertyAccessField::Const(method) = prop.field()
                        && Some(method.sym()) == self.intrinsics.fill
                        && let [arg] = call.args()
                        && self.is_u8_expr(arg) =>
                {
                    true
                }
                _ => self.expression(expr) == Fact::U8Array,
            },
            None => false,
        });
        let all_elem_u8 = elem_writes.is_none_or(|list| list.iter().all(|e| self.is_u8_expr(e)));
        let no_non_u8_callee = !writes.calls.iter().any(|(target, args)| {
            signatures.get(target).is_some_and(|sig| {
                args.iter().enumerate().any(|(idx, arg)| {
                    matches!(unwrap_parens(arg), Expression::Identifier(id) if id.sym() == sym)
                        && sig
                            .parameters
                            .get(idx)
                            .is_some_and(|pf| *pf != Fact::Pending && *pf != Fact::U8Array)
                })
            })
        });
        self.promote_refined_array_fact(base, inits, elem_writes, mat_writes, all_init_empty_or_u8, all_elem_u8, no_non_u8_callee)
    }

    #[allow(clippy::too_many_arguments)]
    fn promote_refined_array_fact(
        &self,
        base: Fact,
        inits: &[Option<&Expression>],
        elem_writes: Option<&Vec<&Expression>>,
        mat_writes: Option<&Vec<&Expression>>,
        all_init_empty_or_u8: bool,
        all_elem_u8: bool,
        no_non_u8_callee: bool,
    ) -> Fact {
        if all_init_empty_or_u8 && all_elem_u8 && mat_writes.is_none() && no_non_u8_callee {
            return Fact::U8Array;
        }

        let all_init_empty_or_num = inits
            .iter()
            .all(|opt_expr| match opt_expr {
                Some(expr) => match unwrap_parens(expr) {
                    Expression::ArrayLiteral(arr) => arr.as_ref().iter().all(|el| {
                        el.as_ref()
                            .is_some_and(|e| self.expression(e).is_numeric_or_undef())
                    }),
                    Expression::Identifier(other) => {
                        self.binding(other.sym()).is_number_array()
                    }
                    _ => self.expression(expr).is_number_array(),
                },
                None => false,
            });

        let all_elem_num = elem_writes.is_none_or(|list| {
            list.iter()
                .all(|e| self.expression(e).is_numeric_or_undef())
        });
        if all_init_empty_or_num && all_elem_num && mat_writes.is_none() {
            return Fact::NumberArray;
        }

        let all_init_empty_or_mat = inits
            .iter()
            .all(|opt_expr| match opt_expr {
                Some(expr) => match unwrap_parens(expr) {
                    Expression::ArrayLiteral(arr) => arr.as_ref().iter().all(|el| {
                        el.as_ref().is_some_and(|e| {
                            matches!(
                                self.expression(e),
                                Fact::NumberArray | Fact::NumberMatrix
                            ) || matches!(unwrap_parens(e), Expression::ArrayLiteral(inner) if inner.as_ref().is_empty())
                        })
                    }),
                    Expression::Identifier(other) => {
                        self.binding(other.sym()) == Fact::NumberMatrix
                    }
                    _ => false,
                },
                None => false,
            });
        let all_elem_num_arr = elem_writes.is_none_or(|list| {
            list.iter().all(|e| {
                self.expression(e).is_number_array()
                    || matches!(unwrap_parens(e), Expression::ArrayLiteral(inner) if inner.as_ref().is_empty())
            })
        });
        let all_mat_num = mat_writes.is_none_or(|list| {
            list.iter()
                .all(|e| self.expression(e).is_numeric_or_undef())
        });
        if all_init_empty_or_mat && all_elem_num_arr && all_mat_num {
            return Fact::NumberMatrix;
        }

        base
    }


    pub(super) fn for_writes_with_tuples(
        writes: &Writes<'_>,
        parameters: impl Iterator<Item = (Sym, Fact)>,
        param_tuples: impl Iterator<Item = (Sym, Vec<Fact>)>,
        signatures: &Signatures,
        intrinsics: Intrinsics,
    ) -> Self {
        let mut facts = Self {
            intrinsics,
            bindings: writes
                .bindings
                .keys()
                .map(|name| (*name, Fact::Pending))
                .collect(),
            tuples: param_tuples.collect(),
            unboxed_vecs: BTreeSet::new(),
            unboxed_u8_vecs: BTreeSet::new(),
            unboxed_i32_vecs: BTreeSet::new(),
            unboxed_i64_vecs: BTreeSet::new(),
            i64_vec_mod_bounds: BTreeMap::new(),
            cond_ref_aliases: BTreeSet::new(),
            cond_mut_aliases: BTreeSet::new(),
            returns: signatures
                .iter()
                .map(|(name, signature)| (*name, signature.returns))
                .collect(),
            return_tuples: signatures
                .iter()
                .filter_map(|(name, sig)| sig.return_tuple.as_ref().map(|t| (*name, t.clone())))
                .collect(),
        };
        let mut param_set = BTreeSet::new();
        for (parameter, fact) in parameters {
            param_set.insert(parameter);
            facts.bindings.insert(parameter, fact);
        }

        // A fact widens from Pending through a known type or Mixed to Generic. This
        // worklist-free iteration is deterministic and bounded by lattice height.
        for _ in 0..16 {
            if !facts.propagate_inference_pass(&writes, signatures) {
                break;
            }
        }
        facts.compute_unboxed_vecs(&writes, signatures);
        let keys: Vec<Sym> = facts.bindings.keys().copied().collect();
        for sym in keys {
            if !param_set.contains(&sym)
                && facts.binding(sym) == Fact::NumberOrUndefined
                && !writes.undef_sensitive.contains(&sym)
                && writes.bindings.get(&sym).is_some_and(|list| {
                    list.iter().all(|opt| {
                        opt.is_some_and(|e| facts.expression(e).is_numeric_or_undef())
                    })
                })
            {
                facts.bindings.insert(sym, Fact::Number);
            }
        }
        facts
    }

    fn propagate_inference_pass(
        &mut self,
        writes: &Writes<'_>,
        signatures: &Signatures,
    ) -> bool {
        let mut changed = false;
        let keys: Vec<Sym> = self.bindings.keys().copied().collect();
        for name in keys {
            let old = self.binding(name);
            let mut next = old;
            if let Some(assignments) = writes.bindings.get(&name) {
                next = assignments.iter().fold(next, |result, expression| {
                    result.join(expression.map_or(Fact::Generic, |expr| self.expression(expr)))
                });
                if !writes.reassigned.contains(&name)
                    && !writes.aliased_bindings.contains(&name)
                    && let [Some(init)] = assignments.as_slice()
                    && let Some(tup) = self.expr_tuple(init)
                {
                    if self.tuples.get(&name) != Some(&tup) {
                        self.tuples.insert(name, tup);
                        changed = true;
                    }
                }
            }
            if let Some(adds) = writes.add_writes.get(&name) {
                for rhs in adds {
                    let rf = self.expression(rhs);
                    if next == Fact::String || rf == Fact::String {
                        next = next.join(Fact::String);
                    } else if rf == Fact::Pending {
                        next = next.join(Fact::Pending);
                    } else if next == Fact::Int && rf == Fact::Int {
                        next = Fact::Int;
                    } else if rf.is_numeric_or_undef()
                        && (next.is_numeric_or_undef() || next == Fact::Pending)
                    {
                        next = next.join(Fact::Number);
                    } else {
                        next = next.join(Fact::Generic);
                    }
                }
            }
            if writes.int_writes.contains(&name) {
                next = next.join(Fact::Int);
            }
            if writes.numeric_writes.contains(&name) {
                next = next.join(Fact::Number);
            }
            next = self.refine_array_fact(name, next, writes, signatures);
            if next != old {
                self.bindings.insert(name, next);
                changed = true;
            }
        }
        changed
    }
}
