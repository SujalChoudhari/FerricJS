use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use boa_engine::{
    Context, JsNativeError, JsResult, JsValue, NativeFunction,
    gc::{Finalize, Trace},
    job::NativeAsyncJob,
    js_string,
    object::{JsObject, ObjectInitializer},
    property::Attribute,
};

struct TimerEntry {
    id: u64,
    due: Instant,
    callback: JsObject,
    args: Vec<JsValue>,
}

struct EventLoopState {
    origin: Instant,
    next_id: u64,
    timers: Vec<TimerEntry>,
}

#[derive(Clone)]
struct EventLoopHandle(Rc<RefCell<EventLoopState>>);

impl Finalize for EventLoopHandle {}

// SAFETY: EventLoopHandle holds an external Rc<RefCell<EventLoopState>> owned by the host;
// scheduled JsObject callbacks are treated as external roots until fired or cleared.
unsafe impl Trace for EventLoopHandle {
    boa_engine::gc::empty_trace!();
}

/// Embedder-driven browser-style event loop providing `setTimeout`,
/// `clearTimeout`, `queueMicrotask`, and `performance.now()`.
#[derive(Clone)]
pub struct HostEventLoop {
    state: Rc<RefCell<EventLoopState>>,
}

impl Default for HostEventLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl HostEventLoop {
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(EventLoopState {
                origin: Instant::now(),
                next_id: 1,
                timers: Vec::new(),
            })),
        }
    }

    pub fn pending_timers(&self) -> usize {
        self.state.borrow().timers.len()
    }

    /// Install `setTimeout`, `clearTimeout`, `queueMicrotask`, and
    /// `performance.now()` on `context` without exposing filesystem or CLI APIs.
    pub fn install(&self, context: &mut Context) -> JsResult<()> {
        let handle = EventLoopHandle(self.state.clone());

        let set_timeout = NativeFunction::from_copy_closure_with_captures(
            |_, args, state, context| {
                let callback = args
                    .first()
                    .and_then(JsValue::as_object)
                    .filter(|obj| obj.is_callable())
                    .ok_or_else(|| {
                        JsNativeError::typ().with_message("setTimeout requires a callable callback")
                    })?;
                let delay_ms = args
                    .get(1)
                    .map(|v| v.to_number(context))
                    .transpose()?
                    .unwrap_or(0.0);
                let clamped_ms = if delay_ms.is_finite() && delay_ms > 0.0 {
                    delay_ms.min(86_400_000.0) as u64
                } else {
                    0
                };
                let forwarded = if args.len() > 2 {
                    args[2..].to_vec()
                } else {
                    Vec::new()
                };
                let mut inner = state.0.borrow_mut();
                let id = inner.next_id;
                inner.next_id += 1;
                inner.timers.push(TimerEntry {
                    id,
                    due: Instant::now() + Duration::from_millis(clamped_ms),
                    callback,
                    args: forwarded,
                });
                Ok(JsValue::from(id as f64))
            },
            handle.clone(),
        );
        context.register_global_callable(js_string!("setTimeout"), 1, set_timeout)?;

        let clear_timeout = NativeFunction::from_copy_closure_with_captures(
            |_, args, state, context| {
                if let Some(id_val) = args.first() {
                    let id_num = id_val.to_number(context)?;
                    if id_num.is_finite() && id_num >= 1.0 {
                        let target_id = id_num as u64;
                        state.0.borrow_mut().timers.retain(|t| t.id != target_id);
                    }
                }
                Ok(JsValue::undefined())
            },
            handle.clone(),
        );
        context.register_global_callable(js_string!("clearTimeout"), 1, clear_timeout)?;

        let queue_microtask = NativeFunction::from_fn_ptr(|_, args, context| {
            let callback = args
                .first()
                .and_then(JsValue::as_object)
                .filter(|obj| obj.is_callable())
                .ok_or_else(|| {
                    JsNativeError::typ().with_message("queueMicrotask requires a callable callback")
                })?;
            let job = NativeAsyncJob::new(async move |context| {
                let mut ctx = context.borrow_mut();
                callback.call(&JsValue::undefined(), &[], &mut ctx)
            });
            context.enqueue_job(job.into());
            Ok(JsValue::undefined())
        });
        context.register_global_callable(js_string!("queueMicrotask"), 1, queue_microtask)?;

        let perf_now = NativeFunction::from_copy_closure_with_captures(
            |_, _, state, _| {
                let elapsed = state.0.borrow().origin.elapsed().as_secs_f64() * 1000.0;
                Ok(JsValue::from(elapsed))
            },
            handle,
        );
        let perf = ObjectInitializer::new(context)
            .function(perf_now, js_string!("now"), 0)
            .build();
        context.register_global_property(
            js_string!("performance"),
            perf,
            Attribute::WRITABLE | Attribute::CONFIGURABLE,
        )?;

        Ok(())
    }

    /// Drain all microtasks and scheduled timers until the event loop is idle.
    pub fn run_until_idle(&self, context: &mut Context) -> JsResult<()> {
        context.run_jobs()?;
        loop {
            let next = {
                let mut inner = self.state.borrow_mut();
                if inner.timers.is_empty() {
                    None
                } else {
                    let best_idx = inner
                        .timers
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, t)| (t.due, t.id))
                        .map(|(i, _)| i)
                        .unwrap();
                    Some(inner.timers.remove(best_idx))
                }
            };
            let Some(timer) = next else {
                break;
            };
            let now = Instant::now();
            if timer.due > now {
                std::thread::sleep(timer.due - now);
            }
            timer
                .callback
                .call(&JsValue::undefined(), &timer.args, context)?;
            context.run_jobs()?;
        }
        Ok(())
    }
}
