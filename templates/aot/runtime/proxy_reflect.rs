use super::*;

thread_local! {
    pub(super) static REFLECT_OBJECT: Value = make_reflect_object();
    pub(super) static PROXY_CONSTRUCTOR: Value = make_proxy_constructor();
}

pub fn reflect_object() -> Value {
    REFLECT_OBJECT.with(Clone::clone)
}


pub(super) fn require_object_arg(value: Value, name: &str) -> JsResult<Value> {
    if !value.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", format!("{name} requires an object"))));
    }
    Ok(value)
}

pub(super) fn create_list_from_array_like(value: Value) -> JsResult<Vec<Value>> {
    create_list_from_array_like_with(value, Ok)
}

pub(super) fn create_list_from_array_like_with<T>(value: Value, convert: impl Fn(Value) -> JsResult<T>) -> JsResult<Vec<T>> {
    if !value.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "CreateListFromArrayLike called on non-object")));
    }
    let len = to_length(&get(&value, &Value::static_text(LENGTH_KEY))?)?;
    let mut out = Vec::with_capacity(len.min(1024));
    for i in 0..len {
        out.push(convert(get(&value, &Value::Number(i as f64))?)?);
    }
    Ok(out)
}

pub(super) fn to_length(value: &Value) -> JsResult<usize> {
    let n = to_number(value)?;
    if n.is_nan() || n <= 0.0 {
        return Ok(0);
    }
    Ok(n.trunc().min(9_007_199_254_740_991.0) as usize)
}

pub(super) fn make_reflect_object() -> Value {
    let object = Value::object();
    if let Value::Object(storage) = &object {
        let mut storage = storage.borrow_mut();
        storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Reflect".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        type ReflectMethod = fn(&[Value]) -> JsResult<Value>;
        let methods: [(&str, u8, ReflectMethod); 13] = [
            ("apply", 3, |args| {
                let target = argument(args, 0);
                let this_arg = argument(args, 1);
                let arg_list = create_list_from_array_like(argument(args, 2))?;
                target.call_with_receiver(this_arg, &arg_list)
            }),
            ("construct", 2, |args| {
                let target = argument(args, 0);
                if !target.is_constructor() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Reflect.construct target is not a constructor")));
                }
                let arg_list = create_list_from_array_like(argument(args, 1))?;
                let new_target = if args.len() >= 3 {
                    let nt = argument(args, 2);
                    if !nt.is_constructor() {
                        return Err(JsError::Thrown(Value::error("TypeError", "Reflect.construct newTarget is not a constructor")));
                    }
                    nt
                } else {
                    target.clone()
                };
                target.construct_with_target(&new_target, &arg_list)
            }),
            ("defineProperty", 3, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.defineProperty")?;
                let key = property_key(argument(args, 1))?;
                let update = PropertyUpdate::read(argument(args, 2))?;
                try_apply_property_update(&target, key, update).map(Value::Bool)
            }),
            ("deleteProperty", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.deleteProperty")?;
                delete_property(target, argument(args, 1), false)
            }),
            ("get", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.get")?;
                let key = argument(args, 1);
                let receiver = if args.len() >= 3 { argument(args, 2) } else { target.clone() };
                get_with_receiver(&target, &key, &receiver)
            }),
            ("getOwnPropertyDescriptor", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.getOwnPropertyDescriptor")?;
                get_own_property_descriptor(target, argument(args, 1))
            }),
            ("getPrototypeOf", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.getPrototypeOf")?;
                get_prototype_of(target)
            }),
            ("has", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.has")?;
                has_property(argument(args, 1), target)
            }),
            ("isExtensible", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.isExtensible")?;
                is_extensible(&target).map(Value::Bool)
            }),
            ("ownKeys", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.ownKeys")?;
                collect_all_own_keys(&target).map(Value::array)
            }),
            ("preventExtensions", 1, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.preventExtensions")?;
                try_prevent_extensions(&target).map(Value::Bool)
            }),
            ("set", 3, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.set")?;
                let key = property_key(argument(args, 1))?;
                let value = argument(args, 2);
                let receiver = if args.len() >= 4 { argument(args, 3) } else { target.clone() };
                reflect_set(&target, key, value, &receiver)
            }),
            ("setPrototypeOf", 2, |args| {
                let target = require_object_arg(argument(args, 0), "Reflect.setPrototypeOf")?;
                let proto = prototype_value(argument(args, 1))?;
                try_set_prototype_of(&target, proto).map(Value::Bool)
            }),
        ];
        for (name, length, method) in methods {
            storage.insert_hidden(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Value::compiled_function(false, move |_, _, args| method(args))
                    .with_builtin_signature(name, length),
            );
        }
    }
    object
}


pub fn proxy_function() -> Value {
    PROXY_CONSTRUCTOR.with(Clone::clone)
}

pub(super) fn create_proxy(target: Value, handler: Value) -> JsResult<Rc<ProxyData>> {
    if !target.is_object() || !handler.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot create proxy with a non-object as target or handler")));
    }
    let callable = target.is_callable();
    let constructable = target.is_constructor();
    let proxy = Rc::new(ProxyData {
        target: RefCell::new(Some(target)),
        handler: RefCell::new(Some(handler)),
        private_elements: RefCell::default(),
        callable,
        constructable,
    });
    gc::register_proxy(&proxy);
    Ok(proxy)
}

pub(super) fn make_proxy_constructor() -> Value {
    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Constructor Proxy requires 'new'")));
        }
        Ok(Value::Proxy(create_proxy(argument(args, 0), argument(args, 1))?))
    }).with_self_allocating_constructor().with_builtin_signature("Proxy", 2);
    if let Value::Function(function) = &mut ctor {
        Rc::get_mut(function).unwrap().no_prototype = true;
        let mut props = function.properties.borrow_mut();
        props.insert_hidden(
            JsText::Owned(Rc::new("revocable".encode_utf16().collect())),
            Value::compiled_function(false, |_, _, args| {
                let proxy = create_proxy(argument(args, 0), argument(args, 1))?;
                let proxy_revoke = proxy.clone();
                let revoke = Value::compiled_function(false, move |_, _, _| {
                    *proxy_revoke.target.borrow_mut() = None;
                    *proxy_revoke.handler.borrow_mut() = None;
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 0);
                let result = Value::object();
                if let Value::Object(storage) = &result {
                    let mut storage = storage.borrow_mut();
                    storage.insert(JsText::Owned(Rc::new("proxy".encode_utf16().collect())), Value::Proxy(proxy));
                    storage.insert(JsText::Owned(Rc::new("revoke".encode_utf16().collect())), revoke);
                }
                Ok(result)
            }).with_builtin_signature("revocable", 2),
        );
    }
    ctor
}

