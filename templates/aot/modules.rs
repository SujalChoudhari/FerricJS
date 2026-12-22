// Evaluation of a linked native module graph with top-level await.
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use std::path::{Component, Path, PathBuf};

use super::{Binding, JsError, JsResult, Value, promise};

type Bindings = Rc<[Binding]>;
type SyncBody = fn(&[Binding], &[Binding]) -> JsResult<()>;
type AsyncBody = fn(Bindings, Bindings) -> Value;

#[derive(Clone, Copy)]
pub enum Body {
    Sync(SyncBody),
    Async(AsyncBody),
    Error(&'static str),
    Script,
}

pub struct Module {
    pub body: Body,
    pub dependencies: &'static [usize],
    pub path: &'static str,
    pub namespace: usize,
    pub literal_imports: &'static [(&'static str, usize)],
}

#[derive(Default)]
struct Record {
    discovery: Option<usize>,
    meta: Option<Value>,
    ancestor: usize,
    cycle_root: Option<usize>,
    async_order: Option<usize>,
    pending: usize,
    parents: Vec<usize>,
    result: Option<JsResult<()>>,
    waiters: Vec<(usize, promise::PromiseHandle)>,
}

struct State {
    modules: &'static [Module],
    records: Vec<Record>,
    bindings: Bindings,
    globals: Bindings,
    next_async_order: usize,
}

struct Traversal {
    stack: Vec<usize>,
    next_index: usize,
}

thread_local! {
    static GRAPH: RefCell<Option<Rc<RefCell<State>>>> = const { RefCell::new(None) };
    static RUNTIME_LOADER: RefCell<Option<fn(&str, &str) -> Value>> = const { RefCell::new(None) };
}

pub fn set_runtime_loader(loader: fn(&str, &str) -> Value) {
    RUNTIME_LOADER.with(|cell| *cell.borrow_mut() = Some(loader));
}

impl State {
    fn new(modules: &'static [Module], bindings: Bindings, globals: Bindings) -> Self {
        Self {
            modules,
            records: (0..modules.len()).map(|_| Record::default()).collect(),
            bindings,
            globals,
            next_async_order: 0,
        }
    }

    fn set_result(&mut self, index: usize, result: JsResult<()>) {
        let record = &mut self.records[index];
        record.result = Some(result.clone());
        for (target, promise) in std::mem::take(&mut record.waiters) {
            promise.finish(
                result
                    .clone()
                    .and_then(|()| self.bindings[self.modules[target].namespace].get())
                    .map_err(import_error),
            );
        }
    }

    fn reject(&mut self, index: usize, error: JsError) {
        let mut pending = vec![index];
        while let Some(module) = pending.pop() {
            if self.records[module].result.is_none() {
                self.set_result(module, Err(error.clone()));
                pending.extend(&self.records[module].parents);
            }
        }
    }

    fn finish(
        &mut self,
        index: usize,
        outcome: JsResult<()>,
        ready: &mut BTreeSet<(usize, usize)>,
    ) {
        if self.records[index].result.is_some() {
            return;
        }
        if let Err(error) = outcome {
            self.reject(index, error);
            return;
        }
        self.set_result(index, Ok(()));
        for parent_index in 0..self.records[index].parents.len() {
            let parent = self.records[index].parents[parent_index];
            let record = &mut self.records[parent];
            if record.result.is_none() {
                record.pending -= 1;
                if record.pending == 0 {
                    ready.insert((record.async_order.expect("async parent order"), parent));
                }
            }
        }
    }
}

fn start(state: &Rc<RefCell<State>>, index: usize) -> Option<JsResult<()>> {
    let (body, bindings, globals) = {
        let state = state.borrow();
        (
            state.modules[index].body,
            state.bindings.clone(),
            state.globals.clone(),
        )
    };
    match body {
        Body::Script => Some(Ok(())),
        Body::Error(reason) => Some(Err(JsError::Thrown(Value::error("SyntaxError", reason)))),
        Body::Sync(run) => Some(run(&bindings, &globals)),
        Body::Async(run) => {
            let Value::Promise(pending) = run(bindings, globals) else {
                unreachable!("native async module bodies return a promise");
            };
            let state = state.clone();
            pending.observe(move |outcome| {
                let mut ready = BTreeSet::new();
                state
                    .borrow_mut()
                    .finish(index, outcome.map(|_| ()), &mut ready);
                // Synchronous ancestors made ready by this job run in the
                // same job, ordered by the time their async evaluation began.
                while let Some((_, index)) = ready.pop_first() {
                    let waiting = state.borrow().records[index].result.is_none();
                    if waiting && let Some(result) = start(&state, index) {
                        state.borrow_mut().finish(index, result, &mut ready);
                    }
                }
            });
            None
        }
    }
}

