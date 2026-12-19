use super::*;

pub fn define_literal_property(target: &Value, key: OwnedPropKey, value: Value, prototype_setter: bool) -> JsResult<()> {
    if prototype_setter && let OwnedPropKey::Text(text) = &key && text.iter().copied().eq("__proto__".encode_utf16()) {
        if value.is_object() || matches!(value, Value::Null) {
            set_prototype_of(target.clone(), value)?;
        }
        return Ok(());
    }
    let Value::Object(object) = target else { unreachable!("object literal target") };
    match key {
        OwnedPropKey::Text(key) => object.borrow_mut().define_data(key, value, PropertyAttributes::default()),
        OwnedPropKey::Symbol(id) => object.borrow_mut().symbols.get_or_insert_with(Default::default)
            .define_data(id, value, PropertyAttributes::default()),
    }
    Ok(())
}


pub fn define_literal_accessor(target: &Value, key: OwnedPropKey, method: Value, getter: bool) {
    let Value::Object(object) = target else { unreachable!("object literal target") };
    let mut storage = object.borrow_mut();
    match key {
        OwnedPropKey::Text(key) => {
            let mut accessor = storage.accessor(&key).cloned().unwrap_or(Accessor {
                getter: Value::Undefined, setter: Value::Undefined,
            });
            if getter {
                accessor.getter = method;
            } else {
                accessor.setter = method;
            }
            storage.define_accessor(key, accessor, PropertyAttributes { writable: false, ..PropertyAttributes::default() });
        }
        OwnedPropKey::Symbol(id) => {
            let symbols = storage.symbols.get_or_insert_with(Default::default);
            let mut accessor = symbols.accessor(id).cloned().unwrap_or(Accessor {
                getter: Value::Undefined, setter: Value::Undefined,
            });
            if getter {
                accessor.getter = method;
            } else {
                accessor.setter = method;
            }
            symbols.define_accessor(id, accessor, PropertyAttributes { writable: false, ..PropertyAttributes::default() });
        }
    }
}


pub fn new_private_name() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_NAME: AtomicU64 = AtomicU64::new(1);
    NEXT_NAME.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn private_element_storage(target: &Value) -> Option<&RefCell<ObjectStorage>> {
    match target {
        Value::Proxy(proxy) => Some(&proxy.private_elements),
        _ => ordinary_storage(target),
    }
}

pub fn define_private_field(target: &Value, id: u64, value: Value) -> JsResult<()> {
    define_private_value(target, id, value, true)
}

pub fn define_private_method(target: &Value, id: u64, value: Value) -> JsResult<()> {
    define_private_value(target, id, value, false)
}

