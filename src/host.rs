//! Explicit standalone host modules. Creating a Boa context does not install them.
use std::{
    cell::RefCell,
    fmt::Display,
    fs,
    io::{self, Read, Write},
    rc::Rc,
    time::{Duration, Instant},
};

use boa_engine::{
    Context, JsNativeError, JsResult, JsString, JsValue, NativeFunction,
    gc::{Finalize, Trace},
    job::NativeAsyncJob,
    js_string,
    module::{
        MapModuleLoader, Module, ModuleLoader, ModuleRequest, Referrer, SyntheticModuleInitializer,
    },
    object::{
        JsObject, ObjectInitializer,
        builtins::{JsArray, JsUint8Array},
    },
    property::Attribute,
};

type Callback = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

const CLI: &[(&str, usize, Callback)] = &[
    ("args", 0, args),
    ("readStdin", 0, read_stdin),
    ("writeStdout", 1, write_stdout),
    ("writeStderr", 1, write_stderr),
    ("exit", 1, exit),
];
const FS: &[(&str, usize, Callback)] = &[("readText", 1, read_text), ("writeText", 2, write_text)];
const CSV: &[(&str, usize, Callback)] = &[("parse", 1, parse_csv)];
const MODULES: &[(&str, &[(&str, usize, Callback)])] =
    &[("ferric:cli", CLI), ("ferric:fs", FS), ("ferric:csv", CSV)];

pub fn standalone_exports() -> impl Iterator<Item = (&'static str, Vec<&'static str>)> {
    MODULES
        .iter()
        .map(|(name, exports)| (*name, exports.iter().map(|(name, _, _)| *name).collect()))
}

/// Install standalone capabilities into a loader chosen by the host.
pub fn install_standalone(loader: &HostModuleLoader, context: &mut Context) {
    for (name, functions) in MODULES {
        loader.insert(name, native_module(functions, context));
    }
}

/// A host can register a module explicitly. Its callbacks run only upon a JS call.
pub fn native_module(
    exports: &'static [(&'static str, usize, Callback)],
    context: &mut Context,
) -> Module {
    let names = exports
        .iter()
        .map(|(name, _, _)| JsString::from(*name))
        .collect::<Vec<_>>();
    Module::synthetic(
        &names,
        SyntheticModuleInitializer::from_copy_closure(move |module, context| {
            for &(name, arity, callback) in exports {
                let name = JsString::from(name);
                let function = NativeFunction::from_copy_closure(move |this, args, context| {
                    if args.len() != arity {
                        return Err(JsNativeError::typ()
                            .with_message(format!(
                                "expected {arity} arguments, received {}",
                                args.len()
                            ))
                            .into());
                    }
                    callback(this, args, context)
                })
                .to_js_function(context.realm());
                module.set_export(&name, function.into())?;
            }
            Ok(())
        }),
        None,
        None,
        context,
    )
}

/// An initially empty module loader for sources and explicitly registered host APIs.
#[derive(Default)]
pub struct HostModuleLoader {
    modules: Rc<MapModuleLoader>,
}

impl HostModuleLoader {
    pub fn insert(&self, name: impl AsRef<str>, module: Module) {
        self.modules.insert(name, module);
    }
}

impl ModuleLoader for HostModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let name = request.specifier().to_std_string_escaped();
        if !request.attributes().is_empty() {
            return Err(JsNativeError::typ()
                .with_message(format!("import attributes are unsupported for {name:?}"))
                .into());
        }
        self.modules
            .clone()
            .load_imported_module(referrer, request, context)
            .await
            .map_err(|error| {
                JsNativeError::typ()
                    .with_message(format!("unavailable import {name:?}: {error}"))
                    .into()
            })
    }
}

pub trait NativeValue: Sized {
    fn from_js(value: &JsValue, context: &mut Context) -> JsResult<Self>;
    fn into_js(self, context: &mut Context) -> JsResult<JsValue>;
}

pub fn argument<T: NativeValue>(
    args: &[JsValue],
    index: usize,
    context: &mut Context,
) -> JsResult<T> {
    let value = args
        .get(index)
        .ok_or_else(|| JsNativeError::typ().with_message("missing argument"))?;
    T::from_js(value, context).map_err(|error| {
        JsNativeError::typ()
            .with_message(format!("argument {}: {error}", index + 1))
            .into()
    })
}

pub fn native_result<T: NativeValue, E: Display>(
    result: Result<T, E>,
    context: &mut Context,
) -> JsResult<JsValue> {
    result.map_err(io_error)?.into_js(context)
}

impl NativeValue for f64 {
    fn from_js(value: &JsValue, _: &mut Context) -> JsResult<Self> {
        value
            .as_number()
            .ok_or_else(|| JsNativeError::typ().with_message("expected number").into())
    }
    fn into_js(self, _: &mut Context) -> JsResult<JsValue> {
        Ok(self.into())
    }
}

