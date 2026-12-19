use super::*;

#[derive(Clone, Eq)]
pub enum JsText {
    Static(&'static [u16]),
    Owned(Rc<Vec<u16>>),
    Slice(Rc<Vec<u16>>, u32, u32),
}

impl JsText {
    #[inline]
    pub fn slice_range(&self, start: usize, end: usize) -> Self {
        match self {
            Self::Static(s) => Self::Static(&s[start..end]),
            Self::Owned(r) if u32::try_from(end).is_ok() => {
                Self::Slice(Rc::clone(r), start as u32, end as u32)
            }
            Self::Slice(r, base, _) => {
                let b = *base as usize;
                Self::Slice(Rc::clone(r), (b + start) as u32, (b + end) as u32)
            }
            _ => Self::Owned(Rc::new(self[start..end].to_vec())),
        }
    }
}

impl Deref for JsText {
    type Target = [u16];
    #[inline]
    fn deref(&self) -> &[u16] {
        match self {
            Self::Static(s) => s,
            Self::Owned(r) => r,
            Self::Slice(r, s, e) => &r[*s as usize..*e as usize],
        }
    }
}

impl std::borrow::Borrow<[u16]> for JsText {
    #[inline]
    fn borrow(&self) -> &[u16] {
        self
    }
}

impl PartialEq for JsText {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.deref() == other.deref()
    }
}

impl Hash for JsText {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.deref().hash(state);
    }
}

#[derive(Clone)]
pub enum Value {
    Undefined,
    Hole,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(Rc<num_bigint::BigInt>),
    Text(JsText),
    Symbol(u64),
    Array(ArrayHandle),
    Object(ObjectHandle),
    Function(Rc<Callable>),
    Error(ObjectHandle),
    Namespace(Rc<Vec<(JsText, Binding)>>),
    Promise(promise::PromiseHandle),
    ArrayBuffer(ArrayBufferHandle),
    TypedArray(TypedArrayHandle),
    DataView(DataViewHandle),
    Proxy(Rc<ProxyData>),
    Map(Rc<RefCell<collections::MapData>>),
    Set(Rc<RefCell<collections::SetData>>),
    WeakMap(Rc<RefCell<collections::WeakMapData>>),
    WeakSet(Rc<RefCell<collections::WeakSetData>>),
    WeakRef(Rc<collections::WeakRefData>),
    FinalizationRegistry(Rc<collections::FinalizationRegistryData>),
    RegExp(Rc<regexp::RegExpData>),
    Date(Rc<date::DateData>),
    Temporal(Rc<temporal::TemporalData>),
}

pub struct ProxyData {
    pub(super) target: RefCell<Option<Value>>,
    pub(super) handler: RefCell<Option<Value>>,
    pub(super) private_elements: RefCell<ObjectStorage>,
    pub callable: bool,
    pub constructable: bool,
}

impl ProxyData {
    pub(super) fn parts(&self) -> JsResult<(Value, Value)> {
        match (self.target.borrow().as_ref(), self.handler.borrow().as_ref()) {
            (Some(t), Some(h)) => Ok((t.clone(), h.clone())),
            _ => Err(JsError::Thrown(Value::error("TypeError", "Cannot perform operation on a revoked Proxy"))),
        }
    }

    pub(super) fn trap(&self, name: &str) -> JsResult<(Value, Value, Option<Value>)> {
        let (target, handler) = self.parts()?;
        let trap_val = get(&handler, &Value::text_vec(name.encode_utf16().collect()))?;
        if matches!(trap_val, Value::Undefined | Value::Null) {
            return Ok((target, handler, None));
        }
        if !trap_val.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Proxy trap {name} is not callable"))));
        }
        Ok((target, handler, Some(trap_val)))
    }
}

impl Value {
    pub fn type_of(&self) -> Self {
        let name = match self {
            Self::Undefined | Self::Hole => "undefined",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::BigInt(_) => "bigint",
            Self::Text(_) => "string",
            Self::Symbol(_) => "symbol",
            Self::Function(_) => "function",
            Self::Proxy(p) if p.callable => "function",
            _ => "object",
        };
        Self::text_vec(name.encode_utf16().collect())
    }

    pub fn namespace(exports: Vec<(JsText, Binding)>) -> Self {
        Self::Namespace(Rc::new(exports))
    }

