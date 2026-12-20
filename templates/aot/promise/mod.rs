use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use super::{JsError, JsResult, JsText, Value, get};

pub const THEN: &[u16] = &[116, 104, 101, 110];
pub const RESOLVE: &[u16] = &[114, 101, 115, 111, 108, 118, 101];

pub type Job = Box<dyn FnOnce()>;
pub type Frame = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    static JOBS: RefCell<VecDeque<Job>> = RefCell::default();
    static FRAMES: RefCell<HashMap<usize, Frame>> = RefCell::default();
    static NEXT_FRAME: Cell<usize> = const { Cell::new(0) };
}

pub fn enqueue(job: impl FnOnce() + 'static) {
    JOBS.with(|jobs| jobs.borrow_mut().push_back(Box::new(job)));
}


mod jobs;
pub use jobs::*;

thread_local! {
    static PROMISE_INTRINSICS: (crate::runtime::ObjectHandle, Value) = make_promise_intrinsics();
}

pub fn promise_function() -> Value {
    PROMISE_INTRINSICS.with(|(_, c)| c.clone())
}

pub fn promise_prototype() -> Value {
    PROMISE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))
}

pub fn new_promise_capability(ctor: &Value) -> JsResult<(Value, Value, Value)> {
    if !ctor.is_constructor() {
        return Err(JsError::Thrown(Value::error("TypeError", "Promise capability requires a constructor")));
    }
    let slots = Rc::new(RefCell::new((Value::Undefined, Value::Undefined)));
    let executor_slots = slots.clone();
    let exec = Value::compiled_function(false, move |_, _, args| {
        let mut slots = executor_slots.borrow_mut();
        if !matches!(slots.0, Value::Undefined) || !matches!(slots.1, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise capability executor already called")));
        }
        *slots = (
            args.first().cloned().unwrap_or(Value::Undefined),
            args.get(1).cloned().unwrap_or(Value::Undefined),
        );
        Ok(Value::Undefined)
    }).with_builtin_signature("", 2);
    let p = ctor.clone().construct(&[exec])?;
    let (res, rej) = slots.borrow().clone();
    if !res.is_callable() || !rej.is_callable() {
        return Err(JsError::Thrown(Value::error("TypeError", "Promise capability resolve/reject must be callable")));
    }
    Ok((p, res, rej))
}

pub fn species_constructor(obj: &Value, default_ctor: Value) -> JsResult<Value> {
    let ctor = get(obj, &Value::static_text(super::CONSTRUCTOR_KEY))?;
    if matches!(ctor, Value::Undefined) {
        return Ok(default_ctor);
    }
    if !ctor.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Species constructor is not an object")));
    }
    let species = get(&ctor, &Value::Symbol(super::SYM_SPECIES))?;
    if matches!(species, Value::Undefined | Value::Null) {
        return Ok(default_ctor);
    }
    if !species.is_constructor() {
        return Err(JsError::Thrown(Value::error("TypeError", "Symbol.species is not a constructor")));
    }
    Ok(species)
}

pub fn promise_resolve_with_ctor(ctor: &Value, x: Value) -> JsResult<Value> {
    if matches!(x, Value::Promise(_)) && get(&x, &Value::static_text(super::CONSTRUCTOR_KEY))?.equals(ctor) {
        return Ok(x);
    }
    let (p, res, _) = new_promise_capability(ctor)?;
    res.call(&[x])?;
    Ok(p)
}

pub fn rejection_reason(err: JsError) -> Value {
    match err {
        JsError::Thrown(value) => value,
        JsError::Runtime(message) => Value::error("Error", message),
    }
}

pub fn if_abrupt_reject(err: JsError, rej: &Value, cap_p: Value) -> JsResult<Value> {
    let _ = rej.clone().call(&[rejection_reason(err)]);
    Ok(cap_p)
}

#[derive(Clone, Copy)]
pub enum Combinator {
    All,
    Race,
    AllSettled,
    Any,
}

