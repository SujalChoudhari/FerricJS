use super::*;

pub(super) const MAX_BUFFER_BYTES: usize = 256 * 1024 * 1024;

pub(super) fn buffer_range_error(message: &str) -> JsError {
    JsError::Thrown(Value::error("RangeError", message))
}

pub(super) fn require_buffer(receiver: &Value, shared: bool) -> JsResult<&ArrayBufferHandle> {
    match receiver {
        Value::ArrayBuffer(buffer) if buffer.shared == shared => Ok(buffer),
        _ => Err(type_error(if shared { "Expected a SharedArrayBuffer" } else { "Expected an ArrayBuffer" })),
    }
}

pub(super) fn check_attached(buffer: &ArrayBufferData) -> JsResult<()> {
    if buffer.detached.get() {
        return Err(type_error("ArrayBuffer is detached"));
    }
    Ok(())
}

pub(super) fn check_mutable(buffer: &ArrayBufferData) -> JsResult<()> {
    if buffer.immutable {
        return Err(type_error("ArrayBuffer is immutable"));
    }
    Ok(())
}

pub(super) fn resize_buffer_bytes(bytes: &mut Vec<u8>, length: usize) -> JsResult<()> {
    if length > MAX_BUFFER_BYTES {
        return Err(buffer_range_error("ArrayBuffer exceeds the allocation limit"));
    }
    bytes.try_reserve_exact(length.saturating_sub(bytes.len()))
        .map_err(|_| buffer_range_error("Unable to allocate ArrayBuffer"))?;
    bytes.resize(length, 0);
    Ok(())
}

pub(super) fn allocate_buffer(
    length: usize,
    max_byte_length: Option<u64>,
    shared: bool,
    immutable: bool,
    prototype: Value,
) -> JsResult<Value> {
    if max_byte_length.is_some_and(|max| max > MAX_BUFFER_BYTES as u64) {
        return Err(buffer_range_error("ArrayBuffer exceeds the allocation limit"));
    }
    let mut bytes = Vec::new();
    resize_buffer_bytes(&mut bytes, length)?;
    Ok(buffer_from_bytes(bytes, max_byte_length.map(|max| max as usize), shared, immutable, prototype))
}

pub(super) fn buffer_from_bytes(
    bytes: Vec<u8>,
    max_byte_length: Option<usize>,
    shared: bool,
    immutable: bool,
    prototype: Value,
) -> Value {
    Value::ArrayBuffer(Rc::new(ArrayBufferData {
        bytes: RefCell::new(bytes),
        detached: Cell::new(false),
        max_byte_length,
        shared,
        immutable,
        properties: RefCell::new(ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() }),
    }))
}

pub(super) fn buffer_slice(receiver: Value, args: &[Value], shared: bool, immutable: bool) -> JsResult<Value> {
    let source = require_buffer(&receiver, shared)?;
    check_attached(source)?;
    let length = source.byte_len();
    let start = crate::runtime::rel_index(&argument(args, 0), length)?;
    let end = end_index(args, 1, length)?;
    let count = end.saturating_sub(start);
    if immutable {
        check_attached(source)?;
        if source.byte_len() < end {
            return Err(buffer_range_error("ArrayBuffer shrank during sliceToImmutable"));
        }
        let result = allocate_buffer(count, None, false, true, array_buffer_prototype())?;
        if count > 0 {
            require_buffer(&result, false)?.bytes.borrow_mut()
                .copy_from_slice(&source.bytes.borrow()[start..end]);
        }
        return Ok(result);
    }

    let default_ctor = if shared { shared_array_buffer_function() } else { array_buffer_function() };
    let ctor = crate::runtime::promise::species_constructor(&receiver, default_ctor)?;
    let result = ctor.construct(&[Value::Number(count as f64)])?;
    let target = require_buffer(&result, shared)?;
    check_attached(target)?;
    check_mutable(target)?;
    if Rc::ptr_eq(source, target) || target.byte_len() < count {
        return Err(type_error("Invalid ArrayBuffer slice result"));
    }
    check_attached(source)?;
    let copy_end = end.min(source.byte_len());
    if copy_end > start {
        target.bytes.borrow_mut()[..copy_end - start]
            .copy_from_slice(&source.bytes.borrow()[start..copy_end]);
    }
    Ok(result)
}

pub(super) fn buffer_transfer(receiver: Value, args: &[Value], preserve_resizability: bool, immutable: bool) -> JsResult<Value> {
    let source = require_buffer(&receiver, false)?;
    let length = match argument(args, 0) {
        Value::Undefined => source.byte_len(),
        length => crate::runtime::to_index(&length)? as usize,
    };
    check_attached(source)?;
    check_mutable(source)?;
    let max = source.max_byte_length.filter(|_| preserve_resizability);
    if max.is_some_and(|max| length > max) {
        return Err(buffer_range_error("New length exceeds maxByteLength"));
    }
    let prototype = array_buffer_prototype();
    let mut source_bytes = source.bytes.borrow_mut();
    resize_buffer_bytes(&mut source_bytes, length)?;
    let bytes = std::mem::take(&mut *source_bytes);
    source.detached.set(true);
    Ok(buffer_from_bytes(bytes, max, false, immutable, prototype))
}

