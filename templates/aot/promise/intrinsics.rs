use super::*;
use crate::runtime::*;

fn js(s: &str) -> JsText {
    JsText::Owned(Rc::new(s.encode_utf16().collect()))
}

pub fn make_promise_intrinsics() -> (crate::runtime::ObjectHandle, Value) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    let mut proto = crate::runtime::ObjectStorage {
        prototype: Some(crate::runtime::object_prototype()),
        ..crate::runtime::ObjectStorage::default()
    };
    proto.insert_hidden(js("then"), Value::compiled_function(false, |r, _, args| {
        let Value::Promise(p) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.prototype.then requires a Promise")));
        };
        p.then(args.first().cloned().unwrap_or(Value::Undefined), args.get(1).cloned().unwrap_or(Value::Undefined))
    }).with_builtin_signature("then", 2));
    proto.insert_hidden(js("catch"), Value::compiled_function(false, |r, _, args| {
        let on_rej = args.first().cloned().unwrap_or(Value::Undefined);
        let then_fn = get(&r, &Value::static_text(THEN))?;
        then_fn.call_with_receiver(r, &[Value::Undefined, on_rej])
    }).with_builtin_signature("catch", 1));
    proto.insert_hidden(js("finally"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.prototype.finally requires an object")));
        }
        let on_fin = args.first().cloned().unwrap_or(Value::Undefined);
        let ctor = species_constructor(&r, promise_function())?;
        let (then_fn, catch_fn) = if !on_fin.is_callable() {
            (on_fin.clone(), on_fin)
        } else {
            let f1 = on_fin.clone();
            let c1 = ctor.clone();
            let tf = Value::compiled_function(false, move |_, _, a| {
                let val = a.first().cloned().unwrap_or(Value::Undefined);
                let res = f1.clone().call(&[])?;
                let p = promise_resolve_with_ctor(&c1, res)?;
                let ret = Value::compiled_function(false, move |_, _, _| Ok(val.clone()));
                let then_m = get(&p, &Value::static_text(THEN))?;
                then_m.call_with_receiver(p, &[ret])
            });
            let f2 = on_fin;
            let c2 = ctor;
            let cf = Value::compiled_function(false, move |_, _, a| {
                let err = a.first().cloned().unwrap_or(Value::Undefined);
                let res = f2.clone().call(&[])?;
                let p = promise_resolve_with_ctor(&c2, res)?;
                let ret = Value::compiled_function(false, move |_, _, _| Err(JsError::Thrown(err.clone())));
                let then_m = get(&p, &Value::static_text(THEN))?;
                then_m.call_with_receiver(p, &[ret])
            });
            (tf, cf)
        };
        let then_m = get(&r, &Value::static_text(THEN))?;
        then_m.call_with_receiver(r, &[then_fn, catch_fn])
    }).with_builtin_signature("finally", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(
        crate::runtime::SYM_TO_STRING_TAG,
        Value::text_vec("Promise".encode_utf16().collect()),
        crate::runtime::PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    build_promise_ctor(proto)
}

fn build_promise_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));

    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        construct(new_target, args.first().cloned().unwrap_or(Value::Undefined))
    }).with_builtin_signature("Promise", 1);

    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(
            JsText::Static(crate::runtime::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            crate::runtime::PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            crate::runtime::SYM_SPECIES,
            crate::runtime::Accessor {
                getter: Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            crate::runtime::PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        install_promise_resolve_reject(&mut props);
        install_promise_all_keyed(&mut props);
        install_promise_all_settled_keyed(&mut props);
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn set_promise_fn(
    props: &mut ObjectStorage,
    name: &'static str,
    len: u8,
    f_body: fn(Value, &[Value]) -> JsResult<Value>,
) {
    props.insert_hidden(
        js(name),
        Value::compiled_function(false, move |r, _, args| f_body(r, args))
            .with_builtin_signature(name, len),
    );
}

fn install_promise_resolve_reject(props: &mut ObjectStorage) {
    set_promise_fn(props, "resolve", 1, |r, args| {
        if !r.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.resolve called on non-object")));
        }
        promise_resolve_with_ctor(&r, args.first().cloned().unwrap_or(Value::Undefined))
    });
    set_promise_fn(props, "reject", 1, |r, args| {
        if !r.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.reject called on non-object")));
        }
        let (p, _, rej) = new_promise_capability(&r)?;
        let _ = rej.call(&[args.first().cloned().unwrap_or(Value::Undefined)])?;
        Ok(p)
    });
    set_promise_fn(props, "withResolvers", 0, |r, _| {
        let (p, res, rej) = new_promise_capability(&r)?;
        let obj = Value::object();
        let mk = |s: &str| crate::runtime::OwnedPropKey::Text(JsText::Owned(Rc::new(s.encode_utf16().collect())));
        crate::runtime::define_literal_property(&obj, mk("promise"), p, true)?;
        crate::runtime::define_literal_property(&obj, mk("resolve"), res, true)?;
        crate::runtime::define_literal_property(&obj, mk("reject"), rej, true)?;
        Ok(obj)
    });
    set_promise_fn(props, "try", 1, |r, args| {
        let (p, res, rej) = new_promise_capability(&r)?;
        let cb = args.first().cloned().unwrap_or(Value::Undefined);
        let rest = args.get(1..).unwrap_or(&[]);
        match cb.call(rest) {
            Ok(v) => { let _ = res.call(&[v])?; }
            Err(JsError::Thrown(v)) => { let _ = rej.call(&[v])?; }
            Err(e) => { let _ = rej.call(&[Value::error("Error", e.to_string())])?; }
        }
        Ok(p)
    });
    set_promise_fn(props, "all", 1, |receiver, args| {
        combine(Combinator::All, receiver, args.first().cloned().unwrap_or(Value::Undefined))
    });
    set_promise_fn(props, "race", 1, |receiver, args| {
        combine(Combinator::Race, receiver, args.first().cloned().unwrap_or(Value::Undefined))
    });
    set_promise_fn(props, "allSettled", 1, |receiver, args| {
        combine(Combinator::AllSettled, receiver, args.first().cloned().unwrap_or(Value::Undefined))
    });
    set_promise_fn(props, "any", 1, |receiver, args| {
        combine(Combinator::Any, receiver, args.first().cloned().unwrap_or(Value::Undefined))
    });
}

fn install_promise_all_keyed(props: &mut ObjectStorage) {
    set_promise_fn(props, "allKeyed", 1, |r, args| {
            let (cap_p, res, rej) = new_promise_capability(&r)?;
            let obj = args.first().cloned().unwrap_or(Value::Undefined);
            if !obj.is_object() {
                return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.allKeyed requires an object")), &rej, cap_p);
            }
            let promise_resolve = match crate::runtime::get(&r, &Value::text_vec("resolve".encode_utf16().collect())) {
                Ok(v) if v.is_callable() => v,
                Ok(_) => return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.resolve is not callable")), &rej, cap_p),
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let keys = match crate::runtime::collect_own_property_keys(&obj, true) {
                Ok(k) => k,
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let out_obj = crate::runtime::object_create(Value::Null)?;
            let remaining = Rc::new(Cell::new(1usize));
            for k in keys {
                let pk = match crate::runtime::property_key(k.clone()) {
                    Ok(pk) => pk,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if !crate::runtime::own_property_key(&obj, pk.as_ref()).ok().flatten().is_some_and(|p| p.enumerable) {
                    continue;
                }
                let val = match crate::runtime::get(&obj, &k) {
                    Ok(v) => v,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                let next_promise = match promise_resolve.clone().call_with_receiver(r.clone(), &[val]) {
                    Ok(p) => p,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                remaining.set(remaining.get() + 1);
                let out_c = out_obj.clone();
                let rem_c = remaining.clone();
                let res_c = res.clone();
                let already = Rc::new(Cell::new(false));
                let on_fulfilled = Value::compiled_function(false, move |_, _, a| {
                    if !already.replace(true) {
                        let _ = crate::runtime::define_literal_property(&out_c, pk.clone(), a.first().cloned().unwrap_or(Value::Undefined), true);
                        let left = rem_c.get() - 1;
                        rem_c.set(left);
                        if left == 0 {
                            let _ = res_c.clone().call(&[out_c.clone()]);
                        }
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 1);
                let then_fn = match crate::runtime::get(&next_promise, &Value::text_vec("then".encode_utf16().collect())) {
                    Ok(t) => t,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if let Err(e) = then_fn.call_with_receiver(next_promise, &[on_fulfilled, rej.clone()]) {
                    return if_abrupt_reject(e, &rej, cap_p);
                }
            }
            let left = remaining.get() - 1;
            remaining.set(left);
            if left == 0 {
                let _ = res.call(&[out_obj]);
            }
            Ok(cap_p)
    });
}

fn install_promise_all_settled_keyed(props: &mut ObjectStorage) {
    set_promise_fn(props, "allSettledKeyed", 1, |r, args| {
            let (cap_p, res, rej) = new_promise_capability(&r)?;
            let obj = args.first().cloned().unwrap_or(Value::Undefined);
            if !obj.is_object() {
                return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.allSettledKeyed requires an object")), &rej, cap_p);
            }
            let promise_resolve = match crate::runtime::get(&r, &Value::text_vec("resolve".encode_utf16().collect())) {
                Ok(v) if v.is_callable() => v,
                Ok(_) => return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.resolve is not callable")), &rej, cap_p),
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let keys = match crate::runtime::collect_own_property_keys(&obj, true) {
                Ok(k) => k,
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let out_obj = crate::runtime::object_create(Value::Null)?;
            let remaining = Rc::new(Cell::new(1usize));
            for k in keys {
                let pk = match crate::runtime::property_key(k.clone()) {
                    Ok(pk) => pk,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if !crate::runtime::own_property_key(&obj, pk.as_ref()).ok().flatten().is_some_and(|p| p.enumerable) {
                    continue;
                }
                let val = match crate::runtime::get(&obj, &k) {
                    Ok(v) => v,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                let next_promise = match promise_resolve.clone().call_with_receiver(r.clone(), &[val]) {
                    Ok(p) => p,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                remaining.set(remaining.get() + 1);
                let out_f = out_obj.clone();
                let rem_f = remaining.clone();
                let res_f = res.clone();
                let pk_f = pk.clone();
                let already = Rc::new(Cell::new(false));
                let ac2 = already.clone();
                let on_fulfilled = Value::compiled_function(false, move |_, _, a| {
                    if !already.replace(true) {
                        let entry = Value::object();
                        let _ = crate::runtime::set_property(&entry, &Value::text_vec("status".encode_utf16().collect()), Value::text_vec("fulfilled".encode_utf16().collect()), false);
                        let _ = crate::runtime::set_property(&entry, &Value::text_vec("value".encode_utf16().collect()), a.first().cloned().unwrap_or(Value::Undefined), false);
                        let _ = crate::runtime::define_literal_property(&out_f, pk_f.clone(), entry, true);
                        let left = rem_f.get() - 1;
                        rem_f.set(left);
                        if left == 0 { let _ = res_f.clone().call(&[out_f.clone()]); }
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 1);
                let out_r = out_obj.clone();
                let rem_r = remaining.clone();
                let res_r = res.clone();
                let on_rejected = Value::compiled_function(false, move |_, _, a| {
                    if !ac2.replace(true) {
                        let entry = Value::object();
                        let _ = crate::runtime::set_property(&entry, &Value::text_vec("status".encode_utf16().collect()), Value::text_vec("rejected".encode_utf16().collect()), false);
                        let _ = crate::runtime::set_property(&entry, &Value::text_vec("reason".encode_utf16().collect()), a.first().cloned().unwrap_or(Value::Undefined), false);
                        let _ = crate::runtime::define_literal_property(&out_r, pk.clone(), entry, true);
                        let left = rem_r.get() - 1;
                        rem_r.set(left);
                        if left == 0 { let _ = res_r.clone().call(&[out_r.clone()]); }
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 1);
                let then_fn = match crate::runtime::get(&next_promise, &Value::text_vec("then".encode_utf16().collect())) {
                    Ok(t) => t,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if let Err(e) = then_fn.call_with_receiver(next_promise, &[on_fulfilled, on_rejected]) {
                    return if_abrupt_reject(e, &rej, cap_p);
                }
            }
            let left = remaining.get() - 1;
            remaining.set(left);
            if left == 0 {
                let _ = res.call(&[out_obj]);
            }
            Ok(cap_p)
    });
}
