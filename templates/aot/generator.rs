use std::{
    cell::{Cell, RefCell},
    future::{Future, poll_fn},
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use super::{
    JsError, JsResult, JsText, ObjectStorage, SYM_ASYNC_ITERATOR,
    Value, get, get_iterator, get_iterator_from_method, iter_result, promise,
};

#[derive(Default)]
pub struct GeneratorChannel {
    yielded: RefCell<Option<Value>>,
    sent: RefCell<Option<JsResult<Resume>>>,
}

pub enum Resume {
    Next(Value),
    Return(Value),
}

pub async fn yield_value(
    channel: Rc<GeneratorChannel>,
    value: Value,
) -> JsResult<Resume> {
    yield_result(channel, iter_result(value, false)).await
}

pub async fn yield_async_value(channel: Rc<GeneratorChannel>, value: Value) -> JsResult<Resume> {
    let value = promise::await_value(value).await?;
    match yield_value(channel, value).await? {
        Resume::Return(value) => Ok(Resume::Return(promise::await_value(value).await?)),
        next => Ok(next),
    }
}

fn yield_result(
    channel: Rc<GeneratorChannel>,
    result: Value,
) -> impl Future<Output = JsResult<Resume>> {
    let mut result = Some(result);
    poll_fn(move |_| {
        if let Some(result) = result.take() {
            *channel.yielded.borrow_mut() = Some(result);
            return Poll::Pending;
        }
        channel.sent.borrow_mut().take().map_or(Poll::Pending, Poll::Ready)
    })
}

const THROW: &[u16] = &[116, 104, 114, 111, 119];
const RETURN: &[u16] = &[114, 101, 116, 117, 114, 110];
const DONE: &[u16] = &[100, 111, 110, 101];
const VALUE: &[u16] = &[118, 97, 108, 117, 101];

fn validate_result(result: &Value) -> JsResult<()> {
    if result.is_object() {
        Ok(())
    } else {
        Err(JsError::Thrown(Value::error("TypeError", "Iterator result is not an object")))
    }
}

pub async fn yield_delegate(
    channel: Rc<GeneratorChannel>,
    target: Value,
    asynchronous: bool,
) -> JsResult<Resume> {
    let (mut iter, sync_fallback) = if asynchronous {
        let method = get(&target, &Value::Symbol(SYM_ASYNC_ITERATOR))?;
        if matches!(method, Value::Undefined | Value::Null) {
            (get_iterator(&target)?, true)
        } else {
            (get_iterator_from_method(&target, method)?, false)
        }
    } else {
        (get_iterator(&target)?, false)
    };
    let await_result = asynchronous && !sync_fallback;
    // The initial normal completion supplies undefined to the cached next method.
    let mut received = Ok(Resume::Next(Value::Undefined));
    loop {
        let (result, returning) = match received {
            Ok(Resume::Next(value)) => (
                iter.next_method.clone().call_with_receiver(iter.iterator.clone(), &[value])?,
                false,
            ),
            Ok(Resume::Return(value)) => {
                let method = get(&iter.iterator, &Value::static_text(RETURN))?;
                if matches!(method, Value::Undefined | Value::Null) {
                    let value = if await_result {
                        promise::await_value(value).await?
                    } else {
                        value
                    };
                    return Ok(Resume::Return(value));
                }
                (method.call_with_receiver(iter.iterator.clone(), &[value])?, true)
            }
            Err(JsError::Thrown(value)) => {
                let method = get(&iter.iterator, &Value::static_text(THROW))?;
                if matches!(method, Value::Undefined | Value::Null) {
                    if await_result {
                        let close = get(&iter.iterator, &Value::static_text(RETURN))?;
                        if !matches!(close, Value::Undefined | Value::Null) {
                            let result = close.call_with_receiver(iter.iterator.clone(), &[])?;
                            validate_result(&promise::await_value(result).await?)?;
                        }
                    } else {
                        iter.close()?;
                    }
                    return Err(JsError::Thrown(Value::error("TypeError", "Iterator has no throw method")));
                }
                (method.call_with_receiver(iter.iterator.clone(), &[value])?, false)
            }
            Err(error) => return Err(error),
        };
        let result = if await_result {
            promise::await_value(result).await?
        } else {
            result
        };
        validate_result(&result)?;
        let done = get(&result, &Value::static_text(DONE))?.truthy();
        if !asynchronous && !done {
            // Synchronous delegation exposes the original iterator result.
            received = yield_result(channel.clone(), result).await;
            continue;
        }

        let mut value = get(&result, &Value::static_text(VALUE))?;
        if sync_fallback {
            value = match promise::await_value(value).await {
                Ok(value) => value,
                Err(error) => {
                    if !done && !returning {
                        let _ = iter.close();
                    }
                    return Err(error);
                }
            };
        }
        if done {
            return Ok(if returning {
                Resume::Return(value)
            } else {
                Resume::Next(value)
            });
        }
        received = yield_async_value(channel.clone(), value).await;
    }
}

struct NoopWake;
impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
}

