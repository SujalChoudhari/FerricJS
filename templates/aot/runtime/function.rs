use super::*;

thread_local! {
    pub(super) static FUNCTION_INTRINSICS: (Value, Value) = make_function_intrinsics(None);
}

pub(super) type FunctionBody = dyn Fn(Value, Value, &[Value]) -> JsResult<Value>;

pub struct Callable {
    pub(super) body: Box<FunctionBody>,
    pub(super) properties: RefCell<ObjectStorage>,
    pub(super) constructable: bool,
    pub(super) parent: RefCell<Option<Value>>,
    pub(super) fixed_prototype: bool,
    pub(super) no_prototype: bool,
    pub(super) allocates_receiver: bool,
    pub(super) generator_kind: Option<bool>,
    pub(super) bound_target: Option<Value>,
    pub(super) error_realm: Option<ErrorRealm>,
}


impl Callable {
    pub(super) fn set_function_kind_prototype(&mut self, asynchronous: bool, generator: bool) {
        *self.parent.get_mut() = Some(generator::function_kind_prototype(asynchronous, generator));
        if generator {
            self.generator_kind = Some(asynchronous);
            let prototype = generator::generator_prototype(asynchronous);
            self.properties.get_mut().define_data(
                JsText::Static(PROTOTYPE_KEY),
                object_create(prototype).unwrap_or_else(|_| unreachable!()),
                PropertyAttributes { writable: true, enumerable: false, configurable: false },
            );
        }
    }

    pub(super) fn ensure_prototype(self: &Rc<Self>) {
        if self.constructable && !self.no_prototype && self.properties.borrow().get(PROTOTYPE_KEY).is_none() {
            let prototype = Value::object();
            if let Value::Object(storage) = &prototype {
                storage.borrow_mut().insert_hidden(
                    JsText::Static(CONSTRUCTOR_KEY), Value::Function(self.clone()),
                );
            }
            self.properties.borrow_mut().insert_hidden(JsText::Static(PROTOTYPE_KEY), prototype);
        }
    }
}

pub fn function_constructor() -> Value {
    FUNCTION_INTRINSICS.with(|intrinsics| intrinsics.0.clone())
}

pub(super) fn function_prototype() -> Value {
    FUNCTION_INTRINSICS.with(|intrinsics| intrinsics.1.clone())
}

