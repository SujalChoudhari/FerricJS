use crate::runtime::*;
use crate::runtime::typed_array::*;
use super::*;

pub(in crate::runtime::typed_array) fn make_typed_array_base() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    install_getter(&mut proto, "byteLength", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.byteLength requires a TypedArray")));
        };
        Ok(Value::Number(ta.byte_len() as f64))
    });
    install_getter(&mut proto, "byteOffset", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.byteOffset requires a TypedArray")));
        };
        Ok(Value::Number(if ta.in_bounds_len().is_none() { 0.0 } else { ta.byte_offset as f64 }))
    });
    install_getter(&mut proto, "length", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.length requires a TypedArray")));
        };
        Ok(Value::Number(ta.len() as f64))
    });
    install_getter(&mut proto, "buffer", |receiver| {
        let Value::TypedArray(ta) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get TypedArray.prototype.buffer requires a TypedArray")));
        };
        Ok(Value::ArrayBuffer(ta.buffer.clone()))
    });
    proto.symbols.get_or_insert_with(Default::default).define_accessor(
        SYM_TO_STRING_TAG,
        Accessor {
            getter: Value::compiled_function(false, |receiver, _, _| {
                Ok(match receiver {
                    Value::TypedArray(array) => Value::Text(js_text(array.kind.name())),
                    _ => Value::Undefined,
                })
            }).with_builtin_signature("get [Symbol.toStringTag]", 0),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    install_typed_array_methods(&mut proto);
    build_typed_array_base_ctor(proto)
}

fn build_typed_array_base_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, _, _| {
        Err(JsError::Thrown(Value::error("TypeError", "Abstract class TypedArray not directly constructable")))
    }).with_builtin_signature("TypedArray", 0);
    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(crate::runtime::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            SYM_SPECIES,
            Accessor {
                getter: Value::compiled_function(false, |receiver, _, _| Ok(receiver))
                    .with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        props.insert_hidden(js_text("from"), Value::compiled_function(false, |r, _, args| {
            if !r.is_constructor() {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.from requires a constructor")));
            }
            let source = argument(args, 0);
            let mapfn = args.get(1).cloned().unwrap_or(Value::Undefined);
            let mapping = if matches!(mapfn, Value::Undefined) {
                false
            } else {
                if !mapfn.is_callable() {
                    return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.from mapfn is not callable")));
                }
                true
            };
            let this_arg = argument(args, 2);
            let iter_method = get(&source, &Value::Symbol(crate::runtime::SYM_ITERATOR))?;
            let values = if !matches!(iter_method, Value::Undefined | Value::Null) {
                let mut iter = get_iterator(&source)?;
                let mut v = Vec::new();
                while let Some(item) = iter.step()? {
                    v.push(item);
                }
                v
            } else {
                let obj = crate::runtime::object_receiver(source)?;
                let len = crate::runtime::to_length(&get(&obj, &Value::static_text(crate::runtime::LENGTH_KEY))?)?;
                if len > 67_108_864 {
                    return Err(JsError::Thrown(Value::error("RangeError", "Invalid typed array length")));
                }
                let mut v = Vec::with_capacity(len as usize);
                for k in 0..len {
                    v.push(get(&obj, &Value::Number(k as f64))?);
                }
                v
            };
            let len = values.len();
            let target = r.construct(&[Value::Number(len as f64)])?;
            if !matches!(target, Value::TypedArray(_)) {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.from constructor must return a TypedArray")));
            }
            for (k, val) in values.into_iter().enumerate() {
                let mapped = if mapping {
                    mapfn.clone().call_with_receiver(this_arg.clone(), &[val, Value::Number(k as f64)])?
                } else {
                    val
                };
                crate::runtime::set_property(&target, &Value::Number(k as f64), mapped, true)?;
            }
            Ok(target)
        }).with_builtin_signature("from", 1));
        props.insert_hidden(js_text("of"), Value::compiled_function(false, |r, _, args| {
            if !r.is_constructor() {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.of requires a constructor")));
            }
            let target = r.construct(&[Value::Number(args.len() as f64)])?;
            if !matches!(target, Value::TypedArray(_)) {
                return Err(JsError::Thrown(Value::error("TypeError", "TypedArray.of constructor must return a TypedArray")));
            }
            for (k, val) in args.iter().enumerate() {
                crate::runtime::set_property(&target, &Value::Number(k as f64), val.clone(), true)?;
            }
            Ok(target)
        }).with_builtin_signature("of", 0));
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub(in crate::runtime::typed_array) fn make_typed_array_ctor(kind: TypedArrayKind) -> (ObjectHandle, Value) {
    let (base_proto, base_ctor) = TYPED_ARRAY_BASE.with(|(p, c)| (Value::Object(p.clone()), c.clone()));
    let mut proto = ObjectStorage {
        prototype: Some(base_proto),
        ..ObjectStorage::default()
    };
    proto.define_data(
        js_text("BYTES_PER_ELEMENT"),
        Value::Number(kind.element_size() as f64),
        PropertyAttributes { writable: false, enumerable: false, configurable: false },
    );
    let proto_handle = Rc::new(RefCell::new(proto));

    let mut ctor = build_typed_array_ctor_value(kind, &proto_handle);

    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(crate::runtime::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.define_data(
            js_text("BYTES_PER_ELEMENT"),
            Value::Number(kind.element_size() as f64),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}


fn build_typed_array_ctor_value(kind: TypedArrayKind, proto_handle: &ObjectHandle) -> Value {
    let proto_handle = proto_handle.clone();
    let mut ctor = Value::Function(Rc::new(crate::runtime::Callable {
        body: Box::new(move |_, new_target, args| {
            if matches!(new_target, Value::Undefined) {
                return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {} requires 'new'", kind.name()))));
            }
            let first = argument(args, 0);
            let custom_proto = get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
            let proto_val = if custom_proto.is_object() { custom_proto } else { typed_array_prototype(kind) };
            match first {
                Value::ArrayBuffer(buf) => construct_typed_array_from_buffer(kind, buf, args, proto_val),
                Value::TypedArray(src) => construct_typed_array_from_src(kind, src, proto_val),
                other if other.is_object() => {
                    let mut items = Vec::new();
                    let iter_fn = get(&other, &Value::Symbol(crate::runtime::SYM_ITERATOR))?;
                    if !matches!(iter_fn, Value::Undefined | Value::Null) {
                        let mut iter = get_iterator(&other)?;
                        while let Some(v) = iter.step()? { items.push(v); }
                    } else {
                        let len = crate::runtime::to_length(&get(&other, &Value::static_text(crate::runtime::LENGTH_KEY))?)?;
                        if len > 67_108_864 {
                            return Err(JsError::Thrown(Value::error("RangeError", "Invalid typed array length")));
                        }
                        for i in 0..len {
                            items.push(get(&other, &Value::Number(i as f64))?);
                        }
                    }
                    let buf = Rc::new(ArrayBufferData {
                        bytes: RefCell::new(vec![0u8; items.len() * kind.element_size()]),
                        detached: Cell::new(false),
                        max_byte_length: None,
                        shared: false,
                        immutable: false,
                        properties: RefCell::new(ObjectStorage { prototype: Some(array_buffer_prototype()), ..ObjectStorage::default() }),
                    });
                    let ta = Rc::new(TypedArrayData {
                        kind,
                        buffer: buf,
                        byte_offset: 0,
                        length: Some(items.len()),
                        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
                    });
                    for (i, v) in items.iter().enumerate() {
                        ta.write_element(i, v)?;
                    }
                    Ok(Value::TypedArray(ta))
                }
                other => {
                    let len = crate::runtime::to_index(&other)? as usize;
                    if len > 67_108_864 {
                        return Err(JsError::Thrown(Value::error("RangeError", "Invalid typed array length")));
                    }
                    let buf = Rc::new(ArrayBufferData {
                        bytes: RefCell::new(vec![0u8; len * kind.element_size()]),
                        detached: Cell::new(false),
                        max_byte_length: None,
                        shared: false,
                        immutable: false,
                        properties: RefCell::new(ObjectStorage { prototype: Some(array_buffer_prototype()), ..ObjectStorage::default() }),
                    });
                    Ok(Value::TypedArray(Rc::new(TypedArrayData {
                        kind,
                        buffer: buf,
                        byte_offset: 0,
                        length: Some(len),
                        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
                    })))
                }
            }
        }),
        properties: RefCell::default(),
        constructable: true,
        parent: RefCell::new(Some(TYPED_ARRAY_BASE.with(|(_, c)| c.clone()))),
        fixed_prototype: true,
        no_prototype: false,
        allocates_receiver: false,
        generator_kind: None,
        bound_target: None,
        error_realm: None,
    })).with_builtin_signature(kind.name(), 3);
    ctor
}

fn construct_typed_array_from_buffer(
    kind: TypedArrayKind,
    buf: Rc<ArrayBufferData>,
    args: &[Value],
    proto_val: Value,
) -> JsResult<Value> {
    let offset = crate::runtime::to_index(&argument(args, 1))?;
    let elem = kind.element_size();
    if offset % elem as u64 != 0 {
        return Err(range_error("Invalid typed array byte offset"));
    }
    let length_arg = argument(args, 2);
    let length = if matches!(length_arg, Value::Undefined) {
        None
    } else {
        Some(crate::runtime::to_index(&length_arg)?)
    };
    if buf.detached.get() {
        return Err(type_error("ArrayBuffer is detached"));
    }
    let byte_len = buf.byte_len();
    if offset > byte_len as u64 {
        return Err(range_error("Invalid typed array byte offset"));
    }
    let offset = offset as usize;
    let remaining = byte_len - offset;
    let length = match length {
        Some(len) if len <= (remaining / elem) as u64 => Some(len as usize),
        Some(_) => return Err(range_error("Invalid typed array length")),
        None if buf.max_byte_length.is_some() => None,
        None if remaining % elem == 0 => Some(remaining / elem),
        None => return Err(range_error("Invalid typed array length")),
    };
    Ok(Value::TypedArray(Rc::new(TypedArrayData {
        kind,
        buffer: buf,
        byte_offset: offset,
        length,
        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
    })))
}

fn construct_typed_array_from_src(
    kind: TypedArrayKind,
    src: Rc<TypedArrayData>,
    proto_val: Value,
) -> JsResult<Value> {
    let len = src.validate()?;
    if kind.is_bigint() != src.kind.is_bigint() {
        return Err(type_error("TypedArray content types do not match"));
    }
    let buf = Rc::new(ArrayBufferData {
        bytes: RefCell::new(vec![0u8; len * kind.element_size()]),
        detached: Cell::new(false),
        max_byte_length: None,
        shared: false,
        immutable: false,
        properties: RefCell::new(ObjectStorage { prototype: Some(array_buffer_prototype()), ..ObjectStorage::default() }),
    });
    let ta = Rc::new(TypedArrayData {
        kind,
        buffer: buf,
        byte_offset: 0,
        length: Some(len),
        properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
    });
    copy_elements(&src, 0, &ta, 0, len, true)?;
    Ok(Value::TypedArray(ta))
}