pub(super) fn make_array_buffer_intrinsics(shared: bool) -> (ObjectHandle, Value) {
    let name = if shared { "SharedArrayBuffer" } else { "ArrayBuffer" };
    let mut proto = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    install_getter(&mut proto, "byteLength", move |receiver| {
        Ok(Value::Number(require_buffer(&receiver, shared)?.byte_len() as f64))
    });
    install_getter(&mut proto, "maxByteLength", move |receiver| {
        let buffer = require_buffer(&receiver, shared)?;
        let length = if buffer.detached.get() { 0 } else {
            buffer.max_byte_length.unwrap_or_else(|| buffer.byte_len())
        };
        Ok(Value::Number(length as f64))
    });
    install_getter(&mut proto, if shared { "growable" } else { "resizable" }, move |receiver| {
        Ok(Value::Bool(require_buffer(&receiver, shared)?.max_byte_length.is_some()))
    });
    proto.insert_hidden(
        js_text("slice"),
        Value::compiled_function(false, move |receiver, _, args| buffer_slice(receiver, args, shared, false))
            .with_builtin_signature("slice", 2),
    );
    let resize_name = if shared { "grow" } else { "resize" };
    proto.insert_hidden(
        js_text(resize_name),
        Value::compiled_function(false, move |receiver, _, args| {
            let buffer = require_buffer(&receiver, shared)?;
            let max = buffer.max_byte_length.ok_or_else(|| type_error("ArrayBuffer has fixed length"))?;
            let length = crate::runtime::to_index(&argument(args, 0))? as usize;
            check_attached(buffer)?;
            if length > max || (shared && length < buffer.byte_len()) {
                return Err(buffer_range_error("Invalid new ArrayBuffer length"));
            }
            resize_buffer_bytes(&mut buffer.bytes.borrow_mut(), length)?;
            Ok(Value::Undefined)
        }).with_builtin_signature(resize_name, 1),
    );
    if !shared {
        install_getter(&mut proto, "detached", |receiver| {
            Ok(Value::Bool(require_buffer(&receiver, false)?.detached.get()))
        });
        install_getter(&mut proto, "immutable", |receiver| {
            Ok(Value::Bool(require_buffer(&receiver, false)?.immutable))
        });
        for (name, preserve, immutable) in [
            ("transfer", true, false),
            ("transferToFixedLength", false, false),
            ("transferToImmutable", false, true),
        ] {
            proto.insert_hidden(js_text(name),
                Value::compiled_function(false, move |receiver, _, args| buffer_transfer(receiver, args, preserve, immutable))
                    .with_builtin_signature(name, 0));
        }
        proto.insert_hidden(js_text("sliceToImmutable"),
            Value::compiled_function(false, |receiver, _, args| buffer_slice(receiver, args, false, true))
                .with_builtin_signature("sliceToImmutable", 2));
    }
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec(name.encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    build_array_buffer_ctor(proto, shared)
}

fn build_array_buffer_ctor(proto: ObjectStorage, shared: bool) -> (ObjectHandle, Value) {
    let name = if shared { "SharedArrayBuffer" } else { "ArrayBuffer" };
    let proto_handle = Rc::new(RefCell::new(proto));

    let mut ctor = Value::compiled_function(true, move |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {name} requires 'new'"))));
        }
        let byte_len = crate::runtime::to_index(&argument(args, 0))?;
        let max_byte_length = if let Some(opts) = args.get(1).filter(|o| o.is_object()) {
            let max_val = get(opts, &Value::text_vec("maxByteLength".encode_utf16().collect()))?;
            if matches!(max_val, Value::Undefined) {
                None
            } else {
                let max_len = crate::runtime::to_index(&max_val)?;
                if byte_len > max_len {
                    return Err(JsError::Thrown(Value::error("RangeError", "byteLength exceeds maxByteLength")));
                }
                Some(max_len)
            }
        } else { None };
        let candidate = get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
        let prototype = if candidate.is_object() {
            candidate
        } else if shared {
            shared_array_buffer_prototype()
        } else {
            array_buffer_prototype()
        };
        let byte_len = usize::try_from(byte_len)
            .map_err(|_| buffer_range_error("ArrayBuffer exceeds the allocation limit"))?;
        allocate_buffer(byte_len, max_byte_length, shared, false, prototype)
    }).with_self_allocating_constructor().with_builtin_signature(name, 1);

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
        if !shared {
            props.insert_hidden(
                js_text("isView"),
                Value::compiled_function(false, |_, _, args| {
                    Ok(Value::Bool(matches!(args.first(), Some(Value::TypedArray(_) | Value::DataView(_)))))
                }).with_builtin_signature("isView", 1),
            );
        }
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

