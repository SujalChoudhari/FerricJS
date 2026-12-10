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

struct State {
    modules: &'static [Module],
    bindings: Bindings,
    globals: Bindings,
    parents: Vec<Vec<usize>>,
    pending: Vec<usize>,
    active: Vec<bool>,
    results: Vec<Option<JsResult<()>>>,
}

impl State {
    fn new(modules: &'static [Module], bindings: Bindings, globals: Bindings) -> Self {
        let mut parents = vec![Vec::new(); modules.len()];
        for (index, module) in modules.iter().enumerate() {
            for &dependency in module.dependencies {
                parents[dependency].push(index);
            }
        }
        Self {
            modules,
            bindings,
            globals,
            parents,
            pending: modules
                .iter()
                .map(|module| module.dependencies.len())
                .collect(),
            active: vec![false; modules.len()],
            results: vec![None; modules.len()],
        }
    }

    fn reject(&mut self, index: usize, error: JsError) {
        let mut pending = vec![index];
        while let Some(module) = pending.pop() {
            if self.results[module].is_none() {
                self.results[module] = Some(Err(error.clone()));
                pending.extend(&self.parents[module]);
            }
        }
    }

    fn finish(&mut self, index: usize, outcome: JsResult<()>, ready: &mut BTreeSet<usize>) {
        match outcome {
            Err(error) => self.reject(index, error),
            Ok(()) => {
                self.results[index] = Some(Ok(()));
                for &parent in &self.parents[index] {
                    if self.results[parent].is_none() {
                        self.pending[parent] -= 1;
                        if self.active[parent] && self.pending[parent] == 0 {
                            ready.insert(parent);
                        }
                    }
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
                // Ready ancestors run in DFS evaluation order in this job.
                while let Some(index) = ready.pop_first() {
                    let waiting = state.borrow().results[index].is_none();
                    if waiting && let Some(result) = start(&state, index) {
                        state.borrow_mut().finish(index, result, &mut ready);
                    }
                }
            });
            None
        }
    }
}

pub fn evaluate(modules: &'static [Module], bindings: Bindings, globals: Bindings) -> JsResult<()> {
    let state = Rc::new(RefCell::new(State::new(modules, bindings, globals)));
    for index in 0..modules.len() {
        let pending = {
            let mut state = state.borrow_mut();
            state.active[index] = true;
            state.pending[index]
        };
        if pending == 0
            && let Some(result) = start(&state, index)
        {
            if let Err(error) = result {
                promise::drain_jobs();
                return Err(error);
            }
            state
                .borrow_mut()
                .finish(index, Ok(()), &mut BTreeSet::new());
        }
    }
    promise::drain_jobs();
    state
        .borrow_mut()
        .results
        .last_mut()
        .and_then(Option::take)
        .unwrap_or_else(|| {
            Err("top-level await remained pending after the native job queue drained".into())
        })
}
