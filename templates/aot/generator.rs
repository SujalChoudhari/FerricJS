use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use super::{
    JsError, JsResult, JsText, PropertyAttributes, SYM_ASYNC_ITERATOR, SYM_ITERATOR,
    SYM_TO_STRING_TAG, Value, iter_result, promise,
};

#[derive(Default)]
pub struct GeneratorChannel {
    pub yielded: RefCell<Option<Value>>,
    pub sent: RefCell<Option<JsResult<Value>>>,
    pub return_val: RefCell<Option<Value>>,
}

struct ReturnSignal(Value);

pub fn yield_value(
    channel: Rc<GeneratorChannel>,
    value: Value,
) -> impl Future<Output = JsResult<Value>> {
    struct YieldFuture {
        channel: Rc<GeneratorChannel>,
        value: Option<Value>,
        emitted: bool,
    }

    impl Future for YieldFuture {
        type Output = JsResult<Value>;

        fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            if !self.emitted {
                self.emitted = true;
                *self.channel.yielded.borrow_mut() = Some(self.value.take().unwrap_or(Value::Undefined));
                return Poll::Pending;
            }
            if let Some(sent) = self.channel.sent.borrow_mut().take() {
                return Poll::Ready(sent);
            }
            Poll::Ready(Ok(Value::Undefined))
        }
    }

    YieldFuture {
        channel,
        value: Some(value),
        emitted: false,
    }
}

