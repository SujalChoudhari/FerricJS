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