pub(super) fn make_function_intrinsics(error_realm: Option<ErrorRealm>) -> (Value, Value) {
    let prototype = Value::Function(Rc::new(Callable {
        body: Box::new(|_, _, _| Ok(Value::Undefined)),
        properties: RefCell::default(),
        constructable: false,
        parent: RefCell::new(Some(object_prototype())),
        fixed_prototype: false,
        no_prototype: false,
        allocates_receiver: false,
        generator_kind: None,
        bound_target: None,
        error_realm: None,
    })).with_builtin_signature("", 0);
    let mut properties = ObjectStorage::default();
    properties.insert_hidden(JsText::Static(PROTOTYPE_KEY), prototype.clone());
    let function_realm = error_realm.clone();
    let constructor = Value::Function(Rc::new(Callable {
        body: Box::new(move |_, new_target, args| {
            let mut empty_source = true;
            for arg in args {
                let text = to_string(arg.clone())?.primitive_text()?;
                empty_source &= text.iter().all(|&unit| char::from_u32(u32::from(unit)).is_some_and(is_js_whitespace));
            }
            // Multiple parameter strings insert a comma even when each one is empty.
            if !empty_source || args.len() > 2 {
                return Err("runtime-created JavaScript source is outside the native subset".into());
            }
            let mut function = Value::compiled_function(true, |_, _, _| Ok(Value::Undefined))
                .with_builtin_signature("anonymous", 0);
            if let Value::Function(function) = &mut function {
                Rc::get_mut(function).unwrap().error_realm = function_realm.clone();
            }
            if !matches!(new_target, Value::Undefined) {
                let parent = new_target_prototype(&new_target, function_prototype)?;
                set_prototype_of(function.clone(), parent)?;
            }
            Ok(function)
        }),
        properties: RefCell::new(properties),
        constructable: true,
        parent: RefCell::new(Some(prototype.clone())),
        fixed_prototype: true,
        no_prototype: false,
        allocates_receiver: true,
        generator_kind: None,
        bound_target: None,
        error_realm,
    })).with_builtin_signature("Function", 1);
    if let Value::Function(function) = &prototype {
        let mut properties = function.properties.borrow_mut();
        properties.insert_hidden(JsText::Static(CONSTRUCTOR_KEY), constructor.clone());
        let throw_restricted = Value::compiled_function(false, |_, _, _| {
            Err(JsError::Thrown(Value::error("TypeError", "'caller' and 'arguments' may not be accessed on this function")))
        });
        for name in ["caller", "arguments"] {
            properties.define_accessor(
                JsText::Owned(Rc::new(name.encode_utf16().collect())),
                Accessor { getter: throw_restricted.clone(), setter: throw_restricted.clone() },
                PropertyAttributes { writable: false, enumerable: false, configurable: true },
            );
        }
        let call = Value::compiled_function(false, |receiver, _, args| {
            let (this, rest) = args.split_first().unwrap_or((&Value::Undefined, &[]));
            receiver.call_with_receiver(this.clone(), rest)
        }).with_builtin_signature("call", 1);
        properties.insert_hidden(JsText::Static(&[99, 97, 108, 108]), call);
        let apply = Value::compiled_function(false, |receiver, _, args| {
            if !receiver.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "apply requires a callable receiver")));
            }
            let this = args.first().cloned().unwrap_or(Value::Undefined);
            let supplied = args.get(1).cloned().unwrap_or(Value::Undefined);
            if matches!(supplied, Value::Undefined | Value::Null) {
                return receiver.call_with_receiver(this, &[]);
            }
            if !supplied.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "apply arguments must be an object")));
            }
            let length = to_length(&get(&supplied, &Value::static_text(LENGTH_KEY))?)? as usize;
            let mut values = Vec::new();
            values.try_reserve_exact(length).map_err(|_| JsError::Thrown(Value::error("RangeError", "too many apply arguments")))?;
            for index in 0..length {
                values.push(get(&supplied, &Value::Number(index as f64))?);
            }
            receiver.call_with_receiver(this, &values)
        }).with_builtin_signature("apply", 2);
        properties.insert_hidden(JsText::Static(&[97, 112, 112, 108, 121]), apply);
        let bind = Value::compiled_function(false, |receiver, _, args| {
            if !receiver.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Bind must be called on a function")));
            }
            let bound_this = args.first().cloned().unwrap_or(Value::Undefined);
            let bound_args: Vec<Value> = args.get(1..).unwrap_or(&[]).to_vec();
            let constructable = receiver.is_constructor();
            let target_len = get(&receiver, &Value::static_text(LENGTH_KEY))?
                .number().ok().map_or(0usize, |n| if n.is_nan() || n <= 0.0 { 0 } else { n.trunc() as usize });
            let bound_len = target_len.saturating_sub(bound_args.len());
            let target_name = match get(&receiver, &Value::static_text(NAME_KEY))? {
                Value::Text(t) => String::from_utf16_lossy(&t),
                _ => String::new(),
            };
            let parent = get_prototype_of(receiver.clone())?;
            let target_val = receiver.clone();
            let bound = Value::Function(Rc::new(Callable {
                body: Box::new(move |_, new_target, call_args| {
                    let mut combined = Vec::with_capacity(bound_args.len() + call_args.len());
                    combined.extend_from_slice(&bound_args);
                    combined.extend_from_slice(call_args);
                    if matches!(new_target, Value::Undefined) {
                        target_val.clone().call_with_receiver(bound_this.clone(), &combined)
                    } else {
                        target_val.clone().construct_with_target(&new_target, &combined)
                    }
                }),
                properties: RefCell::default(),
                constructable,
                parent: RefCell::new(Some(parent)),
                fixed_prototype: false,
                no_prototype: true,
                allocates_receiver: false,
                generator_kind: None,
                bound_target: Some(receiver),
                error_realm: None,
            }));
            Ok(bound
                .with_function_length(bound_len)
                .with_function_name(Value::text_vec(format!("bound {target_name}").encode_utf16().collect())))
        }).with_builtin_signature("bind", 1);
        properties.insert_hidden(JsText::Owned(Rc::new("bind".encode_utf16().collect())), bind);
        let to_string_fn = Value::compiled_function(false, |receiver, _, _| {
            if !receiver.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Function.prototype.toString requires that 'this' be a Function")));
            }
            Ok(Value::text_vec("function () { [native code] }".encode_utf16().collect()))
        }).with_builtin_signature("toString", 0);
        properties.insert_hidden(JsText::Owned(Rc::new("toString".encode_utf16().collect())), to_string_fn);
        let has_instance = Value::compiled_function(false, |receiver, _, args| {
            ordinary_has_instance(&receiver, argument(args, 0))
        }).with_builtin_signature("[Symbol.hasInstance]", 1);
        properties.symbols.get_or_insert_with(Default::default).define_data(
            SYM_HAS_INSTANCE,
            has_instance,
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    (constructor, prototype)
}

