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

const THEN: &[u16] = &[116, 104, 101, 110];
const RESOLVE: &[u16] = &[114, 101, 115, 111, 108, 118, 101];

type Job = Box<dyn FnOnce()>;
type Frame = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    static JOBS: RefCell<VecDeque<Job>> = RefCell::default();
    static FRAMES: RefCell<HashMap<usize, Frame>> = RefCell::default();
    static NEXT_FRAME: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn enqueue(job: impl FnOnce() + 'static) {
    JOBS.with(|jobs| jobs.borrow_mut().push_back(Box::new(job)));
}

pub fn drain_jobs() {
    loop {
        if let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().pop_front()) {
            job();
            continue;
        }
        let (settled, next_deadline) = super::typed_array::expire_atomic_waiters();
        if !settled {
            let Some(deadline) = next_deadline else { break };
            std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
        }
    }
}

enum Reaction {
    Call(Box<dyn FnOnce(JsResult<Value>)>),
    Resume(Waker),
}

impl Reaction {
    fn schedule(self, outcome: JsResult<Value>) {
        match self {
            Self::Call(callback) => enqueue(move || callback(outcome)),
            Self::Resume(waker) => waker.wake(),
        }
    }
}

#[derive(Default)]
struct PromiseState {
    outcome: Option<JsResult<Value>>,
    reactions: Vec<Reaction>,
}

pub struct PromiseInner {
    state: RefCell<PromiseState>,
    pub properties: RefCell<super::ObjectStorage>,
}

#[derive(Clone)]
pub struct PromiseHandle(pub Rc<PromiseInner>);

impl Default for PromiseHandle {
    fn default() -> Self {
        Self(Rc::new(PromiseInner {
            state: RefCell::default(),
            properties: RefCell::new(super::ObjectStorage {
                prototype: Some(promise_prototype()),
                ..super::ObjectStorage::default()
            }),
        }))
    }
}

impl PromiseHandle {
    pub fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn react(&self, reaction: Reaction) {
        let mut state = self.0.state.borrow_mut();
        if let Some(outcome) = state.outcome.clone() {
            drop(state);
            reaction.schedule(outcome);
        } else {
            state.reactions.push(reaction);
        }
    }

    pub fn observe(&self, callback: impl FnOnce(JsResult<Value>) + 'static) {
        self.react(Reaction::Call(Box::new(callback)));
    }

    fn settle(&self, outcome: JsResult<Value>) {
        let mut state = self.0.state.borrow_mut();
        if state.outcome.is_some() {
            return;
        }
        state.outcome = Some(outcome.clone());
        let reactions = std::mem::take(&mut state.reactions);
        drop(state);
        for reaction in reactions {
            reaction.schedule(outcome.clone());
        }
    }

    fn resolve(&self, value: Value) {
        if matches!(&value, Value::Promise(other) if self.same(other)) {
            self.settle(Err(JsError::Thrown(Value::error(
                "TypeError",
                "a promise cannot resolve to itself",
            ))));
            return;
        }
        if value.is_object() {
            match get(&value, &Value::static_text(THEN)) {
                Ok(then) if then.is_callable() => {
                    let target = self.clone();
                    enqueue(move || call_executor(&target, then, value));
                    return;
                }
                Err(error) => {
                    self.settle(Err(error));
                    return;
                }
                Ok(_) => {}
            }
        }
        self.settle(Ok(value));
    }

    pub(super) fn finish(&self, outcome: JsResult<Value>) {
        match outcome {
            Ok(value) => self.resolve(value),
            Err(error) => self.settle(Err(error)),
        }
    }

    fn then(self, fulfilled: Value, rejected: Value) -> JsResult<Value> {
        let ctor = species_constructor(&Value::Promise(self.clone()), promise_function())?;
        let (promise, resolve, reject) = new_promise_capability(&ctor)?;
        self.observe(move |outcome| {
            let outcome = match outcome {
                Ok(value) if fulfilled.is_callable() => fulfilled.call(&[value]),
                Err(JsError::Thrown(value)) if rejected.is_callable() => rejected.call(&[value]),
                outcome => outcome,
            };
            let _ = match outcome {
                Ok(value) => resolve.call(&[value]),
                Err(error) => reject.call(&[rejection_reason(error)]),
            };
        });
        Ok(promise)
    }
}

pub fn resolved(value: Value) -> Value {
    if matches!(value, Value::Promise(_)) {
        return value;
    }
    let promise = PromiseHandle::default();
    promise.resolve(value);
    Value::Promise(promise)
}