    pub fn error(name: &'static str, message: impl Into<String>) -> Self {
        create_error(name, Some(Self::text_vec(message.into().encode_utf16().collect())), None)
    }

    pub fn function(body: impl Fn(&[Value]) -> JsResult<Value> + 'static) -> Self {
        Self::compiled_function(false, move |_, _, args| body(args))
    }

    pub fn compiled_function(
        constructable: bool,
        body: impl Fn(Value, Value, &[Value]) -> JsResult<Value> + 'static,
    ) -> Self {
        Self::Function(Rc::new(Self::compiled_callable(constructable, Box::new(body))))
    }

    pub fn compiled_function_with_callee(
        constructable: bool,
        length: usize,
        asynchronous: bool,
        generator: bool,
        body: impl Fn(Value, Value, Value, &[Value]) -> JsResult<Value> + 'static,
    ) -> Self {
        Self::Function(Rc::new_cyclic(|callee: &std::rc::Weak<Callable>| {
            let callee = callee.clone();
            let mut callable = Self::compiled_callable(constructable, Box::new(move |receiver, new_target, args| {
                body(Self::Function(callee.upgrade().expect("active function")), receiver, new_target, args)
            }));
            callable.properties.get_mut().insert_read_only(JsText::Static(LENGTH_KEY), Self::Number(length as f64));
            if asynchronous || generator {
                callable.set_function_kind_prototype(asynchronous, generator);
            }
            callable
        }))
    }

    pub(super) fn compiled_callable(constructable: bool, body: Box<FunctionBody>) -> Callable {
        Callable {
            body,
            properties: RefCell::default(),
            constructable,
            parent: RefCell::new(None),
            fixed_prototype: false,
            no_prototype: false,
            allocates_receiver: false,
            generator_kind: None,
            bound_target: None,
            error_realm: None,
        }
    }

    pub fn with_function_kind_prototype(self, asynchronous: bool, generator: bool) -> Self {
        let Self::Function(mut function) = self else { unreachable!() };
        let callable = Rc::get_mut(&mut function).unwrap();
        callable.set_function_kind_prototype(asynchronous, generator);
        Self::Function(function)
    }

    pub(super) fn with_self_allocating_constructor(self) -> Self {
        let Self::Function(mut function) = self else { unreachable!() };
        Rc::get_mut(&mut function).unwrap().allocates_receiver = true;
        Self::Function(function)
    }

    pub(super) fn with_builtin_signature(self, name: &str, length: u8) -> Self {
        if let Self::Function(function) = &self {
            let mut properties = function.properties.borrow_mut();
            properties.insert_read_only(JsText::Static(LENGTH_KEY), Self::Number(f64::from(length)));
            properties.insert_read_only(JsText::Static(NAME_KEY), Self::text_vec(name.encode_utf16().collect()));
        }
        self
    }

    pub fn with_function_name(self, name: Value) -> Self {
        if let Self::Function(function) = &self {
            function.properties.borrow_mut().insert_read_only(JsText::Static(NAME_KEY), name);
        }
        self
    }

    pub fn with_function_name_for_key(self, key: &OwnedPropKey, prefix: Option<&str>) -> Self {
        self.with_function_name(function_name_for_key(key, prefix))
    }

    pub fn with_function_length(self, length: usize) -> Self {
        if let Self::Function(function) = &self {
            function.properties.borrow_mut().insert_read_only(JsText::Static(LENGTH_KEY), Self::Number(length as f64));
        }
        self
    }

    pub fn call(self, args: &[Value]) -> JsResult<Value> {
        self.call_with_receiver(Self::Undefined, args)
    }

    pub fn is_callable(&self) -> bool {
        matches!(self, Self::Function(_)) || matches!(self, Self::Proxy(p) if p.callable)
    }

    pub fn is_constructor(&self) -> bool {
        matches!(self, Self::Function(f) if f.constructable)
            || matches!(self, Self::Proxy(p) if p.constructable)
    }

