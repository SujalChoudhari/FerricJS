use super::*;

pub(super) fn make_data_view_intrinsics() -> (ObjectHandle, Value) {
    let mut proto = ObjectStorage {
        prototype: Some(object_prototype()),
        ..ObjectStorage::default()
    };
    install_getter(&mut proto, "byteLength", |receiver| {
        let Value::DataView(dv) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get DataView.prototype.byteLength requires a DataView")));
        };
        if dv.is_out_of_bounds() {
            return Ok(Value::Number(0.0));
        }
        Ok(Value::Number(dv.byte_len() as f64))
    });
    install_getter(&mut proto, "byteOffset", |receiver| {
        let Value::DataView(dv) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get DataView.prototype.byteOffset requires a DataView")));
        };
        if dv.is_out_of_bounds() {
            return Ok(Value::Number(0.0));
        }
        Ok(Value::Number(dv.byte_offset as f64))
    });
    install_getter(&mut proto, "buffer", |receiver| {
        let Value::DataView(dv) = receiver else {
            return Err(JsError::Thrown(Value::error("TypeError", "get DataView.prototype.buffer requires a DataView")));
        };
        Ok(Value::ArrayBuffer(dv.buffer.clone()))
    });
    proto.symbols.get_or_insert_with(Default::default).define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec("DataView".encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );

    fn dv_read(r: Value, args: &[Value], size: usize, name: &str) -> JsResult<(Vec<u8>, bool)> {
        let Value::DataView(dv) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", format!("DataView.prototype.{name} requires a DataView"))));
        };
        let off = crate::runtime::to_index(&argument(args, 0))? as usize;
        let le = args.get(1).is_some_and(Value::truthy);
        if dv.is_out_of_bounds() {
            return Err(JsError::Thrown(Value::error("TypeError", "DataView is out of bounds of its ArrayBuffer")));
        }
        if off + size > dv.byte_len() {
            return Err(JsError::Thrown(Value::error("RangeError", "Offset is outside the bounds of the DataView")));
        }
        let bytes = dv.buffer.bytes.borrow();
        let start = dv.byte_offset + off;
        Ok((bytes[start..start + size].to_vec(), le))
    }
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    for (name, size, kind) in [
        ("getInt8", 1usize, 0u8), ("getUint8", 1, 1), ("getInt16", 2, 2), ("getUint16", 2, 3),
        ("getInt32", 4, 4), ("getUint32", 4, 5), ("getFloat32", 4, 6), ("getFloat64", 8, 7),
        ("getBigInt64", 8, 8), ("getBigUint64", 8, 9), ("getFloat16", 2, 10),
    ] {
        proto.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            let (b, le) = dv_read(r, args, size, name)?;
            Ok(match kind {
                0 => Value::Number((b[0] as i8) as f64),
                1 => Value::Number(b[0] as f64),
                2 => Value::Number((if le { i16::from_le_bytes([b[0], b[1]]) } else { i16::from_be_bytes([b[0], b[1]]) }) as f64),
                3 => Value::Number((if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }) as f64),
                4 => Value::Number((if le { i32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { i32::from_be_bytes([b[0], b[1], b[2], b[3]]) }) as f64),
                5 => Value::Number((if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) }) as f64),
                6 => Value::Number((if le { f32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { f32::from_be_bytes([b[0], b[1], b[2], b[3]]) }) as f64),
                7 => Value::Number(if le { f64::from_le_bytes(b.try_into().unwrap()) } else { f64::from_be_bytes(b.try_into().unwrap()) }),
                8 => {
                    let v = if le { i64::from_le_bytes(b.try_into().unwrap()) } else { i64::from_be_bytes(b.try_into().unwrap()) };
                    Value::BigInt(Rc::new(num_bigint::BigInt::from(v)))
                }
                9 => {
                    let v = if le { u64::from_le_bytes(b.try_into().unwrap()) } else { u64::from_be_bytes(b.try_into().unwrap()) };
                    Value::BigInt(Rc::new(num_bigint::BigInt::from(v)))
                }
                _ => Value::Number(f16_bits_to_f64(if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })),
            })
        }).with_builtin_signature(name, 1));
    }
    install_dataview_getters_setters(&mut proto);
    build_data_view_ctor(proto)
}