fn construct(new_target: Value, executor: Value) -> JsResult<Value> {
    if matches!(new_target, Value::Undefined) {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            "Promise constructor cannot be invoked without 'new'",
        )));
    }
    if !executor.is_callable() {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            "promise executor must be callable",
        )));
    }

    let prototype = get(&new_target, &Value::static_text(super::PROTOTYPE_KEY))?;
    let promise = PromiseHandle::default();
    if prototype.is_object() {
        promise.0.properties.borrow_mut().prototype = Some(prototype);
    }
    call_executor(&promise, executor, Value::Undefined);
    Ok(Value::Promise(promise))
}

fn call_executor(promise: &PromiseHandle, executor: Value, receiver: Value) {
    let called = Rc::new(Cell::new(false));
    let resolve = {
        let called = called.clone();
        let promise = promise.clone();
        Value::compiled_function(false, move |_, _, values| {
            if !called.replace(true) {
                promise.resolve(values.first().cloned().unwrap_or(Value::Undefined));
            }
            Ok(Value::Undefined)
        }).with_builtin_signature("", 1)
    };
    let reject = {
        let called = called.clone();
        let promise = promise.clone();
        Value::compiled_function(false, move |_, _, values| {
            if !called.replace(true) {
                promise.settle(Err(JsError::Thrown(
                    values.first().cloned().unwrap_or(Value::Undefined),
                )));
            }
            Ok(Value::Undefined)
        }).with_builtin_signature("", 1)
    };
    if let Err(error) = executor.call_with_receiver(receiver, &[resolve, reject.clone()]) {
        let _ = reject.call(&[rejection_reason(error)]);
    }
}

struct FrameWake(usize);

impl Wake for FrameWake {
    fn wake(self: Arc<Self>) {
        enqueue(move || poll_frame(self.0));
    }
}

fn poll_frame(id: usize) {
    let Some(mut frame) = FRAMES.with(|frames| frames.borrow_mut().remove(&id)) else {
        return;
    };
    let waker = Waker::from(Arc::new(FrameWake(id)));
    if frame
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending()
    {
        FRAMES.with(|frames| frames.borrow_mut().insert(id, frame));
    }
}

pub fn spawn(future: impl Future<Output = JsResult<Value>> + 'static) -> Value {
    let result = PromiseHandle::default();
    let target = result.clone();
    let id = NEXT_FRAME.with(|next| {
        let id = next.get();
        next.set(id.checked_add(1).expect("async frame ID overflow"));
        id
    });
    FRAMES.with(|frames| {
        frames.borrow_mut().insert(
            id,
            Box::pin(async move {
                target.finish(future.await);
            }),
        )
    });
    poll_frame(id);
    Value::Promise(result)
}

struct AwaitValue {
    promise: PromiseHandle,
    waiting: bool,
}

impl Future for AwaitValue {
    type Output = JsResult<Value>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        if !self.waiting {
            self.waiting = true;
            self.promise
                .react(Reaction::Resume(context.waker().clone()));
            return Poll::Pending;
        }
        self.promise
            .0
            .state
            .borrow()
            .outcome
            .clone()
            .map_or(Poll::Pending, Poll::Ready)
    }
}

pub(super) fn intrinsic_resolve(value: Value) -> JsResult<PromiseHandle> {
    if let Value::Promise(promise) = &value
        && get(&value, &Value::static_text(super::CONSTRUCTOR_KEY))?.equals(&promise_function())
    {
        return Ok(promise.clone());
    }
    let promise = PromiseHandle::default();
    promise.resolve(value);
    Ok(promise)
}

pub async fn await_value(value: Value) -> JsResult<Value> {
    AwaitValue {
        promise: intrinsic_resolve(value)?,
        waiting: false,
    }.await
}

thread_local! {
    static PROMISE_INTRINSICS: (super::ObjectHandle, Value) = make_promise_intrinsics();
}

pub fn promise_function() -> Value {
    PROMISE_INTRINSICS.with(|(_, c)| c.clone())
}

pub fn promise_prototype() -> Value {
    PROMISE_INTRINSICS.with(|(p, _)| Value::Object(p.clone()))
}

