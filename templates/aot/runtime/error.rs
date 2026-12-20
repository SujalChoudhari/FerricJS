use super::*;

thread_local! {
    pub(super) static ERROR_INTRINSICS: HashMap<&'static str, Value> = make_error_intrinsics().0;
}

pub fn error_constructor(name: &'static str) -> Value {
    match name {
        "AggregateError" => date::aggregate_error_constructor(),
        "SuppressedError" => date::suppressed_error_constructor(),
        _ => ERROR_INTRINSICS.with(|intrinsics| intrinsics[name].clone()),
    }
}

pub(super) const ERROR_NAMES: [&str; 7] = ["Error", "EvalError", "RangeError", "ReferenceError", "SyntaxError", "TypeError", "URIError"];

pub(super) type ErrorRealm = Rc<HashMap<&'static str, Value>>;

pub(super) fn function_error_realm(mut constructor: Value) -> JsResult<Option<ErrorRealm>> {
    loop {
        constructor = match constructor {
            Value::Proxy(proxy) => proxy.parts()?.0,
            Value::Function(function) => match &function.bound_target {
                Some(target) => target.clone(),
                None => return Ok(function.error_realm.clone()),
            },
            _ => return Ok(None),
        };
    }
}

pub(super) fn make_error_intrinsics() -> (HashMap<&'static str, Value>, ErrorRealm) {
    let mut intrinsics = HashMap::new();
    let mut prototypes = HashMap::new();
    for name in ERROR_NAMES {
        let parent = prototypes.get("Error").cloned().unwrap_or_else(object_prototype);
        let prototype = Rc::new(RefCell::new(ObjectStorage { prototype: Some(parent), ..ObjectStorage::default() }));
        prototypes.insert(name, Value::Object(prototype));
    }
    let realm = Rc::new(prototypes);
    for name in ERROR_NAMES {
        install_one_error_ctor(name, &mut intrinsics, &realm);
    }
    (intrinsics, realm)
}

pub(super) fn create_error(name: &'static str, message: Option<Value>, cause: Option<Value>) -> Value {
    create_error_with_prototype(name, error_prototype(name), message, cause)
}

pub(super) fn error_prototype(name: &'static str) -> Value {
    let Value::Function(constructor) = error_constructor(name) else { unreachable!() };
    let prototype = constructor.properties.borrow().get(PROTOTYPE_KEY).cloned();
    prototype.expect("error intrinsics require their original prototype")
}

pub(super) fn create_error_with_prototype(name: &str, prototype: Value, message: Option<Value>, cause: Option<Value>) -> Value {
    let mut storage = ObjectStorage { prototype: Some(prototype), ..ObjectStorage::default() };
    let mut stack: Vec<u16> = name.encode_utf16().collect();
    if let Some(message) = message {
        if let Value::Text(text) = &message && !text.is_empty() {
            stack.extend([b':' as u16, b' ' as u16]);
            stack.extend_from_slice(text);
        }
        storage.insert_hidden(JsText::Static(MESSAGE_KEY), message);
    }
    storage.error_stack = Some(JsText::Owned(Rc::new(stack)));
    if let Some(cause) = cause {
        storage.insert_hidden(JsText::Static(CAUSE_KEY), cause);
    }
    Value::Error(Rc::new(RefCell::new(storage)))
}

pub(super) fn error_to_string(receiver: Value) -> JsResult<Value> {
    if !receiver.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Error.prototype.toString requires an object")));
    }
    let name = get(&receiver, &Value::static_text(NAME_KEY))?;
    let name = if matches!(name, Value::Undefined) {
        "Error".encode_utf16().collect()
    } else {
        to_string(name)?.primitive_text()?
    };
    let message = get(&receiver, &Value::static_text(MESSAGE_KEY))?;
    let message = if matches!(message, Value::Undefined) {
        Vec::new()
    } else {
        to_string(message)?.primitive_text()?
    };
    let mut text = name;
    if !text.is_empty() && !message.is_empty() {
        text.extend([58, 32]);
    }
    text.extend(message);
    Ok(Value::text_vec(text))
}


