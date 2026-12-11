use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use super::{JsError, JsResult, Value, get};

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
    while let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().pop_front()) {
        job();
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

#[derive(Clone, Default)]
pub struct PromiseHandle(Rc<RefCell<PromiseState>>);

impl PromiseHandle {
    pub fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn react(&self, reaction: Reaction) {
        let mut state = self.0.borrow_mut();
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
        let mut state = self.0.borrow_mut();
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
        let Value::Promise(other) = value else {
            if matches!(value, Value::Object(_) | Value::Function(_) | Value::Namespace(_)) {
                let then = get(&value, &Value::static_text(&[116, 104, 101, 110]));
                match then {
                    Ok(then @ Value::Function(_)) => {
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
            return;
        };
        if self.same(&other) {
            self.settle(Err(JsError::Thrown(Value::error(
                "TypeError",
                "a promise cannot resolve to itself",
            ))));
        } else {
            let target = self.clone();
            // Resolving with another promise schedules an adoption job.
            enqueue(move || {
                other.react(Reaction::Call(Box::new(move |outcome| {
                    target.settle(outcome);
                })))
            });
        }
    }

    pub(super) fn finish(&self, outcome: JsResult<Value>) {
        match outcome {
            Ok(value) => self.resolve(value),
            Err(error) => self.settle(Err(error)),
        }
    }

    pub fn then(self, fulfilled: Value, rejected: Value) -> Value {
        let next = Self::default();
        let target = next.clone();
        self.react(Reaction::Call(Box::new(move |outcome| {
            let outcome = match outcome {
                Ok(value) if matches!(fulfilled, Value::Function(_)) => fulfilled.call(&[value]),
                Err(JsError::Thrown(value)) if matches!(rejected, Value::Function(_)) => {
                    rejected.call(&[value])
                }
                outcome => outcome,
            };
            target.finish(outcome);
        })));
        Value::Promise(next)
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

pub fn rejected(value: Value) -> Value {
    let promise = PromiseHandle::default();
    promise.settle(Err(JsError::Thrown(value)));
    Value::Promise(promise)
}

pub fn construct(executor: Value) -> JsResult<Value> {
    if !matches!(executor, Value::Function(_)) {
        return Err(JsError::Thrown(Value::error(
            "TypeError",
            "promise executor must be callable",
        )));
    }
    let promise = PromiseHandle::default();
    call_executor(&promise, executor, Value::Undefined);
    Ok(Value::Promise(promise))
}

fn call_executor(promise: &PromiseHandle, executor: Value, receiver: Value) {
    let called = Rc::new(Cell::new(false));
    let resolve = {
        let called = called.clone();
        let promise = promise.clone();
        Value::function(move |values| {
            if !called.replace(true) {
                promise.resolve(values.first().cloned().unwrap_or(Value::Undefined));
            }
            Ok(Value::Undefined)
        })
    };
    let reject = {
        let called = called.clone();
        let promise = promise.clone();
        Value::function(move |values| {
            if !called.replace(true) {
                promise.settle(Err(JsError::Thrown(
                    values.first().cloned().unwrap_or(Value::Undefined),
                )));
            }
            Ok(Value::Undefined)
        })
    };
    if let Err(error) = executor.call_with_receiver(receiver, &[resolve, reject])
        && !called.replace(true)
    {
        promise.settle(Err(error));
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
            .borrow()
            .outcome
            .clone()
            .map_or(Poll::Pending, Poll::Ready)
    }
}

pub fn await_value(value: Value) -> impl Future<Output = JsResult<Value>> {
    let Value::Promise(promise) = resolved(value) else {
        unreachable!();
    };
    AwaitValue {
        promise,
        waiting: false,
    }
}

pub fn promise_function() -> Value {
    let ctor = Value::compiled_function(true, |_, new_target, args| {
        if matches!(new_target, Value::Undefined) {
            return Err(JsError::Thrown(Value::error("TypeError", "Promise constructor cannot be invoked without 'new'")));
        }
        construct(args.first().cloned().unwrap_or(Value::Undefined))
    });
    let set_fn = |name: &str, f: fn(&[Value]) -> JsResult<Value>| {
        let _ = super::set_property(&ctor, &Value::text_vec(name.encode_utf16().collect()), Value::function(f), false);
    };
    set_fn("resolve", |args| Ok(resolved(args.first().cloned().unwrap_or(Value::Undefined))));
    set_fn("reject", |args| Ok(rejected(args.first().cloned().unwrap_or(Value::Undefined))));
    set_fn("withResolvers", |_| {
        let p = PromiseHandle::default();
        let called = Rc::new(Cell::new(false));
        let res = {
            let p = p.clone();
            let called = called.clone();
            Value::function(move |args| {
                if !called.replace(true) {
                    p.resolve(args.first().cloned().unwrap_or(Value::Undefined));
                }
                Ok(Value::Undefined)
            })
        };
        let rej = {
            let p = p.clone();
            let called = called.clone();
            Value::function(move |args| {
                if !called.replace(true) {
                    p.settle(Err(JsError::Thrown(args.first().cloned().unwrap_or(Value::Undefined))));
                }
                Ok(Value::Undefined)
            })
        };
        let obj = Value::object();
        super::set_property(&obj, &Value::text_vec("promise".encode_utf16().collect()), Value::Promise(p), false)?;
        super::set_property(&obj, &Value::text_vec("resolve".encode_utf16().collect()), res, false)?;
        super::set_property(&obj, &Value::text_vec("reject".encode_utf16().collect()), rej, false)?;
        Ok(obj)
    });
    set_fn("try", |args| {
        let cb = args.first().cloned().unwrap_or(Value::Undefined);
        let rest = args.get(1..).unwrap_or(&[]);
        match cb.call(rest) {
            Ok(v) => Ok(resolved(v)),
            Err(JsError::Thrown(v)) => Ok(rejected(v)),
            Err(e) => Ok(rejected(Value::error("Error", e.to_string()))),
        }
    });
    set_fn("all", |args| {
        let iterable = args.first().cloned().unwrap_or(Value::Undefined);
        let mut iter = match super::get_iterator(&iterable) {
            Ok(it) => it,
            Err(JsError::Thrown(e)) => return Ok(rejected(e)),
            Err(e) => return Err(e),
        };
        let mut items = Vec::new();
        while let Some(item) = iter.step()? { items.push(item); }
        if items.is_empty() { return Ok(resolved(Value::array(Vec::new()))); }
        let out = PromiseHandle::default();
        let results = Rc::new(RefCell::new(vec![Value::Undefined; items.len()]));
        let remaining = Rc::new(Cell::new(items.len()));
        for (i, item) in items.into_iter().enumerate() {
            let p = match item {
                Value::Promise(p) => p,
                other => {
                    let p = PromiseHandle::default();
                    p.resolve(other);
                    p
                }
            };
            let out_c = out.clone();
            let res_c = results.clone();
            let rem_c = remaining.clone();
            p.observe(move |r| match r {
                Ok(v) => {
                    res_c.borrow_mut()[i] = v;
                    let left = rem_c.get() - 1;
                    rem_c.set(left);
                    if left == 0 {
                        let final_vec = res_c.borrow().clone();
                        out_c.resolve(Value::array(final_vec));
                    }
                }
                Err(e) => out_c.settle(Err(e)),
            });
        }
        Ok(Value::Promise(out))
    });
    set_fn("race", |args| {
        let iterable = args.first().cloned().unwrap_or(Value::Undefined);
        let mut iter = match super::get_iterator(&iterable) {
            Ok(it) => it,
            Err(JsError::Thrown(e)) => return Ok(rejected(e)),
            Err(e) => return Err(e),
        };
        let out = PromiseHandle::default();
        while let Some(item) = iter.step()? {
            let p = match item {
                Value::Promise(p) => p,
                other => {
                    let p = PromiseHandle::default();
                    p.resolve(other);
                    p
                }
            };
            let out_c = out.clone();
            p.observe(move |r| out_c.settle(r));
        }
        Ok(Value::Promise(out))
    });
    set_fn("allSettled", |args| {
        let iterable = args.first().cloned().unwrap_or(Value::Undefined);
        let mut iter = match super::get_iterator(&iterable) {
            Ok(it) => it,
            Err(JsError::Thrown(e)) => return Ok(rejected(e)),
            Err(e) => return Err(e),
        };
        let mut items = Vec::new();
        while let Some(item) = iter.step()? { items.push(item); }
        if items.is_empty() { return Ok(resolved(Value::array(Vec::new()))); }
        let out = PromiseHandle::default();
        let results = Rc::new(RefCell::new(vec![Value::Undefined; items.len()]));
        let remaining = Rc::new(Cell::new(items.len()));
        for (i, item) in items.into_iter().enumerate() {
            let p = match item {
                Value::Promise(p) => p,
                other => {
                    let p = PromiseHandle::default();
                    p.resolve(other);
                    p
                }
            };
            let out_c = out.clone();
            let res_c = results.clone();
            let rem_c = remaining.clone();
            p.observe(move |r| {
                let entry = Value::object();
                match r {
                    Ok(v) => {
                        let _ = super::set_property(&entry, &Value::text_vec("status".encode_utf16().collect()), Value::text_vec("fulfilled".encode_utf16().collect()), false);
                        let _ = super::set_property(&entry, &Value::text_vec("value".encode_utf16().collect()), v, false);
                    }
                    Err(e) => {
                        let reason = match e {
                            JsError::Thrown(v) => v,
                            JsError::Runtime(m) => Value::error("Error", m),
                        };
                        let _ = super::set_property(&entry, &Value::text_vec("status".encode_utf16().collect()), Value::text_vec("rejected".encode_utf16().collect()), false);
                        let _ = super::set_property(&entry, &Value::text_vec("reason".encode_utf16().collect()), reason, false);
                    }
                }
                res_c.borrow_mut()[i] = entry;
                let left = rem_c.get() - 1;
                rem_c.set(left);
                if left == 0 {
                    let final_vec = res_c.borrow().clone();
                    out_c.resolve(Value::array(final_vec));
                }
            });
        }
        Ok(Value::Promise(out))
    });
    set_fn("any", |args| {
        let iterable = args.first().cloned().unwrap_or(Value::Undefined);
        let mut iter = match super::get_iterator(&iterable) {
            Ok(it) => it,
            Err(JsError::Thrown(e)) => return Ok(rejected(e)),
            Err(e) => return Err(e),
        };
        let mut items = Vec::new();
        while let Some(item) = iter.step()? { items.push(item); }
        if items.is_empty() {
            return Ok(rejected(Value::error("AggregateError", "All promises were rejected")));
        }
        let out = PromiseHandle::default();
        let errors = Rc::new(RefCell::new(vec![Value::Undefined; items.len()]));
        let remaining = Rc::new(Cell::new(items.len()));
        for (i, item) in items.into_iter().enumerate() {
            let p = match item {
                Value::Promise(p) => p,
                other => {
                    let p = PromiseHandle::default();
                    p.resolve(other);
                    p
                }
            };
            let out_c = out.clone();
            let err_c = errors.clone();
            let rem_c = remaining.clone();
            p.observe(move |r| match r {
                Ok(v) => out_c.resolve(v),
                Err(e) => {
                    let reason = match e {
                        JsError::Thrown(v) => v,
                        JsError::Runtime(m) => Value::error("Error", m),
                    };
                    err_c.borrow_mut()[i] = reason;
                    let left = rem_c.get() - 1;
                    rem_c.set(left);
                    if left == 0 {
                        let err = super::create_error("AggregateError", Some(Value::text_vec("All promises were rejected".encode_utf16().collect())), None);
                        let _ = super::set_property(&err, &Value::text_vec("errors".encode_utf16().collect()), Value::array(err_c.borrow().clone()), false);
                        out_c.settle(Err(JsError::Thrown(err)));
                    }
                }
            });
        }
        Ok(Value::Promise(out))
    });
    ctor
}
