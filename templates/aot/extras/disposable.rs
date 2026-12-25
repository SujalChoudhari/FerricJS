use super::*;

pub(super) type DisposableResources = Rc<RefCell<Vec<Option<DisposableResource>>>>;

pub struct DisposableStackState {
    pub(super) async_mode: bool,
    pub(super) disposed: bool,
    pub(super) resources: DisposableResources,
}

pub(super) struct DisposableResource {
    pub(super) receiver: Value,
    pub(super) method: Value,
    pub(super) argument: Option<Value>,
    pub(super) sync_fallback: bool,
}

impl DisposableResource {
    pub(super) fn call(self) -> JsResult<Value> {
        self.method.call_with_receiver(self.receiver, self.argument.as_slice())
    }
}

impl DisposableStackState {
    pub fn trace_gc(&self, out: &mut Vec<usize>) {
        for resource in self.resources.borrow().iter().flatten() {
            resource.receiver.trace_gc(out);
            resource.method.trace_gc(out);
            if let Some(argument) = &resource.argument {
                argument.trace_gc(out);
            }
        }
    }
}

pub(super) fn disposable_stack_prototype(async_mode: bool) -> Value {
    let intrinsics = if async_mode { &ASYNC_DISPOSABLE_STACK_INTRINSICS } else { &DISPOSABLE_STACK_INTRINSICS };
    intrinsics.with(|(proto, _)| Value::Object(proto.clone()))
}

pub(super) fn new_disposable_stack(prototype: Value, async_mode: bool, resources: DisposableResources) -> Value {
    let object = Rc::new(RefCell::new(ObjectStorage {
        prototype: Some(prototype),
        disposable_stack: Some(Box::new(DisposableStackState { async_mode, disposed: false, resources })),
        ..ObjectStorage::default()
    }));
    crate::runtime::gc::register_object(&object);
    Value::Object(object)
}

pub(super) fn stack_state(storage: &mut ObjectStorage, async_mode: bool) -> JsResult<&mut DisposableStackState> {
    storage.disposable_stack.as_deref_mut()
        .filter(|state| state.async_mode == async_mode)
        .ok_or_else(invalid_stack_receiver)
}

pub(super) fn invalid_stack_receiver() -> JsError {
    JsError::Thrown(Value::error("TypeError", "Incompatible disposable stack receiver"))
}

pub(super) fn stack_receiver(receiver: Value) -> JsResult<ObjectHandle> {
    match receiver {
        Value::Object(object) => Ok(object),
        _ => Err(invalid_stack_receiver()),
    }
}

pub(super) fn pending_stack(state: &mut DisposableStackState) -> JsResult<&mut DisposableStackState> {
    if state.disposed {
        return Err(JsError::Thrown(Value::error("ReferenceError", "Disposable stack already disposed")));
    }
    Ok(state)
}

pub(super) fn disposable_method_error() -> JsError {
    JsError::Thrown(Value::error("TypeError", "Disposal method must be callable"))
}

pub(super) fn take_disposable_resources(receiver: Value, async_mode: bool, moving: bool) -> JsResult<DisposableResources> {
    let object = stack_receiver(receiver)?;
    let mut storage = object.borrow_mut();
    let state = stack_state(&mut storage, async_mode)?;
    if moving {
        pending_stack(state)?;
    } else if state.disposed {
        return Ok(DisposableResources::default());
    }
    state.disposed = true;
    Ok(std::mem::take(&mut state.resources))
}

pub(super) fn stack_disposal_error(previous: Option<JsError>, error: JsError) -> JsError {
    let Some(previous) = previous else { return error };
    let reason = |error| match error {
        JsError::Thrown(value) => value,
        JsError::Runtime(message) => Value::error("Error", message),
    };
    let suppressed = crate::runtime::create_error("SuppressedError", None, None);
    if let Value::Error(object) = &suppressed {
        let mut object = object.borrow_mut();
        object.insert_hidden(js_text("error"), reason(error));
        object.insert_hidden(js_text("suppressed"), reason(previous));
    }
    JsError::Thrown(suppressed)
}

