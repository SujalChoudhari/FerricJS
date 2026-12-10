// Evaluation of a linked native module graph with top-level await.
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use super::{Binding, JsError, JsResult, Value, promise};

type Bindings = Rc<[Binding]>;
type SyncBody = fn(&[Binding], &[Binding]) -> JsResult<()>;
type AsyncBody = fn(Bindings, Bindings) -> Value;

#[derive(Clone, Copy)]
pub enum Body {
    Sync(SyncBody),
    Async(AsyncBody),
}

pub struct Module {
    pub body: Body,
    pub dependencies: &'static [usize],
}

#[derive(Default)]
struct Record {
    discovery: Option<usize>,
    ancestor: usize,
    cycle_root: Option<usize>,
    async_order: Option<usize>,
    pending: usize,
    parents: Vec<usize>,
    result: Option<JsResult<()>>,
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

    fn reject(&mut self, index: usize, error: JsError) {
        let mut pending = vec![index];
        while let Some(module) = pending.pop() {
            let record = &mut self.records[module];
            if record.result.is_none() {
                record.result = Some(Err(error.clone()));
                pending.extend(&record.parents);
            }
        }
    }

    fn finish(
        &mut self,
        index: usize,
        outcome: JsResult<()>,
        ready: &mut BTreeSet<(usize, usize)>,
    ) {
        if let Err(error) = outcome {
            self.reject(index, error);
            return;
        }
        self.records[index].result = Some(Ok(()));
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
        state.borrow_mut().records[index].result = Some(Ok(()));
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

pub fn evaluate(
    modules: &'static [Module],
    entry: usize,
    bindings: Bindings,
    globals: Bindings,
) -> JsResult<()> {
    let state = Rc::new(RefCell::new(State::new(modules, bindings, globals)));
    let mut walk = Traversal {
        stack: Vec::new(),
        next_index: 0,
    };
    if let Err(error) = visit(&state, entry, &mut walk) {
        for index in walk.stack {
            state.borrow_mut().records[index].result = Some(Err(error.clone()));
        }
        promise::drain_jobs();
        return Err(error);
    }
    promise::drain_jobs();
    state.borrow().records[entry]
        .result
        .clone()
        .unwrap_or_else(|| {
            Err("top-level await remained pending after the native job queue drained".into())
        })
}