fn build_data_view_ctor(proto: ObjectStorage) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor DataView requires 'new'")));
        }
        let Value::ArrayBuffer(buf) = argument(args, 0) else {
            return Err(JsError::Thrown(Value::error("TypeError", "First argument to DataView constructor must be an ArrayBuffer")));
        };
        let offset = if args.len() >= 2 && !matches!(args[1], Value::Undefined) {
            crate::runtime::to_index(&args[1])? as usize
        } else { 0 };
        if buf.detached.get() {
            return Err(JsError::Thrown(Value::error("TypeError", "ArrayBuffer is detached")));
        }
        let buf_len = buf.bytes.borrow().len();
        if offset > buf_len {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid DataView offset")));
        }
        let byte_length = if args.len() >= 3 && !matches!(args[2], Value::Undefined) {
            let l = crate::runtime::to_index(&args[2])? as usize;
            if offset + l > buf_len {
                return Err(JsError::Thrown(Value::error("RangeError", "Invalid DataView byteLength")));
            }
            Some(l)
        } else { None };
        let custom_proto = get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
        let proto_val = if custom_proto.is_object() { custom_proto } else { data_view_prototype() };
        if buf.detached.get() {
            return Err(JsError::Thrown(Value::error("TypeError", "ArrayBuffer is detached")));
        }
        let buf_len_after = buf.bytes.borrow().len();
        if offset > buf_len_after || byte_length.is_some_and(|l| offset + l > buf_len_after) {
            return Err(JsError::Thrown(Value::error("RangeError", "Invalid DataView bounds")));
        }
        Ok(Value::DataView(Rc::new(DataViewData {
            buffer: buf,
            byte_offset: offset,
            byte_length,
            properties: RefCell::new(ObjectStorage { prototype: Some(proto_val), ..ObjectStorage::default() }),
        })))
    }).with_builtin_signature("DataView", 1);
    if let Value::Function(function) = &mut ctor {
        let mut props = function.properties.borrow_mut();
        props.define_data(
            JsText::Static(crate::runtime::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

fn dv_write(
    r: Value,
    args: &[Value],
    size: usize,
    name: &str,
    bytes_out: impl FnOnce(Value, bool) -> JsResult<[u8; 8]>,
) -> JsResult<Value> {
    let Value::DataView(dv) = r else {
        return Err(JsError::Thrown(Value::error("TypeError", format!("DataView.prototype.{name} requires a DataView"))));
    };
    check_mutable(&dv.buffer)?;
    let off = crate::runtime::to_index(&argument(args, 0))? as usize;
    let val = argument(args, 1);
    let le = args.get(2).is_some_and(Value::truthy);
    let encoded = bytes_out(val, le)?;
    if dv.is_out_of_bounds() {
        return Err(JsError::Thrown(Value::error("TypeError", "DataView is out of bounds of its ArrayBuffer")));
    }
    if off + size > dv.byte_len() {
        return Err(JsError::Thrown(Value::error("RangeError", "Offset is outside the bounds of the DataView")));
    }
    let mut buf = dv.buffer.bytes.borrow_mut();
    let start = dv.byte_offset + off;
    buf[start..start + size].copy_from_slice(&encoded[..size]);
    Ok(Value::Undefined)
}

fn install_dataview_getters_setters(proto: &mut ObjectStorage) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    for (name, size, kind) in [
        ("setInt8", 1usize, 0u8), ("setUint8", 1, 1), ("setInt16", 2, 2), ("setUint16", 2, 3),
        ("setInt32", 4, 4), ("setUint32", 4, 5), ("setFloat32", 4, 6), ("setFloat64", 8, 7),
        ("setBigInt64", 8, 8), ("setBigUint64", 8, 9), ("setFloat16", 2, 10),
    ] {
        proto.insert_hidden(js(name), Value::compiled_function(false, move |r, _, args| {
            dv_write(r, args, size, name, |val, le| {
                let mut out = [0u8; 8];
                match kind {
                    0 | 1 => { out[0] = crate::runtime::to_i32(crate::runtime::to_number(&val)?) as u8; }
                    2 | 3 => {
                        let v = crate::runtime::to_i32(crate::runtime::to_number(&val)?) as u16;
                        out[..2].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    4 => {
                        let v = crate::runtime::to_i32(crate::runtime::to_number(&val)?);
                        out[..4].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    5 => {
                        let v = crate::runtime::to_u32(crate::runtime::to_number(&val)?);
                        out[..4].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    6 => {
                        let v = crate::runtime::to_number(&val)? as f32;
                        out[..4].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    7 => {
                        let v = crate::runtime::to_number(&val)?;
                        out.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    8 => {
                        let bi = crate::runtime::to_bigint(val)?;
                        let (_, bytes) = bi.to_bytes_le();
                        let mut v = 0u64;
                        for (i, &b) in bytes.iter().take(8).enumerate() { v |= (b as u64) << (i * 8); }
                        let v = if bi.sign() == num_bigint::Sign::Minus { (v as i64).wrapping_neg() } else { v as i64 };
                        out.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    9 => {
                        let bi = crate::runtime::to_bigint(val)?;
                        let (_, bytes) = bi.to_bytes_le();
                        let mut v = 0u64;
                        for (i, &b) in bytes.iter().take(8).enumerate() { v |= (b as u64) << (i * 8); }
                        let v = if bi.sign() == num_bigint::Sign::Minus { v.wrapping_neg() } else { v };
                        out.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                    _ => {
                        let v = f64_to_f16_bits(crate::runtime::to_number(&val)?);
                        out[..2].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                    }
                }
                Ok(out)
            })
        }).with_builtin_signature(name, 2));
    }
}