async fn dispose_stack_async(receiver: Value) -> JsResult<Value> {
    let resources = take_disposable_resources(receiver, true, false)?;
    let resources = std::mem::take(&mut *resources.borrow_mut());
    let mut pending = None;
    let mut needs_await = false;
    let mut has_awaited = false;
    for resource in resources.into_iter().rev() {
        let Some(resource) = resource else {
            needs_await = true;
            continue;
        };
        let result = if resource.sync_fallback {
            let promise = promise::PromiseHandle::default();
            promise.finish(resource.call().map(|_| Value::Undefined));
            Ok(Value::Promise(promise))
        } else {
            resource.call()
        };
        let result = match result {
            Ok(value) => {
                has_awaited = true;
                promise::await_value(value).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            pending = Some(stack_disposal_error(pending, error));
        }
    }
    if needs_await && !has_awaited {
        promise::await_value(Value::Undefined).await?;
    }
    pending.map_or(Ok(Value::Undefined), Err)
}

pub(super) fn make_disposable_stack_intrinsics(async_mode: bool) -> (ObjectHandle, Value) {
    let name = if async_mode { "AsyncDisposableStack" } else { "DisposableStack" };
    let sym = if async_mode { SYM_ASYNC_DISPOSE } else { SYM_DISPOSE };
    let dispose_name = if async_mode { "disposeAsync" } else { "dispose" };
    let mut proto = ObjectStorage { prototype: Some(object_prototype()), ..ObjectStorage::default() };
    proto.define_accessor(
        js_text("disposed"),
        crate::runtime::Accessor {
            getter: Value::compiled_function(false, move |receiver, _, _| {
                let object = stack_receiver(receiver)?;
                let disposed = stack_state(&mut object.borrow_mut(), async_mode)?.disposed;
                Ok(Value::Bool(disposed))
            }).with_builtin_signature("get disposed", 0),
            setter: Value::Undefined,
        },
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    proto.insert_hidden(js_text("use"), Value::compiled_function(false, move |receiver, _, args| {
        let object = stack_receiver(receiver)?;
        // The property lookup can move the capability to another stack.
        let resources = pending_stack(stack_state(&mut object.borrow_mut(), async_mode)?)?.resources.clone();
        let value = argument(args, 0);
        let resource = if matches!(value, Value::Undefined | Value::Null) {
            if !async_mode {
                return Ok(value);
            }
            None
        } else {
            if !value.is_object() {
                return Err(disposable_method_error());
            }
            let mut method = get(&value, &Value::Symbol(sym))?;
            let sync_fallback = async_mode && matches!(method, Value::Undefined | Value::Null);
            if sync_fallback {
                method = get(&value, &Value::Symbol(SYM_DISPOSE))?;
            }
            if !method.is_callable() {
                return Err(disposable_method_error());
            }
            Some(DisposableResource { receiver: value.clone(), method, argument: None, sync_fallback })
        };
        resources.borrow_mut().push(resource);
        Ok(value)
    }).with_builtin_signature("use", 1));
    for (method_name, length) in [("adopt", 2), ("defer", 1)] {
        proto.insert_hidden(js_text(method_name), Value::compiled_function(false, move |receiver, _, args| {
            let object = stack_receiver(receiver)?;
            let mut storage = object.borrow_mut();
            let state = pending_stack(stack_state(&mut storage, async_mode)?)?;
            let method = argument(args, usize::from(length - 1));
            if !method.is_callable() {
                return Err(disposable_method_error());
            }
            let adopted = (length == 2).then(|| argument(args, 0));
            state.resources.borrow_mut().push(Some(DisposableResource {
                receiver: Value::Undefined,
                method,
                argument: adopted.clone(),
                sync_fallback: false,
            }));
            Ok(adopted.unwrap_or(Value::Undefined))
        }).with_builtin_signature(method_name, length));
    }
    proto.insert_hidden(js_text("move"), Value::compiled_function(false, move |receiver, _, _| {
        let resources = take_disposable_resources(receiver, async_mode, true)?;
        Ok(new_disposable_stack(disposable_stack_prototype(async_mode), async_mode, resources))
    }).with_builtin_signature("move", 0));
    let dispose = Value::compiled_function(false, move |receiver, _, _| {
        if async_mode {
            return Ok(promise::spawn(dispose_stack_async(receiver)));
        }
        let resources = take_disposable_resources(receiver, false, false)?;
        let resources = std::mem::take(&mut *resources.borrow_mut());
        let mut pending = None;
        for resource in resources.into_iter().rev().flatten() {
            if let Err(error) = resource.call() {
                pending = Some(stack_disposal_error(pending, error));
            }
        }
        pending.map_or(Ok(Value::Undefined), Err)
    }).with_builtin_signature(dispose_name, 0);
    proto.insert_hidden(js_text(dispose_name), dispose.clone());
    let symbols = proto.symbols.get_or_insert_with(Default::default);
    symbols.define_data(sym, dispose, PropertyAttributes { writable: true, enumerable: false, configurable: true });
    symbols.define_data(
        SYM_TO_STRING_TAG,
        Value::text_vec(name.encode_utf16().collect()),
        PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );

    build_disposable_ctor(proto, async_mode, name)
}

fn build_disposable_ctor(proto: ObjectStorage, async_mode: bool, name: &'static str) -> (ObjectHandle, Value) {
    let proto_handle = Rc::new(RefCell::new(proto));
    let mut ctor = Value::compiled_function(true, move |_, new_target, _| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", format!("Constructor {name} requires 'new'"))));
        }
        let prototype = crate::runtime::new_target_prototype(&new_target, || disposable_stack_prototype(async_mode))?;
        Ok(new_disposable_stack(prototype, async_mode, DisposableResources::default()))
    }).with_self_allocating_constructor().with_builtin_signature(name, 0);
    if let Value::Function(f) = &mut ctor {
        f.properties.borrow_mut().define_data(JsText::Static(crate::runtime::PROTOTYPE_KEY), Value::Object(proto_handle.clone()), PropertyAttributes { writable: false, enumerable: false, configurable: false });
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(crate::runtime::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}

pub struct UsingScope {
    pub(super) items: Vec<(Value, Value, bool)>,
    pub(super) disposed: bool,
}

impl UsingScope {
    pub fn new() -> Self {
        Self { items: Vec::new(), disposed: false }
    }

    pub fn push(&mut self, val: Value, is_async: bool) -> JsResult<Value> {
        if !matches!(val, Value::Undefined | Value::Null) {
            let method = if is_async {
                let m = get(&val, &Value::Symbol(SYM_ASYNC_DISPOSE))?;
                if matches!(m, Value::Undefined | Value::Null) {
                    get(&val, &Value::Symbol(SYM_DISPOSE))?
                } else {
                    m
                }
            } else {
                get(&val, &Value::Symbol(SYM_DISPOSE))?
            };
            if !method.is_callable() {
                return Err(JsError::Thrown(Value::error("TypeError", "Resource is not disposable")));
            }
            self.items.push((val.clone(), method, is_async));
        }
        Ok(val)
    }

    pub fn dispose(&mut self) -> JsResult<()> {
        if self.disposed {
            return Ok(());
        }
        self.disposed = true;
        let mut pending_err: Option<JsError> = None;
        for (recv, method, _) in self.items.drain(..).rev() {
            let res = method.call_with_receiver(recv, &[]).map(|_| ());
            if let Err(err) = res {
                pending_err = Some(match pending_err {
                    None => err,
                    Some(prev) => {
                        let e_val = match err { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let p_val = match prev { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let sup = crate::runtime::date::suppressed_error_constructor().construct(&[e_val, p_val, Value::text_vec("An error was suppressed during disposal".encode_utf16().collect())])?;
                        JsError::Thrown(sup)
                    }
                });
            }
        }
        match pending_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub async fn dispose_async(&mut self) -> JsResult<()> {
        if self.disposed {
            return Ok(());
        }
        self.disposed = true;
        let mut pending_err: Option<JsError> = None;
        let items: Vec<_> = self.items.drain(..).rev().collect();
        for (recv, method, is_async) in items {
            let res = method.call_with_receiver(recv, &[]);
            let res = match res {
                Ok(v) if is_async && matches!(v, Value::Promise(_)) => crate::runtime::promise::await_value(v).await.map(|_| ()),
                Ok(_) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(err) = res {
                pending_err = Some(match pending_err {
                    None => err,
                    Some(prev) => {
                        let e_val = match err { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let p_val = match prev { JsError::Thrown(v) => v, JsError::Runtime(s) => Value::error("Error", s) };
                        let sup = crate::runtime::date::suppressed_error_constructor().construct(&[e_val, p_val, Value::text_vec("An error was suppressed during disposal".encode_utf16().collect())])?;
                        JsError::Thrown(sup)
                    }
                });
            }
        }
        match pending_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub fn finish(body_res: JsResult<()>, dispose_res: JsResult<()>) -> JsResult<()> {
        match (body_res, dispose_res) {
            (Ok(()), res) => res,
            (Err(body_err), Ok(())) => Err(body_err),
            (Err(body_err), Err(disp_err)) => {
                let e_val = match disp_err {
                    JsError::Thrown(v) => v,
                    JsError::Runtime(s) => Value::error("Error", s),
                };
                let p_val = match body_err {
                    JsError::Thrown(v) => v,
                    JsError::Runtime(s) => Value::error("Error", s),
                };
                let sup = crate::runtime::date::suppressed_error_constructor().construct(&[
                    e_val,
                    p_val,
                    Value::text_vec("An error was suppressed during disposal".encode_utf16().collect()),
                ])?;
                Err(JsError::Thrown(sup))
            }
        }
    }
}

impl Drop for UsingScope {
    fn drop(&mut self) {
        if !self.disposed {
            let _ = self.dispose();
        }
    }
}