pub(super) fn define_private_value(target: &Value, id: u64, value: Value, writable: bool) -> JsResult<()> {
    if let Some(storage) = private_element_storage(target) {
        let mut storage = storage.borrow_mut();
        let fields = storage.private_fields.get_or_insert_with(Default::default);
        if fields.contains_key(&id) {
            return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private field twice on the same object")));
        }
        fields.insert(id, (value, writable));
        return Ok(());
    }
    if let Value::Array(arr) = target {
        let mut named = arr.0.named.borrow_mut();
        let storage = named.get_or_insert_with(Default::default);
        let fields = storage.private_fields.get_or_insert_with(Default::default);
        if fields.contains_key(&id) {
            return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private field twice on the same object")));
        }
        fields.insert(id, (value, writable));
        return Ok(());
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot set private field on non-object")))
}

pub fn define_private_accessor(target: &Value, id: u64, method: Value, is_getter: bool) -> JsResult<()> {
    let mut apply = |storage: &mut ObjectStorage| -> JsResult<()> {
        if storage.private_fields.as_ref().is_some_and(|f| f.contains_key(&id)) {
            return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private field twice on the same object")));
        }
        let accessors = storage.private_accessors.get_or_insert_with(Default::default);
        let entry = accessors.entry(id).or_insert((None, None));
        if is_getter {
            if entry.0.is_some() {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private getter twice on the same object")));
            }
            entry.0 = Some(method);
        } else {
            if entry.1.is_some() {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot initialize private setter twice on the same object")));
            }
            entry.1 = Some(method);
        }
        Ok(())
    };
    if let Some(storage) = private_element_storage(target) {
        return apply(&mut storage.borrow_mut());
    }
    if let Value::Array(arr) = target {
        let mut named = arr.0.named.borrow_mut();
        return apply(named.get_or_insert_with(Default::default));
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot set private accessor on non-object")))
}

pub fn get_private_field(target: &Value, id: u64) -> JsResult<Value> {
    if let Some(storage) = private_element_storage(target) {
        let s = storage.borrow();
        if let Some((val, _)) = s.private_fields.as_ref().and_then(|f| f.get(&id)).cloned() {
            return Ok(val);
        }
        if let Some((getter, _)) = s.private_accessors.as_ref().and_then(|a| a.get(&id)).cloned() {
            drop(s);
            let Some(g) = getter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a getter")));
            };
            return g.call_with_receiver(target.clone(), &[]);
        }
    }
    if let Value::Array(arr) = target {
        let n = arr.0.named.borrow();
        if let Some((val, _)) = n.as_ref().and_then(|n| n.private_fields.as_ref()).and_then(|f| f.get(&id)).cloned() {
            return Ok(val);
        }
        if let Some((getter, _)) = n.as_ref().and_then(|n| n.private_accessors.as_ref()).and_then(|a| a.get(&id)).cloned() {
            drop(n);
            let Some(g) = getter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a getter")));
            };
            return g.call_with_receiver(target.clone(), &[]);
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot read private member from an object whose class did not declare it")))
}

pub fn set_private_field(target: &Value, id: u64, value: Value) -> JsResult<Value> {
    if let Some(storage) = private_element_storage(target) {
        let mut s = storage.borrow_mut();
        if let Some((slot, writable)) = s.private_fields.as_mut().and_then(|f| f.get_mut(&id)) {
            if !*writable {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot write to a private method")));
            }
            *slot = value.clone();
            return Ok(value);
        }
        if let Some((_, setter)) = s.private_accessors.as_ref().and_then(|a| a.get(&id)).cloned() {
            drop(s);
            let Some(setter) = setter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a setter")));
            };
            setter.call_with_receiver(target.clone(), &[value.clone()])?;
            return Ok(value);
        }
    }
    if let Value::Array(arr) = target {
        let mut n = arr.0.named.borrow_mut();
        if let Some((slot, writable)) = n.as_mut().and_then(|n| n.private_fields.as_mut()).and_then(|f| f.get_mut(&id)) {
            if !*writable {
                return Err(JsError::Thrown(Value::error("TypeError", "Cannot write to a private method")));
            }
            *slot = value.clone();
            return Ok(value);
        }
        if let Some((_, setter)) = n.as_ref().and_then(|n| n.private_accessors.as_ref()).and_then(|a| a.get(&id)).cloned() {
            drop(n);
            let Some(setter) = setter else {
                return Err(JsError::Thrown(Value::error("TypeError", "Private field was defined without a setter")));
            };
            setter.call_with_receiver(target.clone(), &[value.clone()])?;
            return Ok(value);
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "Cannot write private member to an object whose class did not declare it")))
}

pub fn has_private_field(target: &Value, id: u64) -> JsResult<bool> {
    if !target.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot use 'in' operator to search for private field in non-object")));
    }
    if let Some(storage) = private_element_storage(target) {
        let s = storage.borrow();
        return Ok(s.private_fields.as_ref().is_some_and(|f| f.contains_key(&id))
            || s.private_accessors.as_ref().is_some_and(|a| a.contains_key(&id)));
    }
    if let Value::Array(arr) = target {
        let n = arr.0.named.borrow();
        return Ok(n.as_ref().and_then(|n| n.private_fields.as_ref()).is_some_and(|f| f.contains_key(&id))
            || n.as_ref().and_then(|n| n.private_accessors.as_ref()).is_some_and(|a| a.contains_key(&id)));
    }
    Ok(false)
}

pub fn concat_strings(parts: &[Value]) -> JsResult<Value> {
    let mut out = Vec::new();
    for p in parts {
        out.extend_from_slice(&p.primitive_text()?);
    }
    Ok(Value::text(&out))
}

pub fn freeze_array(arr: &Value) -> JsResult<()> {
    let _ = set_integrity_level(arr.clone(), true)?;
    Ok(())
}

pub fn set_template_raw(tmpl: &Value, raw: Value) -> JsResult<()> {
    apply_property_update(tmpl, OwnedPropKey::Text(JsText::Static(RAW_KEY)), PropertyUpdate {
        value: Some(raw),
        ..Default::default()
    })?;
    let _ = set_integrity_level(tmpl.clone(), true)?;
    Ok(())
}

pub fn validate_super_constructor(super_ctor: &Value) -> JsResult<Value> {
    if matches!(super_ctor, Value::Null) {
        return Ok(Value::Null);
    }
    if !super_ctor.is_constructor() {
        return Err(JsError::Thrown(Value::error("TypeError", "Class extends value is not a constructor or null")));
    }
    let proto_parent = get(super_ctor, &Value::static_text(PROTOTYPE_KEY))?;
    if !proto_parent.is_object() && !matches!(proto_parent, Value::Null) {
        return Err(JsError::Thrown(Value::error("TypeError", "Class extends value has non-object prototype")));
    }
    Ok(proto_parent)
}

pub struct DerivedThis {
    pub(super) constructor: Value,
    pub(super) new_target: Value,
    pub(super) receiver: RefCell<Option<Value>>,
    pub(super) init_fields: Rc<dyn Fn(&Value) -> JsResult<()>>,
}