struct NoopWake;
impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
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
        Rc::new(move |sent: JsResult<Value>, is_return: bool| -> JsResult<Value> {
            if done.get() {
                if is_return {
                    return Ok(iter_result(sent.unwrap_or(Value::Undefined), true));
                }
                return match sent {
                    Ok(_) => Ok(iter_result(Value::Undefined, true)),
                    Err(e) => Err(e),
                };
            }
            if !started.replace(true) {
                if is_return {
                    done.set(true);
                    *state.borrow_mut() = None;
                    return Ok(iter_result(sent.unwrap_or(Value::Undefined), true));
                }
                if let Err(e) = sent {
                    done.set(true);
                    *state.borrow_mut() = None;
                    return Err(e);
                }
            } else if is_return {
                done.set(true);
                *state.borrow_mut() = None;
                return Ok(iter_result(sent.unwrap_or(Value::Undefined), true));
            } else {
                *channel.sent.borrow_mut() = Some(sent);
            }
            *channel.yielded.borrow_mut() = None;
            let mut fut_opt = state.borrow_mut().take();
            let Some(mut fut) = fut_opt.take() else {
                done.set(true);
                return Ok(iter_result(Value::Undefined, true));
            };
            let waker = Waker::from(Arc::new(NoopWake));
            let mut cx = Context::from_waker(&waker);
            match fut.as_mut().poll(&mut cx) {
                Poll::Pending => {
                    *state.borrow_mut() = Some(fut);
                    let val = channel.yielded.borrow_mut().take().unwrap_or(Value::Undefined);
                    Ok(iter_result(val, false))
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

    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut s = storage.borrow_mut();
        s.prototype = Some(super::extras::iterator_prototype());
        let step_next = step.clone();
        s.insert_hidden(
            JsText::Owned(Rc::new("next".encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| {
                step_next(Ok(args.first().cloned().unwrap_or(Value::Undefined)), false)
            }).with_builtin_signature("next", 1),
        );
        let step_ret = step.clone();
        s.insert_hidden(
            JsText::Owned(Rc::new("return".encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| {
                step_ret(Ok(args.first().cloned().unwrap_or(Value::Undefined)), true)
            }).with_builtin_signature("return", 1),
        );
        let step_throw = step;
        s.insert_hidden(
            JsText::Owned(Rc::new("throw".encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| {
                let err = args.first().cloned().unwrap_or(Value::Undefined);
                step_throw(Err(JsError::Thrown(err)), false)
            }).with_builtin_signature("throw", 1),
        );
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ITERATOR,
            Value::compiled_function(false, |r, _, _| Ok(r)),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("Generator".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }
    obj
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
        Rc::new(move |sent: JsResult<Value>, is_return: bool| -> Value {
            let state = state.clone();
            let done = done.clone();
            let started = started.clone();
            let channel = channel.clone();
            promise::spawn(async move {
                if done.get() {
                    if is_return {
                        return Ok(iter_result(sent.unwrap_or(Value::Undefined), true));
                    }
                    return match sent {
                        Ok(_) => Ok(iter_result(Value::Undefined, true)),
                        Err(e) => Err(e),
                    };
                }
                if !started.replace(true) {
                    if is_return {
                        done.set(true);
                        *state.borrow_mut() = None;
                        return Ok(iter_result(sent.unwrap_or(Value::Undefined), true));
                    }
                    if let Err(e) = sent {
                        done.set(true);
                        *state.borrow_mut() = None;
                        return Err(e);
                    }
                } else if is_return {
                    done.set(true);
                    *state.borrow_mut() = None;
                    return Ok(iter_result(sent.unwrap_or(Value::Undefined), true));
                } else {
                    *channel.sent.borrow_mut() = Some(sent);
                }

                struct PollGenStep {
                    state: Rc<RefCell<Option<Pin<Box<dyn Future<Output = JsResult<Value>>>>>>>,
                    done: Rc<Cell<bool>>,
                    channel: Rc<GeneratorChannel>,
                }
                impl Future for PollGenStep {
                    type Output = JsResult<Value>;
                    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                        *self.channel.yielded.borrow_mut() = None;
                        let mut fut_opt = self.state.borrow_mut().take();
                        let Some(mut fut) = fut_opt.take() else {
                            self.done.set(true);
                            return Poll::Ready(Ok(iter_result(Value::Undefined, true)));
                        };
                        match fut.as_mut().poll(cx) {
                            Poll::Pending => {
                                *self.state.borrow_mut() = Some(fut);
                                if let Some(val) = self.channel.yielded.borrow_mut().take() {
                                    Poll::Ready(Ok(iter_result(val, false)))
                                } else {
                                    Poll::Pending
                                }
                            }
                            Poll::Ready(Ok(val)) => {
                                self.done.set(true);
                                Poll::Ready(Ok(iter_result(val, true)))
                            }
                            Poll::Ready(Err(err)) => {
                                self.done.set(true);
                                Poll::Ready(Err(err))
                            }
                        }
                    }
                }
                PollGenStep { state, done, channel }.await
            })
        })
    };

    let obj = Value::object();
    if let Value::Object(storage) = &obj {
        let mut s = storage.borrow_mut();
        s.prototype = Some(super::extras::iterator_prototype());
        let step_next = step.clone();
        s.insert_hidden(
            JsText::Owned(Rc::new("next".encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| {
                Ok(step_next(Ok(args.first().cloned().unwrap_or(Value::Undefined)), false))
            }).with_builtin_signature("next", 1),
        );
        let step_ret = step.clone();
        s.insert_hidden(
            JsText::Owned(Rc::new("return".encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| {
                Ok(step_ret(Ok(args.first().cloned().unwrap_or(Value::Undefined)), true))
            }).with_builtin_signature("return", 1),
        );
        let step_throw = step;
        s.insert_hidden(
            JsText::Owned(Rc::new("throw".encode_utf16().collect())),
            Value::compiled_function(false, move |_, _, args| {
                let err = args.first().cloned().unwrap_or(Value::Undefined);
                Ok(step_throw(Err(JsError::Thrown(err)), false))
            }).with_builtin_signature("throw", 1),
        );
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_ASYNC_ITERATOR,
            Value::compiled_function(false, |r, _, _| Ok(r)),
            PropertyAttributes { writable: true, enumerable: false, configurable: true },
        );
        s.symbols.get_or_insert_with(Default::default).define_data(
            SYM_TO_STRING_TAG,
            Value::text_vec("AsyncGenerator".encode_utf16().collect()),
            PropertyAttributes { writable: false, enumerable: false, configurable: true },
        );
    }
    obj
}