fn new_promise_capability(ctor: &Value) -> JsResult<(Value, Value, Value)> {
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

pub(super) fn species_constructor(obj: &Value, default_ctor: Value) -> JsResult<Value> {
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

fn promise_resolve_with_ctor(ctor: &Value, x: Value) -> JsResult<Value> {
    if matches!(x, Value::Promise(_)) && get(&x, &Value::static_text(super::CONSTRUCTOR_KEY))?.equals(ctor) {
        return Ok(x);
    }
    let (p, res, _) = new_promise_capability(ctor)?;
    res.call(&[x])?;
    Ok(p)
}

fn rejection_reason(err: JsError) -> Value {
    match err {
        JsError::Thrown(value) => value,
        JsError::Runtime(message) => Value::error("Error", message),
    }
}

fn if_abrupt_reject(err: JsError, rej: &Value, cap_p: Value) -> JsResult<Value> {
    let _ = rej.clone().call(&[rejection_reason(err)]);
    Ok(cap_p)
}

#[derive(Clone, Copy)]
enum Combinator {
    All,
    Race,
    AllSettled,
    Any,
}

fn combine(kind: Combinator, ctor: Value, iterable: Value) -> JsResult<Value> {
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

struct CombinatorResults {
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

fn settled_result(value: Value, rejected: bool) -> Value {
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

fn make_promise_intrinsics() -> (super::ObjectHandle, Value) {
    let js = |s: &str| JsText::Owned(Rc::new(s.encode_utf16().collect()));
    let mut proto = super::ObjectStorage {
        prototype: Some(super::object_prototype()),
        ..super::ObjectStorage::default()
    };
    proto.insert_hidden(js("then"), Value::compiled_function(false, |r, _, args| {
        let Value::Promise(p) = r else {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.prototype.then requires a Promise")));
        };
        p.then(args.first().cloned().unwrap_or(Value::Undefined), args.get(1).cloned().unwrap_or(Value::Undefined))
    }).with_builtin_signature("then", 2));
    proto.insert_hidden(js("catch"), Value::compiled_function(false, |r, _, args| {
        let on_rej = args.first().cloned().unwrap_or(Value::Undefined);
        let then_fn = get(&r, &Value::static_text(THEN))?;
        then_fn.call_with_receiver(r, &[Value::Undefined, on_rej])
    }).with_builtin_signature("catch", 1));
    proto.insert_hidden(js("finally"), Value::compiled_function(false, |r, _, args| {
        if !r.is_object() {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise.prototype.finally requires an object")));
        }
        let on_fin = args.first().cloned().unwrap_or(Value::Undefined);
        let ctor = species_constructor(&r, promise_function())?;
        let (then_fn, catch_fn) = if !on_fin.is_callable() {
            (on_fin.clone(), on_fin)
        } else {
            let f1 = on_fin.clone();
            let c1 = ctor.clone();
            let tf = Value::compiled_function(false, move |_, _, a| {
                let val = a.first().cloned().unwrap_or(Value::Undefined);
                let res = f1.clone().call(&[])?;
                let p = promise_resolve_with_ctor(&c1, res)?;
                let ret = Value::compiled_function(false, move |_, _, _| Ok(val.clone()));
                let then_m = get(&p, &Value::static_text(THEN))?;
                then_m.call_with_receiver(p, &[ret])
            });
            let f2 = on_fin;
            let c2 = ctor;
            let cf = Value::compiled_function(false, move |_, _, a| {
                let err = a.first().cloned().unwrap_or(Value::Undefined);
                let res = f2.clone().call(&[])?;
                let p = promise_resolve_with_ctor(&c2, res)?;
                let ret = Value::compiled_function(false, move |_, _, _| Err(JsError::Thrown(err.clone())));
                let then_m = get(&p, &Value::static_text(THEN))?;
                then_m.call_with_receiver(p, &[ret])
            });
            (tf, cf)
        };
        let then_m = get(&r, &Value::static_text(THEN))?;
        then_m.call_with_receiver(r, &[then_fn, catch_fn])
    }).with_builtin_signature("finally", 1));
    proto.symbols.get_or_insert_with(Default::default).define_data(
        super::SYM_TO_STRING_TAG,
        Value::text_vec("Promise".encode_utf16().collect()),
        super::PropertyAttributes { writable: false, enumerable: false, configurable: true },
    );
    let proto_handle = Rc::new(RefCell::new(proto));

    let mut ctor = Value::compiled_function(true, |_, new_target, args| {
        construct(new_target, args.first().cloned().unwrap_or(Value::Undefined))
    }).with_builtin_signature("Promise", 1);

    if let Value::Function(f) = &mut ctor {
        let mut props = f.properties.borrow_mut();
        props.define_data(
            JsText::Static(super::PROTOTYPE_KEY),
            Value::Object(proto_handle.clone()),
            super::PropertyAttributes { writable: false, enumerable: false, configurable: false },
        );
        props.symbols.get_or_insert_with(Default::default).define_accessor(
            super::SYM_SPECIES,
            super::Accessor {
                getter: Value::compiled_function(false, |r, _, _| Ok(r)).with_builtin_signature("get [Symbol.species]", 0),
                setter: Value::Undefined,
            },
            super::PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
        let mut set_fn = |name: &str, len: u8, f_body: fn(Value, &[Value]) -> JsResult<Value>| {
            props.insert_hidden(
                js(name),
                Value::compiled_function(false, move |r, _, args| f_body(r, args)).with_builtin_signature(name, len),
            );
        };
        set_fn("resolve", 1, |r, args| {
            if !r.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Promise.resolve called on non-object")));
            }
            promise_resolve_with_ctor(&r, args.first().cloned().unwrap_or(Value::Undefined))
        });
        set_fn("reject", 1, |r, args| {
            if !r.is_object() {
                return Err(JsError::Thrown(Value::error("TypeError", "Promise.reject called on non-object")));
            }
            let (p, _, rej) = new_promise_capability(&r)?;
            let _ = rej.call(&[args.first().cloned().unwrap_or(Value::Undefined)])?;
            Ok(p)
        });
        set_fn("withResolvers", 0, |r, _| {
            let (p, res, rej) = new_promise_capability(&r)?;
            let obj = Value::object();
            let mk = |s: &str| super::OwnedPropKey::Text(JsText::Owned(Rc::new(s.encode_utf16().collect())));
            super::define_literal_property(&obj, mk("promise"), p, true)?;
            super::define_literal_property(&obj, mk("resolve"), res, true)?;
            super::define_literal_property(&obj, mk("reject"), rej, true)?;
            Ok(obj)
        });
        set_fn("try", 1, |r, args| {
            let (p, res, rej) = new_promise_capability(&r)?;
            let cb = args.first().cloned().unwrap_or(Value::Undefined);
            let rest = args.get(1..).unwrap_or(&[]);
            match cb.call(rest) {
                Ok(v) => { let _ = res.call(&[v])?; }
                Err(JsError::Thrown(v)) => { let _ = rej.call(&[v])?; }
                Err(e) => { let _ = rej.call(&[Value::error("Error", e.to_string())])?; }
            }
            Ok(p)
        });
        set_fn("all", 1, |receiver, args| {
            combine(Combinator::All, receiver, args.first().cloned().unwrap_or(Value::Undefined))
        });
        set_fn("race", 1, |receiver, args| {
            combine(Combinator::Race, receiver, args.first().cloned().unwrap_or(Value::Undefined))
        });
        set_fn("allSettled", 1, |receiver, args| {
            combine(Combinator::AllSettled, receiver, args.first().cloned().unwrap_or(Value::Undefined))
        });
        set_fn("any", 1, |receiver, args| {
            combine(Combinator::Any, receiver, args.first().cloned().unwrap_or(Value::Undefined))
        });
        set_fn("allKeyed", 1, |r, args| {
            let (cap_p, res, rej) = new_promise_capability(&r)?;
            let obj = args.first().cloned().unwrap_or(Value::Undefined);
            if !obj.is_object() {
                return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.allKeyed requires an object")), &rej, cap_p);
            }
            let promise_resolve = match super::get(&r, &Value::text_vec("resolve".encode_utf16().collect())) {
                Ok(v) if v.is_callable() => v,
                Ok(_) => return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.resolve is not callable")), &rej, cap_p),
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let keys = match super::collect_own_property_keys(&obj, true) {
                Ok(k) => k,
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let out_obj = super::object_create(Value::Null)?;
            let remaining = Rc::new(Cell::new(1usize));
            for k in keys {
                let pk = match super::property_key(k.clone()) {
                    Ok(pk) => pk,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if !super::own_property_key(&obj, pk.as_ref()).ok().flatten().is_some_and(|p| p.enumerable) {
                    continue;
                }
                let val = match super::get(&obj, &k) {
                    Ok(v) => v,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                let next_promise = match promise_resolve.clone().call_with_receiver(r.clone(), &[val]) {
                    Ok(p) => p,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                remaining.set(remaining.get() + 1);
                let out_c = out_obj.clone();
                let rem_c = remaining.clone();
                let res_c = res.clone();
                let already = Rc::new(Cell::new(false));
                let on_fulfilled = Value::compiled_function(false, move |_, _, a| {
                    if !already.replace(true) {
                        let _ = super::define_literal_property(&out_c, pk.clone(), a.first().cloned().unwrap_or(Value::Undefined), true);
                        let left = rem_c.get() - 1;
                        rem_c.set(left);
                        if left == 0 {
                            let _ = res_c.clone().call(&[out_c.clone()]);
                        }
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 1);
                let then_fn = match super::get(&next_promise, &Value::text_vec("then".encode_utf16().collect())) {
                    Ok(t) => t,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if let Err(e) = then_fn.call_with_receiver(next_promise, &[on_fulfilled, rej.clone()]) {
                    return if_abrupt_reject(e, &rej, cap_p);
                }
            }
            let left = remaining.get() - 1;
            remaining.set(left);
            if left == 0 {
                let _ = res.call(&[out_obj]);
            }
            Ok(cap_p)
        });
        set_fn("allSettledKeyed", 1, |r, args| {
            let (cap_p, res, rej) = new_promise_capability(&r)?;
            let obj = args.first().cloned().unwrap_or(Value::Undefined);
            if !obj.is_object() {
                return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.allSettledKeyed requires an object")), &rej, cap_p);
            }
            let promise_resolve = match super::get(&r, &Value::text_vec("resolve".encode_utf16().collect())) {
                Ok(v) if v.is_callable() => v,
                Ok(_) => return if_abrupt_reject(JsError::Thrown(Value::error("TypeError", "Promise.resolve is not callable")), &rej, cap_p),
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let keys = match super::collect_own_property_keys(&obj, true) {
                Ok(k) => k,
                Err(e) => return if_abrupt_reject(e, &rej, cap_p),
            };
            let out_obj = super::object_create(Value::Null)?;
            let remaining = Rc::new(Cell::new(1usize));
            for k in keys {
                let pk = match super::property_key(k.clone()) {
                    Ok(pk) => pk,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if !super::own_property_key(&obj, pk.as_ref()).ok().flatten().is_some_and(|p| p.enumerable) {
                    continue;
                }
                let val = match super::get(&obj, &k) {
                    Ok(v) => v,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                let next_promise = match promise_resolve.clone().call_with_receiver(r.clone(), &[val]) {
                    Ok(p) => p,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                remaining.set(remaining.get() + 1);
                let out_f = out_obj.clone();
                let rem_f = remaining.clone();
                let res_f = res.clone();
                let pk_f = pk.clone();
                let already = Rc::new(Cell::new(false));
                let ac2 = already.clone();
                let on_fulfilled = Value::compiled_function(false, move |_, _, a| {
                    if !already.replace(true) {
                        let entry = Value::object();
                        let _ = super::set_property(&entry, &Value::text_vec("status".encode_utf16().collect()), Value::text_vec("fulfilled".encode_utf16().collect()), false);
                        let _ = super::set_property(&entry, &Value::text_vec("value".encode_utf16().collect()), a.first().cloned().unwrap_or(Value::Undefined), false);
                        let _ = super::define_literal_property(&out_f, pk_f.clone(), entry, true);
                        let left = rem_f.get() - 1;
                        rem_f.set(left);
                        if left == 0 { let _ = res_f.clone().call(&[out_f.clone()]); }
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 1);
                let out_r = out_obj.clone();
                let rem_r = remaining.clone();
                let res_r = res.clone();
                let on_rejected = Value::compiled_function(false, move |_, _, a| {
                    if !ac2.replace(true) {
                        let entry = Value::object();
                        let _ = super::set_property(&entry, &Value::text_vec("status".encode_utf16().collect()), Value::text_vec("rejected".encode_utf16().collect()), false);
                        let _ = super::set_property(&entry, &Value::text_vec("reason".encode_utf16().collect()), a.first().cloned().unwrap_or(Value::Undefined), false);
                        let _ = super::define_literal_property(&out_r, pk.clone(), entry, true);
                        let left = rem_r.get() - 1;
                        rem_r.set(left);
                        if left == 0 { let _ = res_r.clone().call(&[out_r.clone()]); }
                    }
                    Ok(Value::Undefined)
                }).with_builtin_signature("", 1);
                let then_fn = match super::get(&next_promise, &Value::text_vec("then".encode_utf16().collect())) {
                    Ok(t) => t,
                    Err(e) => return if_abrupt_reject(e, &rej, cap_p),
                };
                if let Err(e) = then_fn.call_with_receiver(next_promise, &[on_fulfilled, on_rejected]) {
                    return if_abrupt_reject(e, &rej, cap_p);
                }
            }
            let left = remaining.get() - 1;
            remaining.set(left);
            if left == 0 {
                let _ = res.call(&[out_obj]);
            }
            Ok(cap_p)
        });
    }
    proto_handle.borrow_mut().insert_hidden(JsText::Static(super::CONSTRUCTOR_KEY), ctor.clone());
    (proto_handle, ctor)
}
