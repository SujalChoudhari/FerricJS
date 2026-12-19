use super::*;

pub fn require_object_coercible(value: Value) -> JsResult<Value> {
    if matches!(value, Value::Undefined | Value::Null | Value::Hole) {
        return Err(JsError::Thrown(Value::error("TypeError", "Cannot convert undefined or null to object")));
    }
    Ok(value)
}

pub(super) fn iter_result(value: Value, done: bool) -> Value {
    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut storage = storage.borrow_mut();
        storage.insert(JsText::Static(&[118, 97, 108, 117, 101]), value);
        storage.insert(JsText::Static(&[100, 111, 110, 101]), Value::Bool(done));
    }
    obj
}

pub(super) fn make_string_iterator(string_val: Value) -> Value {
    let pos = Rc::new(std::cell::Cell::new(0usize));
    let iter = Value::object();
    let next_fn = Value::compiled_function(false, move |_, _, _| {
        let Value::Text(text) = &string_val else { unreachable!() };
        let i = pos.get();
        if i >= text.len() {
            return Ok(iter_result(Value::Undefined, true));
        }
        let first = text[i];
        let step = if (0xd800..=0xdbff).contains(&first)
            && i + 1 < text.len()
            && (0xdc00..=0xdfff).contains(&text[i + 1])
        {
            2
        } else {
            1
        };
        pos.set(i + step);
        Ok(iter_result(Value::text(&text[i..i + step]), false))
    }).with_builtin_signature("next", 0);
    thread_local! {
        static STRING_ITERATOR_PROTOTYPE: Value =
            extras::tagged_iterator_prototype("String Iterator");
    }
    if let Value::Object(storage) = &iter {
        let mut s = storage.borrow_mut();
        s.prototype = Some(STRING_ITERATOR_PROTOTYPE.with(|p| p.clone()));
        s.insert_hidden(
            JsText::Owned(Rc::new("next".encode_utf16().collect())),
            next_fn,
        );
    }
    iter
}

pub struct IteratorRecord {
    pub(super) iterator: Value,
    pub(super) next_method: Value,
    pub done: bool,
}

pub struct DestructuringIterator<'a>(pub &'a mut IteratorRecord);

impl Drop for DestructuringIterator<'_> {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}

impl IteratorRecord {
    pub fn from_parts(iterator: Value, next_method: Value) -> Self {
        Self { iterator, next_method, done: false }
    }

    pub fn step(&mut self) -> JsResult<Option<Value>> {
        let result = self.step_inner(true);
        if result.is_err() {
            self.done = true;
        }
        result
    }

    pub fn skip(&mut self) -> JsResult<()> {
        let result = self.step_inner(false);
        if result.is_err() {
            self.done = true;
        }
        result.map(|_| ())
    }

    pub(super) fn step_inner(&mut self, read_value: bool) -> JsResult<Option<Value>> {
        if self.done {
            return Ok(None);
        }
        let result = self.next_method.clone().call_with_receiver(self.iterator.clone(), &[])?;
        if !result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
        }
        let done_key = Value::static_text(&[100, 111, 110, 101]); // "done"
        if get(&result, &done_key)?.truthy() {
            self.done = true;
            return Ok(None);
        }
        if !read_value {
            return Ok(Some(Value::Undefined));
        }
        let value_key = Value::static_text(&[118, 97, 108, 117, 101]); // "value"
        Ok(Some(get(&result, &value_key)?))
    }

    pub fn step_value(&mut self) -> JsResult<Value> {
        Ok(self.step()?.unwrap_or(Value::Undefined))
    }

    pub fn step_rest(&mut self) -> JsResult<Value> {
        let mut items = Vec::new();
        while let Some(value) = self.step()? {
            items.push(value);
        }
        Ok(Value::array(items))
    }

    pub fn close(&mut self) -> JsResult<()> {
        if self.done {
            return Ok(());
        }
        self.done = true;
        let ret_key = Value::text(&[114, 101, 116, 117, 114, 110]); // "return"
        let ret = get(&self.iterator, &ret_key)?;
        if !matches!(ret, Value::Undefined | Value::Null) {
            let res = ret.call_with_receiver(self.iterator.clone(), &[])?;
            if !res.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator return() did not return an object")));
            }
        }
        Ok(())
    }

    pub async fn close_async(&mut self) -> JsResult<()> {
        if self.done {
            return Ok(());
        }
        self.done = true;
        let ret_key = Value::text(&[114, 101, 116, 117, 114, 110]); // "return"
        let ret = get(&self.iterator, &ret_key)?;
        if !matches!(ret, Value::Undefined | Value::Null) {
            let res = promise::await_value(ret.call_with_receiver(self.iterator.clone(), &[])?).await?;
            if !res.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Iterator return() did not return an object")));
            }
        }
        Ok(())
    }

    pub async fn step_async(&mut self) -> JsResult<Option<Value>> {
        if self.done {
            return Ok(None);
        }
        let result = promise::await_value(
            self.next_method.clone().call_with_receiver(self.iterator.clone(), &[])?,
        ).await?;
        if !result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
        }
        let done = get(&result, &Value::text(&[100, 111, 110, 101]))?.truthy();
        if done {
            self.done = true;
            return Ok(None);
        }
        Ok(Some(get(&result, &Value::static_text(VALUE_KEY))?))
    }
}