    pub fn call_with_receiver(self, receiver: Self, args: &[Value]) -> JsResult<Value> {
        match self {
            Self::Function(function) => {
                let result = (function.body)(receiver, Self::Undefined, args)?;
                if let Some(asynchronous) = function.generator_kind
                    && let Self::Object(storage) = &result
                {
                    let properties = function.properties.borrow();
                    let prototype = properties.get(PROTOTYPE_KEY).filter(|value| value.is_object());
                    storage.borrow_mut().prototype =
                        Some(prototype.cloned().unwrap_or_else(|| generator::generator_prototype(asynchronous)));
                }
                Ok(result)
            }
            Self::Proxy(proxy) => {
                if !proxy.callable {
                    return Err(JsError::Thrown(Self::error("TypeError", "Proxy target is not callable")));
                }
                let (target, handler, trap) = proxy.trap("apply")?;
                if let Some(trap) = trap {
                    trap.call_with_receiver(handler, &[target, receiver, Value::array(args.to_vec())])
                } else {
                    target.call_with_receiver(receiver, args)
                }
            }
            _ => Err(JsError::Thrown(Self::error("TypeError", "value is not a function"))),
        }
    }

    pub fn construct(self, args: &[Value]) -> JsResult<Value> {
        let new_target = self.clone();
        self.construct_with_target(&new_target, args)
    }

    pub fn construct_with_target(self, new_target: &Value, args: &[Value]) -> JsResult<Value> {
        if let Self::Proxy(proxy) = &self {
            if !proxy.constructable {
                return Err(JsError::Thrown(Self::error("TypeError", "Proxy target is not a constructor")));
            }
            let (target, handler, trap) = proxy.trap("construct")?;
            if let Some(trap) = trap {
                let result = trap.call_with_receiver(handler, &[target, Value::array(args.to_vec()), new_target.clone()])?;
                if !result.is_object() {
                    return Err(JsError::Thrown(Self::error("TypeError", "Proxy construct trap must return an object")));
                }
                return Ok(result);
            }
            return target.construct_with_target(new_target, args);
        }
        let Self::Function(function) = &self else {
            return Err(JsError::Thrown(Self::error("TypeError", "value is not a constructor")));
        };
        if !function.constructable {
            return Err(JsError::Thrown(Self::error("TypeError", "value is not a constructor")));
        }
        if let Some(target) = &function.bound_target {
            let new_target = if same_value(&self, new_target) { target } else { new_target };
            return (function.body)(Self::Undefined, new_target.clone(), args);
        }
        // These constructors validate arguments before reading newTarget.prototype.
        if function.allocates_receiver || self.equals(&promise::promise_function()) {
            return (function.body)(Self::Undefined, new_target.clone(), args);
        }
        let prototype = get(new_target, &Self::static_text(PROTOTYPE_KEY))?;
        let receiver = if prototype.is_object() {
            object_create(prototype)?
        } else {
            Self::object()
        };
        let result = (function.body)(receiver.clone(), new_target.clone(), args)?;
        Ok(if result.is_object() { result } else { receiver })
    }

    pub(super) fn is_object(&self) -> bool {
        matches!(self, Self::Array(_) | Self::Object(_) | Self::Function(_) |
            Self::Error(_) | Self::Namespace(_) | Self::Promise(_) |
            Self::ArrayBuffer(_) | Self::TypedArray(_) | Self::DataView(_) | Self::Proxy(_) |
            Self::Map(_) | Self::Set(_) | Self::WeakMap(_) | Self::WeakSet(_) |
            Self::WeakRef(_) | Self::FinalizationRegistry(_) | Self::RegExp(_) | Self::Date(_) | Self::Temporal(_))
    }

    pub(crate) fn trace_gc(&self, out: &mut Vec<usize>) {
        // Only count direct references to nodes registered with the collector.
        // References owned by untracked values contribute to strong_count as
        // external references. Following them here can count the same edge
        // multiple times or recurse through Function.prototype.constructor.
        match self {
            Self::Object(o) | Self::Error(o) => out.push(Rc::as_ptr(o) as usize),
            Self::Array(a) => out.push(Rc::as_ptr(&a.0) as usize),
            Self::Proxy(p) => out.push(Rc::as_ptr(p) as usize),
            Self::Map(m) => out.push(Rc::as_ptr(m) as usize),
            Self::Set(s) => out.push(Rc::as_ptr(s) as usize),
            _ => {}
        }
    }

