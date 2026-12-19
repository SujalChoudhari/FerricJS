use super::*;

thread_local! {
    pub(super) static GLOBAL_BUILTINS_INIT: Cell<bool> = const { Cell::new(false) };
    pub(super) static GLOBAL_THIS: Value = {
        let global = Value::object();
        if let Value::Object(object) = &global {
            let mut storage = object.borrow_mut();
            for (name, value) in [
                ("undefined", Value::Undefined),
                ("NaN", Value::Number(f64::NAN)),
                ("Infinity", Value::Number(f64::INFINITY)),
            ] {
                let key = JsText::Owned(Rc::new(name.encode_utf16().collect()));
                storage.define_data(key, value, PropertyAttributes {
                    writable: false, enumerable: false, configurable: false,
                });
            }
        }
        global
    };
}
}

pub fn global_this() -> Value {
    let global = GLOBAL_THIS.with(Clone::clone);
    GLOBAL_BUILTINS_INIT.with(|init| {
        if !init.get() {
            init.set(true);
            if let Value::Object(object) = &global {
                let mut storage = object.borrow_mut();
                let builtins = [
                    ("Object", object_function()),
                    ("Function", function_constructor()),
                    ("Array", array_function()),
                    ("Boolean", boolean_function()),
                    ("Number", number_function()),
                    ("BigInt", bigint_function()),
                    ("String", string_function()),
                    ("Symbol", symbol_function()),
                    ("Math", math_object()),
                    ("JSON", json_object()),
                    ("Reflect", reflect_object()),
                    ("Proxy", proxy_function()),
                    ("Map", collections::map_function()),
                    ("Set", collections::set_function()),
                    ("WeakMap", collections::weakmap_function()),
                    ("WeakSet", collections::weakset_function()),
                    ("WeakRef", collections::weakref_function()),
                    ("FinalizationRegistry", collections::finalization_registry_function()),
                    ("RegExp", regexp::regexp_function()),
                    ("Date", date::date_function()),
                    ("Promise", promise::promise_function()),
                    ("Atomics", typed_array::atomics_object()),
                    ("Iterator", extras::iterator_function()),
                    ("DisposableStack", extras::disposable_stack_function()),
                    ("AsyncDisposableStack", extras::async_disposable_stack_function()),
                    ("Temporal", temporal::temporal_object()),
                    ("AggregateError", date::aggregate_error_constructor()),
                    ("SuppressedError", date::suppressed_error_constructor()),
                    ("parseInt", parse_int_function()),
                    ("isNaN", Value::function(date::global_is_nan).with_builtin_signature("isNaN", 1)),
                    ("isFinite", Value::function(date::global_is_finite).with_builtin_signature("isFinite", 1)),
                    ("parseFloat", Value::function(date::global_parse_float).with_builtin_signature("parseFloat", 1)),
                    ("encodeURI", Value::function(|args| encode_uri(args, false)).with_builtin_signature("encodeURI", 1)),
                    ("decodeURI", Value::function(|args| decode_uri(args, false)).with_builtin_signature("decodeURI", 1)),
                    ("encodeURIComponent", Value::function(|args| encode_uri(args, true)).with_builtin_signature("encodeURIComponent", 1)),
                    ("decodeURIComponent", Value::function(|args| decode_uri(args, true)).with_builtin_signature("decodeURIComponent", 1)),
                    ("ArrayBuffer", typed_array::array_buffer_function()),
                    ("SharedArrayBuffer", typed_array::shared_array_buffer_function()),
                    ("DataView", typed_array::data_view_function()),
                    ("Int8Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Int8)),
                    ("Uint8Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint8)),
                    ("Uint8ClampedArray", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint8Clamped)),
                    ("Int16Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Int16)),
                    ("Uint16Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint16)),
                    ("Int32Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Int32)),
                    ("Uint32Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Uint32)),
                    ("Float16Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Float16)),
                    ("Float32Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Float32)),
                    ("Float64Array", typed_array::typed_array_function(typed_array::TypedArrayKind::Float64)),
                    ("BigInt64Array", typed_array::typed_array_function(typed_array::TypedArrayKind::BigInt64)),
                    ("BigUint64Array", typed_array::typed_array_function(typed_array::TypedArrayKind::BigUint64)),
                ];
                for (name, value) in builtins.into_iter().chain(ERROR_NAMES.into_iter().map(|name| (name, error_constructor(name)))) {
                    storage.insert_hidden(JsText::Owned(Rc::new(name.encode_utf16().collect())), value);
                }
            }
        }
    });
    global
}

pub fn read_global(key: Value, allow_missing: bool) -> JsResult<Value> {
    let global = global_this();
    if has_property(key.clone(), global.clone())?.truthy() {
        return get(&global, &key);
    }
    if allow_missing {
        return Ok(Value::Undefined);
    }
    Err(unbound_global(&key))
}

pub fn write_global(key: Value, value: Value, strict: bool) -> JsResult<Value> {
    let global = global_this();
    if strict && !has_property(key.clone(), global.clone())?.truthy() {
        return Err(unbound_global(&key));
    }
    set_property(&global, &key, value, strict)
}

pub(super) fn unbound_global(key: &Value) -> JsError {
    let name = match key {
        Value::Text(text) => String::from_utf16_lossy(text),
        _ => unreachable!("global identifier must be text"),
    };
    JsError::Thrown(Value::error("ReferenceError", format!("{name} is not defined")))
}

pub fn expose_global_binding(name: Value, binding: Binding) -> JsResult<()> {
    let key = name.key_rc()?;
    if let Value::Object(object) = global_this() {
        let mut storage = object.borrow_mut();
        storage.insert(key.clone(), Value::Undefined);
        storage.global_bindings.insert(key, binding);
    }
    Ok(())
}



pub fn read_text() -> JsResult<Value> {
    let mut input = String::new();
    match std::env::args_os().nth(1) {
        Some(path) if path != "-" => {
            input = std::fs::read_to_string(path).map_err(|error| error.to_string())?
        }
        _ => {
            io::stdin()
                .read_to_string(&mut input)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(Value::text(&input.encode_utf16().collect::<Vec<_>>()))
}

pub fn log(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Number(number) if number == 0.0 && number.is_sign_negative()) {
        println!("-0");
    } else {
        println!("{}", String::from_utf16_lossy(&value.primitive_text()?));
    }
    Ok(Value::Undefined)
}

pub fn monotonic_millis() -> Value {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    Value::Number(START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0)
}


pub fn test262_object() -> Value {
    let obj = Value::object();
    if let Value::Object(s) = &obj {
        let mut s = s.borrow_mut();
        let js = |k: &str| JsText::Owned(Rc::new(k.encode_utf16().collect()));
        s.insert_hidden(js("detachArrayBuffer"), Value::compiled_function(false, |_, _, args| {
            typed_array::detach_array_buffer(&argument(args, 0))?;
            Ok(Value::Undefined)
        }));
        s.insert_hidden(js("gc"), Value::compiled_function(false, |_, _, _| {
            gc::collect();
            Ok(Value::Undefined)
        }));
        s.insert_hidden(js("global"), global_this());
        s.insert_hidden(js("createRealm"), Value::compiled_function(false, |_, _, _| {
            let g = Value::object();
            if let Value::Object(gs) = &g {
                let mut gs = gs.borrow_mut();
                let js_k = |k: &str| JsText::Owned(Rc::new(k.encode_utf16().collect()));
                gs.insert_hidden(js_k("globalThis"), g.clone());
                gs.insert_hidden(js_k("Object"), object_function());
                gs.insert_hidden(js_k("Array"), array_function());
                let (errors, error_realm) = make_error_intrinsics();
                gs.insert_hidden(js_k("Function"), make_function_intrinsics(Some(error_realm)).0);
                gs.insert_hidden(js_k("Proxy"), proxy_function());
                gs.insert_hidden(js_k("Reflect"), reflect_object());
                gs.insert_hidden(js_k("Number"), number_function());
                gs.insert_hidden(js_k("String"), string_function());
                gs.insert_hidden(js_k("Boolean"), boolean_function());
                gs.insert_hidden(js_k("Symbol"), symbol_function());
                gs.insert_hidden(js_k("BigInt"), bigint_function());
                gs.insert_hidden(js_k("Math"), math_object());
                gs.insert_hidden(js_k("JSON"), json_object());
                gs.insert_hidden(js_k("Map"), collections::map_function());
                gs.insert_hidden(js_k("Set"), collections::set_function());
                gs.insert_hidden(js_k("WeakMap"), collections::weakmap_function());
                gs.insert_hidden(js_k("WeakSet"), collections::weakset_function());
                gs.insert_hidden(js_k("WeakRef"), collections::weakref_function());
                gs.insert_hidden(js_k("FinalizationRegistry"), collections::finalization_registry_function());
                gs.insert_hidden(js_k("DisposableStack"), extras::disposable_stack_function());
                gs.insert_hidden(js_k("AsyncDisposableStack"), extras::async_disposable_stack_function());
                gs.insert_hidden(js_k("Promise"), promise::promise_function());
                gs.insert_hidden(js_k("RegExp"), regexp::regexp_function());
                gs.insert_hidden(js_k("Date"), date::date_function());
                gs.insert_hidden(js_k("Iterator"), extras::iterator_function());
                gs.insert_hidden(js_k("Temporal"), temporal::temporal_object());
                use typed_array::TypedArrayKind::*;
                for kind in [Int8, Uint8, Uint8Clamped, Int16, Uint16, Int32, Uint32,
                    Float16, Float32, Float64, BigInt64, BigUint64]
                {
                    gs.insert_hidden(js_k(kind.name()), typed_array::typed_array_function(kind));
                }
                gs.insert_hidden(js_k("ArrayBuffer"), typed_array::array_buffer_function());
                gs.insert_hidden(js_k("SharedArrayBuffer"), typed_array::shared_array_buffer_function());
                gs.insert_hidden(js_k("DataView"), typed_array::data_view_function());
                for name in ERROR_NAMES {
                    gs.insert_hidden(js_k(name), errors[name].clone());
                }
                gs.insert_hidden(js_k("AggregateError"), date::aggregate_error_constructor());
                gs.insert_hidden(js_k("SuppressedError"), date::suppressed_error_constructor());
            }
            let realm = Value::object();
            if let Value::Object(rs) = &realm {
                rs.borrow_mut().insert_hidden(JsText::Owned(Rc::new("global".encode_utf16().collect())), g);
            }
            Ok(realm)
        }));
    }
    obj
}