impl NativeValue for bool {
    fn from_js(value: &JsValue, _: &mut Context) -> JsResult<Self> {
        value
            .as_boolean()
            .ok_or_else(|| JsNativeError::typ().with_message("expected boolean").into())
    }
    fn into_js(self, _: &mut Context) -> JsResult<JsValue> {
        Ok(self.into())
    }
}

impl NativeValue for String {
    fn from_js(value: &JsValue, _: &mut Context) -> JsResult<Self> {
        value
            .as_string()
            .ok_or_else(|| JsNativeError::typ().with_message("expected string"))?
            .to_std_string()
            .map_err(|_| {
                JsNativeError::typ()
                    .with_message("expected a string representable as UTF-8")
                    .into()
            })
    }
    fn into_js(self, _: &mut Context) -> JsResult<JsValue> {
        Ok(JsString::from(self.as_str()).into())
    }
}

impl NativeValue for Vec<u8> {
    fn from_js(value: &JsValue, context: &mut Context) -> JsResult<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| JsNativeError::typ().with_message("expected Uint8Array"))?;
        JsUint8Array::from_object(object)?.to_vec(context)
    }
    fn into_js(self, context: &mut Context) -> JsResult<JsValue> {
        Ok(JsUint8Array::from_iter(self, context)?.into())
    }
}

fn io_error(error: impl Display) -> boa_engine::JsError {
    JsNativeError::error()
        .with_message(error.to_string())
        .into()
}

fn args(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let values = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map(|value| JsValue::from(JsString::from(value.as_str())))
                .map_err(|_| io_error("process argument is not valid UTF-8"))
        })
        .collect::<JsResult<Vec<_>>>()?;
    Ok(JsArray::from_iter(values, context).into())
}

fn read_stdin(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let mut text = String::new();
    io::stdin()
        .lock()
        .read_to_string(&mut text)
        .map_err(io_error)?;
    Ok(JsString::from(text.as_str()).into())
}

fn write_stdout(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    io::stdout()
        .lock()
        .write_all(argument::<String>(args, 0, context)?.as_bytes())
        .map_err(io_error)?;
    Ok(JsValue::undefined())
}

fn write_stderr(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    io::stderr()
        .lock()
        .write_all(argument::<String>(args, 0, context)?.as_bytes())
        .map_err(io_error)?;
    Ok(JsValue::undefined())
}

fn exit(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let code = argument::<f64>(args, 0, context)?;
    if !(0.0..=255.0).contains(&code) || code.fract() != 0.0 {
        return Err(JsNativeError::range()
            .with_message("exit status must be an integer from 0 to 255")
            .into());
    }
    io::stdout().lock().flush().map_err(io_error)?;
    io::stderr().lock().flush().map_err(io_error)?;
    std::process::exit(code as i32)
}

fn read_text(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let path = argument::<String>(args, 0, context)?;
    fs::read_to_string(&path)
        .map_err(|error| io_error(format!("{path}: {error}")))?
        .into_js(context)
}

fn write_text(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let path = argument::<String>(args, 0, context)?;
    let text = argument::<String>(args, 1, context)?;
    fs::write(&path, text).map_err(|error| io_error(format!("{path}: {error}")))?;
    Ok(JsValue::undefined())
}

fn parse_csv(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = argument::<String>(args, 0, context)?;
    validate_csv_quotes(&text)?;
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(io_error)?;
        let row = JsArray::from_iter(
            record
                .iter()
                .map(|field| JsValue::from(JsString::from(field))),
            context,
        );
        rows.push(JsValue::from(row));
    }
    Ok(JsArray::from_iter(rows, context).into())
}

// The csv crate deliberately accepts malformed quoting. The standalone module
// requires quotes at the beginning of a field and a closing quote before EOF.
fn validate_csv_quotes(text: &str) -> JsResult<()> {
    #[derive(Clone, Copy)]
    enum Field {
        Start,
        Unquoted,
        Quoted,
        Closed,
    }

    let mut state = Field::Start;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (index, byte) in text.bytes().enumerate() {
        state = match (state, byte) {
            (Field::Start | Field::Closed, b'"') => Field::Quoted,
            (Field::Quoted, b'"') => Field::Closed,
            (Field::Quoted, _) => Field::Quoted,
            (_, b',' | b'\r' | b'\n') => Field::Start,
            (Field::Closed, _) | (Field::Unquoted, b'"') => {
                return Err(io_error(format!("invalid CSV quote at byte {}", index + 1)));
            }
            _ => Field::Unquoted,
        };
    }
    if matches!(state, Field::Quoted) {
        return Err(io_error("unterminated quoted CSV field"));
    }
    Ok(())
}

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