// Linkage is already known, but evaluation computes cycle roots as it
// traverses from the requested entry. Async edges into a finished traversal
// point at its cycle root, while edges within the traversal target the member.
fn visit(state: &Rc<RefCell<State>>, index: usize, walk: &mut Traversal) -> JsResult<()> {
    let (dependencies, discovery) = {
        let mut state = state.borrow_mut();
        let record = &mut state.records[index];
        if record.discovery.is_some() {
            let root = record.cycle_root.unwrap_or(index);
            if let Some(result) = &state.records[root].result {
                return result.clone();
            }
            return Ok(());
        }
        let discovery = walk.next_index;
        walk.next_index += 1;
        record.discovery = Some(discovery);
        record.ancestor = discovery;
        walk.stack.push(index);
        (state.modules[index].dependencies, discovery)
    };

    for &dependency in dependencies {
        visit(state, dependency, walk)?;
        let mut state = state.borrow_mut();
        let dependency = match state.records[dependency].cycle_root {
            Some(root) => root,
            None => {
                let ancestor = state.records[dependency].ancestor;
                state.records[index].ancestor = state.records[index].ancestor.min(ancestor);
                dependency
            }
        };
        let record = &mut state.records[dependency];
        if record.result.is_none() && record.async_order.is_some() {
            record.parents.push(index);
            state.records[index].pending += 1;
        }
    }

    let pending = {
        let mut state = state.borrow_mut();
        let pending = state.records[index].pending;
        if pending > 0 || matches!(state.modules[index].body, Body::Async(_)) {
            state.records[index].async_order = Some(state.next_async_order);
            state.next_async_order += 1;
        }
        pending
    };
    if pending == 0
        && let Some(result) = start(state, index)
    {
        result?;
        state.borrow_mut().set_result(index, Ok(()));
    }

    let mut state = state.borrow_mut();
    if state.records[index].ancestor == discovery {
        while let Some(member) = walk.stack.pop() {
            state.records[member].cycle_root = Some(index);
            if member == index {
                break;
            }
        }
    }
    Ok(())
}

fn validate_graph(modules: &[Module], index: usize, seen: &mut BTreeSet<usize>) -> JsResult<()> {
    if seen.insert(index) {
        let module = &modules[index];
        if let Body::Error(reason) = module.body {
            return Err(JsError::Thrown(Value::error("SyntaxError", reason)));
        }
        for &dependency in module.dependencies {
            validate_graph(modules, dependency, seen)?;
        }
    }
    Ok(())
}

fn evaluate_root(state: &Rc<RefCell<State>>, entry: usize) -> JsResult<()> {
    {
        let state = state.borrow();
        if state.records[entry].discovery.is_none() {
            validate_graph(state.modules, entry, &mut BTreeSet::new())?;
        }
    }
    let mut walk = Traversal {
        stack: Vec::new(),
        next_index: 0,
    };
    if let Err(error) = visit(state, entry, &mut walk) {
        let mut state = state.borrow_mut();
        for index in walk.stack {
            state.records[index].cycle_root = Some(entry);
            state.set_result(index, Err(error.clone()));
        }
        return Err(error);
    }
    Ok(())
}

pub fn evaluate(
    modules: &'static [Module],
    entry: Option<usize>,
    bindings: Bindings,
    globals: Bindings,
) -> JsResult<()> {
    let state = Rc::new(RefCell::new(State::new(modules, bindings, globals)));
    GRAPH.with(|graph| *graph.borrow_mut() = Some(state.clone()));
    let Some(entry) = entry else { return Ok(()) };
    let traversal = evaluate_root(&state, entry);
    promise::drain_jobs();
    traversal?;
    state.borrow().records[entry]
        .result
        .clone()
        .unwrap_or_else(|| {
            Err("top-level await remained pending after the native job queue drained".into())
        })
}