    #[inline]
    pub fn static_text(text: &'static [u16]) -> Self {
        Self::Text(JsText::Static(text))
    }

    #[inline]
    pub fn text(text: &[u16]) -> Self {
        Self::Text(JsText::Owned(Rc::new(text.to_vec())))
    }

    #[inline]
    pub fn text_vec(text: Vec<u16>) -> Self {
        Self::Text(JsText::Owned(Rc::new(text)))
    }

    pub fn array(items: Vec<Self>) -> Self {
        Self::Array(ArrayHandle::new(ArrayStorage::General(items)))
    }

    pub fn array_handle(self) -> JsResult<ArrayHandle> {
        match self {
            Self::Array(array) => Ok(array),
            _ => Err("expected array".into()),
        }
    }

    pub fn object() -> Self {
        let obj = OBJECT_INTRINSICS.with(|(prototype, _)| Rc::new(RefCell::new(ObjectStorage {
            prototype: Some(Value::Object(prototype.clone())),
            ..ObjectStorage::default()
        })));
        gc::register_object(&obj);
        Self::Object(obj)
    }

    pub fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Hole | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::BigInt(value) => !num_bigint::BigInt::eq(value, &num_bigint::BigInt::from(0)),
            Self::Text(value) => !value.is_empty(),
            _ => true,
        }
    }

    pub(super) fn primitive_text_into(&self, out: &mut Vec<u16>) -> JsResult<()> {
        match self {
            Self::Undefined | Self::Hole => out.extend("undefined".encode_utf16()),
            Self::Null => out.extend("null".encode_utf16()),
            Self::Bool(true) => out.extend("true".encode_utf16()),
            Self::Bool(false) => out.extend("false".encode_utf16()),
            Self::Number(value) => {
                let v = *value;
                if v >= 0.0 && v < 100.0 {
                    let iv = v as u32;
                    if f64::from(iv) == v {
                        if iv < 10 {
                            out.push(u16::from(b'0' + iv as u8));
                        } else {
                            out.push(u16::from(b'0' + (iv / 10) as u8));
                            out.push(u16::from(b'0' + (iv % 10) as u8));
                        }
                        return Ok(());
                    }
                }
                let mut buf = ryu_js::Buffer::new();
                out.extend(buf.format(v).bytes().map(u16::from));
            }
            Self::BigInt(value) => out.extend(value.to_string().encode_utf16()),
            Self::Text(value) => out.extend_from_slice(value),
            Self::Symbol(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert a Symbol value to a string"))),
            Self::Object(object) if object.borrow().boxed_primitive.is_some() =>
                object.borrow().boxed_primitive.as_ref().unwrap().primitive_text_into(out)?,
            _ => return Err("object-to-primitive conversion is outside the native subset".into()),
        }
        Ok(())
    }

    pub(super) fn primitive_text(&self) -> JsResult<Vec<u16>> {
        if let Self::Text(value) = self {
            return Ok(value.to_vec());
        }
        let mut out = Vec::with_capacity(16);
        self.primitive_text_into(&mut out)?;
        Ok(out)
    }

    pub(super) fn key_rc(self) -> JsResult<JsText> {
        if let Self::Text(value) = self {
            return Ok(value);
        }
        Ok(JsText::Owned(Rc::new(self.primitive_text()?)))
    }

    pub fn number(&self) -> JsResult<f64> {
        Ok(match self {
            Self::Number(value) => *value,
            Self::Undefined | Self::Hole => f64::NAN,
            Self::Null => 0.0,
            Self::Bool(value) => u8::from(*value).into(),
            Self::Text(value) => parse_utf16_int_fast(value)
                .unwrap_or_else(|| parse_number(&String::from_utf16_lossy(value))),
            Self::BigInt(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert a BigInt value to a number"))),
            Self::Symbol(_) => return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert a Symbol value to a number"))),
            // ToPrimitive rejects object results, including boxed primitives.
            _ => return to_primitive(self.clone(), Some("number"))?.number(),
        })
    }

    pub fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::BigInt(a), Self::BigInt(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(&a.0, &b.0),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            (Self::Function(a), Self::Function(b)) => Rc::ptr_eq(a, b),
            (Self::Error(a), Self::Error(b)) => Rc::ptr_eq(a, b),
            (Self::Namespace(a), Self::Namespace(b)) => Rc::ptr_eq(a, b),
            (Self::Promise(a), Self::Promise(b)) => a.same(b),
            (Self::ArrayBuffer(a), Self::ArrayBuffer(b)) => Rc::ptr_eq(a, b),
            (Self::TypedArray(a), Self::TypedArray(b)) => Rc::ptr_eq(a, b),
            (Self::DataView(a), Self::DataView(b)) => Rc::ptr_eq(a, b),
            (Self::Proxy(a), Self::Proxy(b)) => Rc::ptr_eq(a, b),
            (Self::Map(a), Self::Map(b)) => Rc::ptr_eq(a, b),
            (Self::Set(a), Self::Set(b)) => Rc::ptr_eq(a, b),
            (Self::WeakMap(a), Self::WeakMap(b)) => Rc::ptr_eq(a, b),
            (Self::WeakSet(a), Self::WeakSet(b)) => Rc::ptr_eq(a, b),
            (Self::WeakRef(a), Self::WeakRef(b)) => Rc::ptr_eq(a, b),
            (Self::FinalizationRegistry(a), Self::FinalizationRegistry(b)) => Rc::ptr_eq(a, b),
            (Self::RegExp(a), Self::RegExp(b)) => Rc::ptr_eq(a, b),
            (Self::Date(a), Self::Date(b)) => Rc::ptr_eq(a, b),
            (Self::Temporal(a), Self::Temporal(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    pub(super) fn materialize(self) -> Self {
        if matches!(self, Self::Hole) {
            Self::Undefined
        } else {
            self
        }
    }
}

pub(super) fn new_target_prototype(new_target: &Value, default: impl FnOnce() -> Value) -> JsResult<Value> {
    let prototype = get(new_target, &Value::static_text(PROTOTYPE_KEY))?;
    Ok(if prototype.is_object() { prototype } else { default() })
}


pub(super) fn object_receiver(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Null | Value::Undefined) {
        return Err(JsError::Thrown(Value::error("TypeError", "cannot convert null or undefined to an object")));
    }
    Ok(sloppy_receiver(value))
}

pub fn sloppy_receiver(value: Value) -> Value {
    match value {
        Value::Undefined | Value::Null => global_this(),
        Value::Bool(_) | Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_) => {
            let prototype = primitive_prototype(&value);
            Value::Object(Rc::new(RefCell::new(ObjectStorage {
                prototype,
                boxed_primitive: Some(value),
                ..ObjectStorage::default()
            })))
        }
        _ => value,
    }
}

#[inline]

pub fn compare(
    left: &Value,
    right: &Value,
    predicate: impl FnOnce(std::cmp::Ordering) -> bool,
) -> JsResult<Value> {
    let ordering = match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(b),
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
        (Value::BigInt(a), Value::Number(b)) => compare_bigint_f64(a, *b),
        (Value::Number(a), Value::BigInt(b)) => compare_bigint_f64(b, *a).map(|o| o.reverse()),
        _ => {
            let l = to_primitive(left.clone(), Some("number"))?;
            let r = to_primitive(right.clone(), Some("number"))?;
            match (&l, &r) {
                (Value::Text(a), Value::Text(b)) => Some(a.cmp(b)),
                (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
                (Value::BigInt(a), _) => compare_bigint_f64(a, r.number()?),
                (_, Value::BigInt(b)) => compare_bigint_f64(b, l.number()?).map(|o| o.reverse()),
                _ => l.number()?.partial_cmp(&r.number()?),
            }
        }
    };
    Ok(Value::Bool(ordering.is_some_and(predicate)))
}

pub(super) fn compare_bigint_f64(a: &num_bigint::BigInt, b: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if b.is_nan() {
        return None;
    }
    if b == f64::INFINITY {
        return Some(Ordering::Less);
    }
    if b == f64::NEG_INFINITY {
        return Some(Ordering::Greater);
    }
    let truncated = b.trunc();
    let b_int = num_bigint::BigInt::from(truncated as i128);
    // For very large finite f64 beyond i128::MAX/MIN:
    let cmp_int = if truncated.abs() >= 1.7e38 {
        if truncated.is_sign_positive() { Ordering::Less } else { Ordering::Greater }
    } else {
        a.cmp(&b_int)
    };
    if cmp_int != Ordering::Equal {
        return Some(cmp_int);
    }
    let frac = b - truncated;
    if frac > 0.0 {
        Some(Ordering::Less)
    } else if frac < 0.0 {
        Some(Ordering::Greater)
    } else {
        Some(Ordering::Equal)
    }
}


pub(super) fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) =>
            left.to_bits() == right.to_bits() || left.is_nan() && right.is_nan(),
        _ => left.equals(right),
    }
}

