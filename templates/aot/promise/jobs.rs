use super::*;

pub fn drain_jobs() {
    loop {
        if let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().pop_front()) {
            job();
            continue;
        }
        let (settled, next_deadline) = crate::runtime::typed_array::expire_atomic_waiters();
        if !settled {
            let Some(deadline) = next_deadline else { break };
            std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
        }
    }
}

pub enum Reaction {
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
pub struct PromiseState {
    outcome: Option<JsResult<Value>>,
    reactions: Vec<Reaction>,
}

pub struct PromiseInner {
    state: RefCell<PromiseState>,
    pub properties: RefCell<crate::runtime::ObjectStorage>,
}

#[derive(Clone)]
pub struct PromiseHandle(pub Rc<PromiseInner>);

impl Default for PromiseHandle {
    fn default() -> Self {
        Self(Rc::new(PromiseInner {
            state: RefCell::default(),
            properties: RefCell::new(crate::runtime::ObjectStorage {
                prototype: Some(promise_prototype()),
                ..crate::runtime::ObjectStorage::default()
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

    pub fn finish(&self, outcome: JsResult<Value>) {
        match outcome {
            Ok(value) => self.resolve(value),
            Err(error) => self.settle(Err(error)),
        }
    }

    pub fn then(self, fulfilled: Value, rejected: Value) -> JsResult<Value> {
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

pub fn construct(new_target: Value, executor: Value) -> JsResult<Value> {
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

    let prototype = get(&new_target, &Value::static_text(crate::runtime::PROTOTYPE_KEY))?;
    let promise = PromiseHandle::default();
    if prototype.is_object() {
        promise.0.properties.borrow_mut().prototype = Some(prototype);
    }
    call_executor(&promise, executor, Value::Undefined);
    Ok(Value::Promise(promise))
}

pub fn call_executor(promise: &PromiseHandle, executor: Value, receiver: Value) {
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

pub struct FrameWake(usize);

impl Wake for FrameWake {
    fn wake(self: Arc<Self>) {
        enqueue(move || poll_frame(self.0));
    }
}

pub fn poll_frame(id: usize) {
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

pub struct AwaitValue {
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

pub fn intrinsic_resolve(value: Value) -> JsResult<PromiseHandle> {
    if let Value::Promise(promise) = &value
        && get(&value, &Value::static_text(crate::runtime::CONSTRUCTOR_KEY))?.equals(&promise_function())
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
    static PROMISE_INTRINSICS: (crate::runtime::ObjectHandle, Value) = make_promise_intrinsics();
}