fn import_target(modules: &[Module], referrer: usize, request: &str) -> Option<usize> {
    if matches!(request, "ferric:cli" | "ferric:fs") {
        return modules.iter().position(|module| module.path == request);
    }
    if !request.starts_with("./") && !request.starts_with("../") {
        return None;
    }
    if let Some((_, target)) = modules[referrer]
        .literal_imports
        .iter()
        .find(|(specifier, _)| *specifier == request)
    {
        return Some(*target);
    }
    let base = Path::new(modules[referrer].path).parent()?;
    let joined = base.join(request);
    let mut path = PathBuf::new();
    for component in joined.components() {
        if component == Component::ParentDir {
            path.pop();
        } else if component != Component::CurDir {
            path.push(component);
        }
    }
    modules
        .iter()
        .position(|module| !matches!(module.body, Body::Script) && Path::new(module.path) == path)
}

fn import_error(error: JsError) -> JsError {
    match error {
        JsError::Runtime(message) => JsError::Thrown(Value::error("Error", message)),
        error => error,
    }
}

fn import_request(value: Value, options: Value) -> JsResult<String> {
    let text = super::to_primitive(value, Some("string"))?.primitive_text()?;
    let text = String::from_utf16(&text)
        .map_err(|_| JsError::Thrown(Value::error("TypeError", "invalid module specifier")))?;
    if !matches!(options, Value::Undefined) {
        if !options.is_object() {
            return Err(JsError::Thrown(Value::error(
                "TypeError",
                "import options must be an object",
            )));
        }
        let attributes = super::get(&options, &Value::static_text(&[119, 105, 116, 104]))?;
        if !matches!(attributes, Value::Undefined) {
            if !attributes.is_object()
                || super::object_keys(attributes)?.array_handle()?.len() != 0.0
            {
                return Err(JsError::Thrown(Value::error(
                    "TypeError",
                    "unsupported import attributes",
                )));
            }
        }
    }
    Ok(text)
}

pub fn import_meta(referrer: usize) -> JsResult<Value> {
    let state = GRAPH.with(|graph| graph.borrow().clone())
        .ok_or("import.meta is unavailable before module evaluation")?;
    let mut state = state.borrow_mut();
    if let Some(meta) = &state.records[referrer].meta {
        return Ok(meta.clone());
    }
    let path = state.modules[referrer].path;
    let mut url = String::from("file://");
    if !path.starts_with('/') {
        url.push('/');
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            url.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(url, "%{byte:02X}").unwrap();
        }
    }
    let meta = super::object_create(Value::Null)?;
    super::set_property(
        &meta,
        &Value::static_text(&[117, 114, 108]),
        Value::text_vec(url.encode_utf16().collect()),
        true,
    )?;
    state.records[referrer].meta = Some(meta.clone());
    Ok(meta)
}

pub fn import(referrer: Option<usize>, operands: JsResult<(Value, Value)>) -> Value {
    let result = promise::PromiseHandle::default();
    let value = Value::Promise(result.clone());
    let request = match operands.and_then(|(specifier, options)| import_request(specifier, options)) {
        Ok(request) => request,
        Err(error) => {
            result.finish(Err(import_error(error)));
            return value;
        }
    };
    promise::enqueue(move || {
        let state = GRAPH.with(|graph| graph.borrow().clone());
        let Some((state, referrer)) = state.zip(referrer) else {
            result.finish(Err(JsError::Thrown(Value::error(
                "TypeError",
                format!("module {request:?} is unavailable in the compiled graph"),
            ))));
            return;
        };
        let target = import_target(state.borrow().modules, referrer, &request);
        let Some(target) = target else {
            let referrer_path = state.borrow().modules[referrer].path;
            if let Some(loader) = RUNTIME_LOADER.with(|cell| *cell.borrow()) {
                let loaded = loader(referrer_path, &request);
                if let Value::Promise(pending) = loaded {
                    pending.observe(move |outcome| result.finish(outcome));
                } else {
                    result.finish(Ok(loaded));
                }
                return;
            }
            result.finish(Err(JsError::Thrown(Value::error(
                "TypeError",
                format!("module {request:?} is unavailable in the compiled graph"),
            ))));
            return;
        };
        if let Err(error) = evaluate_root(&state, target) {
            result.finish(Err(import_error(error)));
            return;
        }
        let mut state = state.borrow_mut();
        let root = state.records[target].cycle_root.unwrap_or(target);
        if let Some(outcome) = state.records[root].result.clone() {
            result.finish(
                outcome.and_then(|()| state.bindings[state.modules[target].namespace].get())
                    .map_err(import_error),
            );
        } else {
            state.records[root].waiters.push((target, result));
        }
    });
    value
}