pub fn loose_equal(left: &Value, right: &Value) -> JsResult<bool> {
    if std::mem::discriminant(left) == std::mem::discriminant(right) {
        return Ok(left.equals(right));
    }
    match (left, right) {
        (Value::Undefined | Value::Hole, Value::Null | Value::Undefined | Value::Hole)
        | (Value::Null, Value::Undefined | Value::Hole) => Ok(true),
        (Value::Number(number), text @ Value::Text(_))
        | (text @ Value::Text(_), Value::Number(number)) => Ok(*number == text.number()?),
        (Value::BigInt(a), Value::Number(b)) | (Value::Number(b), Value::BigInt(a)) => {
            Ok(compare_bigint_f64(a, *b) == Some(std::cmp::Ordering::Equal))
        }
        (Value::BigInt(a), Value::Text(t)) | (Value::Text(t), Value::BigInt(a)) => {
            Ok(parse_bigint_str(&String::from_utf16_lossy(t)).is_some_and(|b| **a == b))
        }
        (Value::Bool(value), right) => loose_equal(&Value::Number(f64::from(u8::from(*value))), right),
        (left, Value::Bool(value)) => loose_equal(left, &Value::Number(f64::from(u8::from(*value)))),
        (object, primitive @ (Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_))) if object.is_object() =>
            loose_equal(&to_primitive(object.clone(), None)?, primitive),
        (primitive @ (Value::Number(_) | Value::BigInt(_) | Value::Text(_) | Value::Symbol(_)), object) if object.is_object() =>
            loose_equal(primitive, &to_primitive(object.clone(), None)?),
        _ => Ok(false),
    }
}