fn install_one_error_ctor(
    name: &'static str,
    intrinsics: &mut HashMap<&'static str, Value>,
    realm: &Rc<HashMap<&'static str, Value>>,
) {
        let default_prototype = realm[name].clone();
        let Value::Object(prototype) = default_prototype.clone() else { unreachable!() };
        let body = move |_: Value, new_target: Value, args: &[Value]| {
            let prototype = if matches!(new_target, Value::Undefined) {
                default_prototype.clone()
            } else {
                let candidate = get(&new_target, &Value::static_text(PROTOTYPE_KEY))?;
                if candidate.is_object() {
                    candidate
                } else {
                    match function_error_realm(new_target)? {
                        Some(realm) => realm[name].clone(),
                        None => error_prototype(name),
                    }
                }
            };
            let message = match args.first() {
                None | Some(Value::Undefined) => None,
                Some(message) => Some(to_string(message.clone())?),
            };
            let cause = if let Some(options) = args.get(1).filter(|value| value.is_object())
                && has_property(Value::static_text(CAUSE_KEY), options.clone())?.truthy()
            {
                Some(get(options, &Value::static_text(CAUSE_KEY))?)
            } else {
                None
            };
            Ok(create_error_with_prototype(name, prototype, message, cause))
        };
        let mut properties = ObjectStorage::default();
        let name_value = Value::text_vec(name.encode_utf16().collect());
        properties.insert_hidden(JsText::Static(NAME_KEY), name_value.clone());
        properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), Value::Object(prototype.clone()));
        properties.insert_hidden(JsText::Static(&[108, 101, 110, 103, 116, 104]), Value::Number(1.0));
        if name == "Error" {
            properties.insert_hidden(JsText::Static(&[105, 115, 69, 114, 114, 111, 114]),
                Value::function(|args| Ok(Value::Bool(matches!(args.first(), Some(Value::Error(_))))))
                    .with_builtin_signature("isError", 1));
        }
        let constructor = Value::Function(Rc::new(Callable {
            body: Box::new(body),
            properties: RefCell::new(properties),
            constructable: true,
            parent: RefCell::new(intrinsics.get("Error").cloned()),
            fixed_prototype: true,
            no_prototype: false,
            allocates_receiver: true,
            generator_kind: None,
            bound_target: None,
            error_realm: Some(realm.clone()),
        }));
        {
            let mut storage = prototype.borrow_mut();
            storage.insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
            storage.insert_hidden(JsText::Static(NAME_KEY), name_value);
            storage.insert_hidden(JsText::Static(MESSAGE_KEY), Value::static_text(&[]));
            if name == "Error" {
                let home = Value::Object(prototype.clone());
                let type_error_prototype = realm["TypeError"].clone();
                storage.insert_hidden(JsText::Static(TOSTRING_KEY),
                    Value::compiled_function(false, |receiver, _, _| error_to_string(receiver))
                        .with_builtin_signature("toString", 0));
                install_error_stack_accessor(&mut storage, home, type_error_prototype);
            }
        }
        intrinsics.insert(name, constructor);
}

fn install_error_stack_accessor(storage: &mut ObjectStorage, home: Value, type_error_prototype: Value) {
    storage.define_accessor(
        JsText::Static(STACK_KEY),
        Accessor {
            getter: Value::compiled_function(false, |receiver, _, _| {
                if !receiver.is_object() {
                    return Err(JsError::Thrown(Value::error("TypeError", "Error.prototype.stack requires an object")));
                }
                Ok(match receiver {
                    Value::Error(error) => error.borrow().error_stack.clone().map_or(Value::Undefined, Value::Text),
                    _ => Value::Undefined,
                })
            }).with_builtin_signature("get stack", 0),
            setter: Value::compiled_function(false, move |receiver, _, args| {
                let type_error = |message: &str| JsError::Thrown(create_error_with_prototype(
                    "TypeError", type_error_prototype.clone(),
                    Some(Value::text_vec(message.encode_utf16().collect())), None,
                ));
                let value = argument(args, 0);
                if !receiver.is_object() || !matches!(value, Value::Text(_)) {
                    return Err(type_error("Error.prototype.stack requires an object receiver and a string value"));
                }
                if same_value(&receiver, &home) {
                    return Err(type_error("Cannot assign to Error.prototype.stack"));
                }
                if own_property(&receiver, STACK_KEY)?.is_some() {
                    set_property(&receiver, &Value::static_text(STACK_KEY), value, true)?;
                } else {
                    create_data_property_or_throw(&receiver, OwnedPropKey::Text(JsText::Static(STACK_KEY)), value)?;
                }
                Ok(Value::Undefined)
            }).with_builtin_signature("set stack", 1),
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
}