impl DerivedThis {
    pub fn new(
        constructor: Value,
        new_target: Value,
        init_fields: Rc<dyn Fn(&Value) -> JsResult<()>>,
    ) -> Rc<Self> {
        Rc::new(Self { constructor, new_target, receiver: RefCell::new(None), init_fields })
    }

    pub fn super_constructor(&self) -> JsResult<Value> {
        get_prototype_of(self.constructor.clone())
    }

    pub fn construct(&self, super_constructor: Value, args: &[Value]) -> JsResult<Value> {
        let receiver = super_constructor.construct_with_target(&self.new_target, args)?;
        {
            let mut slot = self.receiver.borrow_mut();
            if slot.is_some() {
                return Err(JsError::Thrown(Value::error("ReferenceError", "super constructor may only be called once")));
            }
            *slot = Some(receiver.clone());
        }
        (self.init_fields)(&receiver)?;
        Ok(receiver)
    }

    pub fn get(&self) -> JsResult<Value> {
        self.receiver.borrow().clone().ok_or_else(|| {
            JsError::Thrown(Value::error("ReferenceError", "Must call super constructor in derived class"))
        })
    }

    pub fn finish(&self, value: Value) -> JsResult<Value> {
        if value.is_object() {
            return Ok(value);
        }
        if !matches!(value, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Derived constructor must return an object or undefined")));
        }
        self.get()
    }
}

pub fn class_constructor(
    parent: Option<Value>,
    proto: Value,
    length: usize,
    derived: bool,
    body: impl Fn(Value, Value, Value, &[Value]) -> JsResult<Value> + 'static,
) -> Value {
    let ctor = Value::Function(Rc::new_cyclic(|constructor: &std::rc::Weak<Callable>| {
        let constructor = constructor.clone();
        Callable {
            body: Box::new(move |receiver, new_target, args| {
                body(Value::Function(constructor.upgrade().expect("active class constructor")), receiver, new_target, args)
            }),
            properties: RefCell::default(),
            constructable: true,
            parent: RefCell::new(parent),
            fixed_prototype: true,
            no_prototype: false,
            allocates_receiver: derived,
            generator_kind: None,
            bound_target: None,
            error_realm: None,
        }
    })).with_function_length(length).with_function_name(Value::static_text(&[]));
    if let Value::Function(f) = &ctor {
        f.properties.borrow_mut().define_data(
            JsText::Static(PROTOTYPE_KEY),
            proto.clone(),
            PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
    }
    if let Value::Object(p) = &proto {
        p.borrow_mut().insert_hidden(JsText::Static(CONSTRUCTOR_KEY), ctor.clone());
    }
    ctor
}

pub fn super_get(home_object: &Value, key: &Value, receiver: &Value) -> JsResult<Value> {
    let proto = get_prototype_of(home_object.clone())?;
    get_with_receiver(&proto, key, receiver)
}

pub fn super_set(home_object: &Value, key: &Value, value: Value, receiver: &Value, strict: bool) -> JsResult<Value> {
    let proto = get_prototype_of(home_object.clone())?;
    set_property_with_receiver(&proto, key, value, receiver, strict)
}

pub fn function_name_for_key(key: &OwnedPropKey, prefix: Option<&str>) -> Value {
    let mut units: Vec<u16> = Vec::new();
    if let Some(p) = prefix {
        units.extend(p.encode_utf16());
    }
    match key {
        OwnedPropKey::Text(s) => units.extend_from_slice(s),
        OwnedPropKey::Symbol(id) => {
            if let Some(desc) = symbol_description(*id) {
                units.push(b'[' as u16);
                units.extend_from_slice(&desc);
                units.push(b']' as u16);
            }
        }
    }
    Value::text(&units)
}

pub fn check_static_class_key(key: &OwnedPropKey) -> JsResult<()> {
    if matches!(key, OwnedPropKey::Text(name) if name.as_ref() == PROTOTYPE_KEY) {
        return Err(JsError::Thrown(Value::error("TypeError", "Static class elements cannot be named prototype")));
    }
    Ok(())
}

pub fn define_class_method(target: &Value, key: OwnedPropKey, method: Value, accessor: Option<bool>) -> JsResult<()> {
    let prefix = accessor.map(|getter| if getter { "get " } else { "set " });
    let method = method.with_function_name_for_key(&key, prefix);
    let update = match accessor {
        Some(true) => PropertyUpdate {
            value: None, writable: None, enumerable: Some(false), configurable: Some(true),
            getter: Some(method), setter: None,
        },
        Some(false) => PropertyUpdate {
            value: None, writable: None, enumerable: Some(false), configurable: Some(true),
            getter: None, setter: Some(method),
        },
        None => PropertyUpdate {
            value: Some(method), writable: Some(true), enumerable: Some(false), configurable: Some(true),
            getter: None, setter: None,
        },
    };
    apply_property_update(target, key, update)
}

pub fn define_class_field(target: &Value, key: OwnedPropKey, value: Value) -> JsResult<()> {
    create_data_property_or_throw(target, key, value)
}