pub(super) fn numeric_from_primitive(value: Value) -> JsResult<Value> {
    match value {
        Value::BigInt(_) | Value::Number(_) => Ok(value),
        _ => Ok(Value::Number(value.number()?)),
    }
}

pub(super) fn to_numeric(value: Value) -> JsResult<Value> {
    numeric_from_primitive(to_primitive(value, Some("number"))?)
}

#[inline]
pub fn to_number(value: &Value) -> JsResult<f64> {
    value.number()
}

pub fn to_primitive(value: Value, hint: Option<&str>) -> JsResult<Value> {
    if !value.is_object() {
        return Ok(value);
    }
    let exotic = get(&value, &Value::Symbol(SYM_TO_PRIMITIVE))?;
    if !matches!(exotic, Value::Undefined | Value::Null) {
        if !exotic.is_callable() {
            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.toPrimitive is not callable")));
        }
        let hint_str = hint.unwrap_or("default");
        let result = exotic.call_with_receiver(value, &[Value::text_vec(hint_str.encode_utf16().collect())])?;
        if result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Symbol.toPrimitive must return a primitive")));
        }
        return Ok(result);
    }
    let methods = if hint == Some("string") {
        [TOSTRING_KEY, VALUE_OF_KEY]
    } else {
        [VALUE_OF_KEY, TOSTRING_KEY]
    };
    ordinary_to_primitive(&value, methods)
}

pub(super) fn ordinary_to_primitive(value: &Value, methods: [&'static [u16]; 2]) -> JsResult<Value> {
    for key in methods {
        let method = get(value, &Value::static_text(key))?;
        if method.is_callable() {
            let result = method.call_with_receiver(value.clone(), &[])?;
            if !result.is_object() {
                return Ok(result);
            }
        }
    }
    Err(JsError::Thrown(Value::error("TypeError", "cannot convert object to a primitive")))
}

pub fn to_string(value: Value) -> JsResult<Value> {
    if value.is_object() {
        return Ok(Value::text_vec(
            to_primitive(value, Some("string"))?.primitive_text()?,
        ));
    }
    Ok(Value::text_vec(value.primitive_text()?))
}