pub fn combine(kind: Combinator, ctor: Value, iterable: Value) -> JsResult<Value> {
    if !ctor.is_object() {
        return Err(JsError::Thrown(Value::error("TypeError", "Promise combinator called on non-object")));
    }
    let (promise, resolve, reject) = new_promise_capability(&ctor)?;
    let resolve_item = match get(&ctor, &Value::static_text(RESOLVE)) {
        Ok(value) if value.is_callable() => value,
        Ok(_) => return if_abrupt_reject(
            JsError::Thrown(Value::error("TypeError", "Promise.resolve is not callable")),
            &reject,
            promise,
        ),
        Err(error) => return if_abrupt_reject(error, &reject, promise),
    };
    let mut iterator = match super::get_iterator(&iterable) {
        Ok(iterator) => iterator,
        Err(error) => return if_abrupt_reject(error, &reject, promise),
    };

    let results = Rc::new(CombinatorResults {
        values: RefCell::new(Vec::new()),
        remaining: Cell::new(1),
        finish: if matches!(kind, Combinator::Any) { reject.clone() } else { resolve.clone() },
        kind,
    });
    let mut run = || -> JsResult<()> {
        while let Some(item) = iterator.step()? {
            let next = resolve_item.clone().call_with_receiver(ctor.clone(), &[item])?;
            let handlers = match kind {
                Combinator::Race => [resolve.clone(), reject.clone()],
                _ => {
                    let index = results.reserve();
                    let called = Rc::new(Cell::new(false));
                    match kind {
                        Combinator::All => [results.handler(index, called, false), reject.clone()],
                        Combinator::Any => [resolve.clone(), results.handler(index, called, true)],
                        Combinator::AllSettled => [
                            results.handler(index, called.clone(), false),
                            results.handler(index, called, true),
                        ],
                        Combinator::Race => unreachable!(),
                    }
                }
            };
            get(&next, &Value::static_text(THEN))?.call_with_receiver(next, &handlers)?;
        }
        if !matches!(kind, Combinator::Race) {
            results.complete_one()?;
        }
        Ok(())
    };
    if let Err(error) = run() {
        let _ = iterator.close();
        return if_abrupt_reject(error, &reject, promise);
    }
    Ok(promise)
}

pub struct CombinatorResults {
    values: RefCell<Vec<Value>>,
    remaining: Cell<usize>,
    finish: Value,
    kind: Combinator,
}

impl CombinatorResults {
    fn reserve(&self) -> usize {
        let mut values = self.values.borrow_mut();
        let index = values.len();
        values.push(Value::Undefined);
        self.remaining.set(self.remaining.get() + 1);
        index
    }

    fn complete_one(&self) -> JsResult<Value> {
        let remaining = self.remaining.get() - 1;
        self.remaining.set(remaining);
        if remaining != 0 {
            return Ok(Value::Undefined);
        }
        let values = Value::array(self.values.borrow().clone());
        let result = if matches!(self.kind, Combinator::Any) {
            let error = super::create_error(
                "AggregateError",
                Some(Value::text_vec("All promises were rejected".encode_utf16().collect())),
                None,
            );
            let Value::Error(storage) = &error else { unreachable!() };
            storage.borrow_mut().insert_hidden(
                JsText::Owned(Rc::new("errors".encode_utf16().collect())),
                values,
            );
            error
        } else {
            values
        };
        self.finish.clone().call(&[result])?;
        Ok(Value::Undefined)
    }

    fn handler(self: &Rc<Self>, index: usize, called: Rc<Cell<bool>>, rejected: bool) -> Value {
        let results = self.clone();
        Value::compiled_function(false, move |_, _, args| {
            if called.replace(true) {
                return Ok(Value::Undefined);
            }
            let value = args.first().cloned().unwrap_or(Value::Undefined);
            results.values.borrow_mut()[index] = if matches!(results.kind, Combinator::AllSettled) {
                settled_result(value, rejected)
            } else {
                value
            };
            results.complete_one()
        }).with_builtin_signature("", 1)
    }
}

pub fn settled_result(value: Value, rejected: bool) -> Value {
    let (status, key) = if rejected { ("rejected", "reason") } else { ("fulfilled", "value") };
    let result = Value::object();
    let Value::Object(storage) = &result else { unreachable!() };
    let mut storage = storage.borrow_mut();
    storage.define_data(
        JsText::Owned(Rc::new("status".encode_utf16().collect())),
        Value::text_vec(status.encode_utf16().collect()),
        super::PropertyAttributes::default(),
    );
    storage.define_data(
        JsText::Owned(Rc::new(key.encode_utf16().collect())),
        value,
        super::PropertyAttributes::default(),
    );
    drop(storage);
    result
}


mod intrinsics;
pub use intrinsics::*;