pub(super) type GeneratorStep = Rc<dyn Fn(JsResult<Resume>) -> JsResult<Value>>;

thread_local! {
    static GENERATOR_PROTOTYPE: Value = make_generator_prototype(false);
    static ASYNC_GENERATOR_PROTOTYPE: Value = make_generator_prototype(true);
}

thread_local! {
    static GENERATOR_FUNCTION_PROTOTYPE: Value = make_function_kind_prototype("GeneratorFunction", Some(false));
    static ASYNC_FUNCTION_PROTOTYPE: Value = make_function_kind_prototype("AsyncFunction", None);
    static ASYNC_GENERATOR_FUNCTION_PROTOTYPE: Value = make_function_kind_prototype("AsyncGeneratorFunction", Some(true));
}

fn make_function_kind_prototype(tag: &str, generator: Option<bool>) -> Value {
    let mut storage = ObjectStorage { prototype: Some(super::function_prototype()), ..Default::default() };
    storage.set_to_string_tag(tag);
    if let Some(asynchronous) = generator {
        storage.define_data(
            JsText::Static(super::PROTOTYPE_KEY),
            generator_prototype(asynchronous),
            super::PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }
    Value::Object(Rc::new(RefCell::new(storage)))
}

pub(super) fn function_kind_prototype(asynchronous: bool, generator: bool) -> Value {
    match (asynchronous, generator) {
        (false, true) => GENERATOR_FUNCTION_PROTOTYPE.with(Clone::clone),
        (true, false) => ASYNC_FUNCTION_PROTOTYPE.with(Clone::clone),
        (true, true) => ASYNC_GENERATOR_FUNCTION_PROTOTYPE.with(Clone::clone),
        (false, false) => super::function_prototype(),
    }
}

fn make_generator_prototype(asynchronous: bool) -> Value {
    let (parent, tag) = if asynchronous {
        (super::extras::async_iterator_prototype(), "AsyncGenerator")
    } else {
        (super::extras::iterator_prototype(), "Generator")
    };
    let mut proto = ObjectStorage { prototype: Some(parent), ..ObjectStorage::default() };
    proto.set_to_string_tag(tag);
    type ResumeMethod = fn(Value) -> JsResult<Resume>;
    for (name, resume) in [
        ("next", (|value| Ok(Resume::Next(value))) as ResumeMethod),
        ("return", |value| Ok(Resume::Return(value))),
        ("throw", |value| Err(JsError::Thrown(value))),
    ] {
        proto.insert_hidden(
            JsText::Owned(Rc::new(name.encode_utf16().collect())),
            Value::compiled_function(false, move |receiver, _, args| {
                let step = match receiver {
                    Value::Object(storage) => {
                        let storage = storage.borrow();
                        storage.generator_step.as_ref().and_then(|(is_async, step)| {
                            (*is_async == asynchronous).then(|| step.clone())
                        })
                    }
                    _ => None,
                };
                if let Some(step) = step {
                    return step(resume(super::argument(args, 0)));
                }
                let error = JsError::Thrown(Value::error("TypeError", "Incompatible generator receiver"));
                if asynchronous {
                    Ok(promise::spawn(async move { Err(error) }))
                } else {
                    Err(error)
                }
            }).with_builtin_signature(name, 1),
        );
    }
    Value::Object(Rc::new(RefCell::new(proto)))
}

pub(super) fn generator_prototype(asynchronous: bool) -> Value {
    if asynchronous {
        ASYNC_GENERATOR_PROTOTYPE.with(Clone::clone)
    } else {
        GENERATOR_PROTOTYPE.with(Clone::clone)
    }
}

fn generator_object(asynchronous: bool, step: GeneratorStep) -> Value {
    let prototype = generator_prototype(asynchronous);
    let generator = Value::object();
    if let Value::Object(storage) = &generator {
        let mut storage = storage.borrow_mut();
        storage.prototype = Some(prototype);
        storage.generator_step = Some((asynchronous, step));
    }
    generator
}

pub fn spawn_generator(
    channel: Rc<GeneratorChannel>,
    future: impl Future<Output = JsResult<Value>> + 'static,
) -> Value {
    let state = Rc::new(RefCell::new(Some(Box::pin(future) as Pin<Box<dyn Future<Output = JsResult<Value>>>>)));
    let done = Rc::new(Cell::new(false));
    let started = Rc::new(Cell::new(false));

    let step = {
        let state = state.clone();
        let done = done.clone();
        let started = started.clone();
        let channel = channel.clone();
        Rc::new(move |sent: JsResult<Resume>| -> JsResult<Value> {
            if done.get() {
                return completed(sent);
            }
            if state.borrow().is_none() {
                return Err(JsError::Thrown(Value::error("TypeError", "Generator is already running")));
            }
            if started.replace(true) {
                *channel.sent.borrow_mut() = Some(sent);
            } else if !matches!(sent, Ok(Resume::Next(_))) {
                done.set(true);
                *state.borrow_mut() = None;
                return completed(sent);
            }
            *channel.yielded.borrow_mut() = None;
            let mut fut = state.borrow_mut().take().expect("generator is suspended");
            let waker = Waker::from(Arc::new(NoopWake));
            let mut cx = Context::from_waker(&waker);
            match fut.as_mut().poll(&mut cx) {
                Poll::Pending => {
                    *state.borrow_mut() = Some(fut);
                    Ok(channel.yielded.borrow_mut().take().expect("synchronous generator suspended without yielding"))
                }
                Poll::Ready(Ok(val)) => {
                    done.set(true);
                    Ok(iter_result(val, true))
                }
                Poll::Ready(Err(err)) => {
                    done.set(true);
                    Err(err)
                }
            }
        })
    };

    generator_object(false, step)
}

fn completed(sent: JsResult<Resume>) -> JsResult<Value> {
    let value = match sent? {
        Resume::Next(_) => Value::Undefined,
        Resume::Return(value) => value,
    };
    Ok(iter_result(value, true))
}

async fn completed_async(sent: JsResult<Resume>) -> JsResult<Value> {
    match sent? {
        Resume::Next(_) => Ok(iter_result(Value::Undefined, true)),
        Resume::Return(value) => Ok(iter_result(promise::await_value(value).await?, true)),
    }
}

pub fn spawn_async_generator(
    channel: Rc<GeneratorChannel>,
    future: impl Future<Output = JsResult<Value>> + 'static,
) -> Value {
    let state = Rc::new(RefCell::new(Some(Box::pin(future) as Pin<Box<dyn Future<Output = JsResult<Value>>>>)));
    let done = Rc::new(Cell::new(false));
    let started = Rc::new(Cell::new(false));

    let step = {
        let state = state.clone();
        let done = done.clone();
        let started = started.clone();
        let channel = channel.clone();
        let tail = Rc::new(RefCell::new(None::<promise::PromiseHandle>));
        Rc::new(move |sent: JsResult<Resume>| -> Value {
            let state = state.clone();
            let done = done.clone();
            let started = started.clone();
            let channel = channel.clone();
            let tail = tail.clone();
            // Publish this request before polling JS that may enqueue another one.
            let gate = promise::PromiseHandle::default();
            let previous = tail.borrow_mut().replace(gate.clone());
            promise::spawn(async move {
                if let Some(previous) = previous {
                    promise::await_value(Value::Promise(previous)).await?;
                }
                let result = async {
                    if done.get() {
                        return completed_async(sent).await;
                    }
                    if started.replace(true) {
                        *channel.sent.borrow_mut() = Some(sent);
                    } else if !matches!(sent, Ok(Resume::Next(_))) {
                        done.set(true);
                        *state.borrow_mut() = None;
                        return completed_async(sent).await;
                    }

                    poll_fn(|cx| {
                        let mut future = state.borrow_mut().take().expect("generator is suspended");
                        match future.as_mut().poll(cx) {
                            Poll::Pending => {
                                *state.borrow_mut() = Some(future);
                                channel.yielded.borrow_mut().take().map_or(Poll::Pending, |result| {
                                    Poll::Ready(Ok(result))
                                })
                            }
                            Poll::Ready(result) => {
                                done.set(true);
                                Poll::Ready(result.map(|value| iter_result(value, true)))
                            }
                        }
                    }).await
                }.await;
                if tail.borrow().as_ref().is_some_and(|last| last.same(&gate)) {
                    *tail.borrow_mut() = None;
                }
                gate.finish(Ok(Value::Undefined));
                result
            })
        })
    };

    generator_object(true, Rc::new(move |sent| Ok(step(sent))))
}