pub fn get_iterator(target: &Value) -> JsResult<IteratorRecord> {
    let method = get(target, &Value::Symbol(SYM_ITERATOR))?;
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "value is not iterable")));
    }
    get_iterator_from_method(target, method)
}

pub(super) fn get_iterator_from_method(target: &Value, method: Value) -> JsResult<IteratorRecord> {
    let iterator = method.call_with_receiver(target.clone(), &[])?;
    if !iterator.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.iterator must return an object")));
    }
    let next_method = get(&iterator, &Value::text(&[110, 101, 120, 116]))?;
    Ok(IteratorRecord { iterator, next_method, done: false })
}

pub fn get_async_iterator(target: &Value) -> JsResult<IteratorRecord> {
    let method = get(target, &Value::Symbol(SYM_ASYNC_ITERATOR))?;
    if matches!(method, Value::Undefined | Value::Null) {
        return Ok(async_from_sync_iterator(get_iterator(target)?));
    }
    if !method.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "value is not async iterable")));
    }
    let iterator = method.call_with_receiver(target.clone(), &[])?;
    if !iterator.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.asyncIterator must return an object")));
    }
    let next_method = get(&iterator, &Value::text(&[110, 101, 120, 116]))?;
    Ok(IteratorRecord { iterator, next_method, done: false })
}

pub(super) fn async_from_sync_iterator(sync: IteratorRecord) -> IteratorRecord {
    let sync = Rc::new(sync);
    let next_sync = sync.clone();
    let next = Value::compiled_function(false, move |_, _, _| {
        let result = next_sync.next_method.clone().call_with_receiver(next_sync.iterator.clone(), &[]);
        Ok(async_from_sync_result(result, Some(next_sync.iterator.clone())))
    });
    let return_method = Value::compiled_function(false, move |_, _, _| {
        let result = (|| {
            let method = get(&sync.iterator, &Value::static_text(&[114, 101, 116, 117, 114, 110]))?;
            if matches!(method, Value::Undefined | Value::Null) {
                return Ok(None);
            }
            method.call_with_receiver(sync.iterator.clone(), &[]).map(Some)
        })();
        Ok(match result {
            Ok(None) => promise::resolved(iter_result(Value::Undefined, true)),
            Ok(Some(result)) => async_from_sync_result(Ok(result), None),
            Err(error) => async_from_sync_result(Err(error), None),
        })
    });
    let iterator = Value::object();
    if let Value::Object(storage) = &iterator {
        storage.borrow_mut().insert_hidden(JsText::Static(&[114, 101, 116, 117, 114, 110]), return_method);
    }
    IteratorRecord::from_parts(iterator, next)
}

pub(super) fn async_from_sync_result(result: JsResult<Value>, close_on_rejection: Option<Value>) -> Value {
    let output = promise::PromiseHandle::default();
    let continuation = result.and_then(|result| {
        if !result.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")));
        }
        let done = get(&result, &Value::static_text(&[100, 111, 110, 101]))?.truthy();
        let value = get(&result, &Value::static_text(VALUE_KEY))?;
        Ok((done, promise::intrinsic_resolve(value)))
    });
    let finish = {
        let output = output.clone();
        move |done: bool, outcome: JsResult<Value>| {
            if !done && outcome.is_err() && let Some(iterator) = close_on_rejection {
                let mut record = IteratorRecord::from_parts(iterator, Value::Undefined);
                let _ = record.close();
            }
            output.finish(outcome.map(|value| iter_result(value, done)));
        }
    };
    // Unwrap the value in its own reaction, before Await resumes the loop.
    match continuation {
        Ok((done, Ok(value))) => value.observe(move |outcome| finish(done, outcome)),
        Ok((done, Err(error))) => finish(done, Err(error)),
        Err(error) => output.finish(Err(error)),
    }
    Value::Promise(output)
}

pub fn copy_data_properties(target: &Value, source: &Value, excluded: &[Value]) -> JsResult<()> {
    if matches!(source, Value::Undefined | Value::Null | Value::Hole) {
        return Ok(());
    }
    let excluded_keys: Vec<OwnedPropKey> = excluded.iter().cloned().map(property_key).collect::<JsResult<_>>()?;
    let source = object_receiver(source.clone())?;
    for key in collect_all_own_keys(&source)? {
        let owned = property_key(key.clone())?;
        if !excluded_keys.contains(&owned)
            && own_property_key(&source, owned.as_ref())?.is_some_and(|property| property.enumerable)
        {
            let value = get(&source, &key)?;
            define_literal_property(target, owned, value, false)?;
        }
    }
    Ok(())
}

pub fn make_mapped_arguments_object(args: &[Value], callee: Value, parameters: &[(usize, Binding)]) -> Value {
    let object = make_arguments_object(args, false);
    if let Value::Object(storage) = &object {
        let mut storage = storage.borrow_mut();
        storage.insert_hidden(JsText::Static(&[99, 97, 108, 108, 101, 101]), callee);
        if !parameters.is_empty() {
            let mut mapped = HashMap::default();
            for (index, binding) in parameters.iter().filter(|(index, _)| *index < args.len()) {
                let key = JsText::Owned(Rc::new(index.to_string().encode_utf16().collect()));
                storage.insert(key.clone(), Value::Undefined);
                mapped.insert(key, binding.clone());
            }
            storage.mapped_arguments = Some(Box::new(mapped));
        }
    }
    object
}

pub fn make_arguments_object(args: &[Value], strict: bool) -> Value {
    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut storage = storage.borrow_mut();
        storage.is_arguments = true;
        storage.insert_hidden(JsText::Static(LENGTH_KEY), Value::Number(args.len() as f64));
        for (i, arg) in args.iter().enumerate() {
            let key = JsText::Owned(Rc::new(i.to_string().encode_utf16().collect()));
            storage.insert(key, arg.clone());
        }
        storage.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |receiver, _, _| {
                let receiver = object_receiver(receiver)?;
                Ok(make_array_iterator(receiver))
            }).with_builtin_signature("values", 0),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
        if strict {
            let throw_callee = Value::compiled_function(false, |_, _, _| {
                Err(JsError::Thrown(Value::error("TypeError", "'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions")))
            });
            storage.define_accessor(
                JsText::Owned(Rc::new("callee".encode_utf16().collect())),
                Accessor { getter: throw_callee.clone(), setter: throw_callee },
                PropertyAttributes { writable: false, enumerable: false, configurable: false },
            );
        }
    }
    obj
}

pub fn for_in_keys(target: Value) -> JsResult<Vec<Value>> {
    if matches!(target, Value::Undefined | Value::Null | Value::Hole) {
        return Ok(Vec::new());
    }
    let mut current = object_receiver(target)?;
    let mut seen = HashMap::<JsText, (), FxBuildHasher>::default();
    let mut result = Vec::new();
    while !matches!(current, Value::Null) {
        for key in collect_own_property_keys(&current, true)? {
            let Value::Text(name) = &key else { continue };
            if seen.contains_key(name.as_ref()) {
                continue;
            }
            seen.insert(name.clone(), ());
            if own_property(&current, name.as_ref())?.is_some_and(|p| p.enumerable) {
                result.push(key);
            }
        }
        current = lookup_prototype(&current)?;
    }
    Ok(result)
}

