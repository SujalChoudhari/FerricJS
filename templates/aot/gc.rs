use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
};

use super::{
    ArrayData, ObjectStorage, ProxyData,
    collections::{MapData, SetData},
};

#[derive(Clone)]
enum GcNode {
    Object(Weak<RefCell<ObjectStorage>>),
    Array(Weak<ArrayData>),
    Proxy(Weak<ProxyData>),
    Map(Weak<RefCell<MapData>>),
    Set(Weak<RefCell<SetData>>),
}

impl GcNode {
    fn ptr_id(&self) -> usize {
        match self {
            Self::Object(w) => w.as_ptr() as usize,
            Self::Array(w) => w.as_ptr() as usize,
            Self::Proxy(w) => w.as_ptr() as usize,
            Self::Map(w) => w.as_ptr() as usize,
            Self::Set(w) => w.as_ptr() as usize,
        }
    }

    fn strong_count(&self) -> usize {
        match self {
            Self::Object(w) => w.strong_count(),
            Self::Array(w) => w.strong_count(),
            Self::Proxy(w) => w.strong_count(),
            Self::Map(w) => w.strong_count(),
            Self::Set(w) => w.strong_count(),
        }
    }

    fn trace_children(&self, out: &mut Vec<usize>) {
        match self {
            Self::Object(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.borrow().trace_gc(out);
                }
            }
            Self::Array(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.trace_gc(out);
                }
            }
            Self::Proxy(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.private_elements.borrow().trace_gc(out);
                    if let Some(t) = rc.target.borrow().as_ref() {
                        t.trace_gc(out);
                    }
                    if let Some(h) = rc.handler.borrow().as_ref() {
                        h.trace_gc(out);
                    }
                }
            }
            Self::Map(w) => {
                if let Some(rc) = w.upgrade() {
                    for (k, v) in &rc.borrow().entries {
                        k.trace_gc(out);
                        v.trace_gc(out);
                    }
                }
            }
            Self::Set(w) => {
                if let Some(rc) = w.upgrade() {
                    for v in &rc.borrow().entries {
                        v.trace_gc(out);
                    }
                }
            }
        }
    }

    fn clear_for_gc(&self) {
        match self {
            Self::Object(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.borrow_mut().clear_for_gc();
                }
            }
            Self::Array(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.clear_for_gc();
                }
            }
            Self::Proxy(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.private_elements.borrow_mut().clear_for_gc();
                    *rc.target.borrow_mut() = None;
                    *rc.handler.borrow_mut() = None;
                }
            }
            Self::Map(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.borrow_mut().entries.clear();
                }
            }
            Self::Set(w) => {
                if let Some(rc) = w.upgrade() {
                    rc.borrow_mut().entries.clear();
                }
            }
        }
    }
}

thread_local! {
    static GC_NODES: RefCell<Vec<GcNode>> = const { RefCell::new(Vec::new()) };
    static GC_ALLOC_COUNTER: Cell<usize> = const { Cell::new(0) };
    static FINALIZATION_CLEANUPS: RefCell<Vec<Box<dyn Fn()>>> = const { RefCell::new(Vec::new()) };
}

fn maybe_register(node: GcNode) {
    let should_collect = GC_ALLOC_COUNTER.with(|c| {
        let next = c.get() + 1;
        c.set(next);
        next % 4096 == 0
    });
    GC_NODES.with(|nodes| nodes.borrow_mut().push(node));
    if should_collect {
        collect();
    }
}

pub fn register_object(obj: &Rc<RefCell<ObjectStorage>>) {
    maybe_register(GcNode::Object(Rc::downgrade(obj)));
}

pub fn register_array(arr: &Rc<ArrayData>) {
    maybe_register(GcNode::Array(Rc::downgrade(arr)));
}

pub fn register_proxy(proxy: &Rc<ProxyData>) {
    maybe_register(GcNode::Proxy(Rc::downgrade(proxy)));
}

pub fn register_map(map: &Rc<RefCell<MapData>>) {
    maybe_register(GcNode::Map(Rc::downgrade(map)));
}

pub fn register_set(set: &Rc<RefCell<SetData>>) {
    maybe_register(GcNode::Set(Rc::downgrade(set)));
}

pub fn register_finalizer(cleanup: Box<dyn Fn()>) {
    FINALIZATION_CLEANUPS.with(|list| list.borrow_mut().push(cleanup));
}

pub fn collect() -> usize {
    let live: Vec<GcNode> = GC_NODES.with(|nodes| {
        let mut nodes = nodes.borrow_mut();
        nodes.retain(|n| n.strong_count() > 0);
        nodes.clone()
    });
    if live.is_empty() {
        run_finalizers();
        return 0;
    }

    let mut internal_counts: HashMap<usize, usize> = HashMap::with_capacity(live.len());
    let mut children_map: HashMap<usize, Vec<usize>> = HashMap::with_capacity(live.len());
    let mut node_map: HashMap<usize, GcNode> = HashMap::with_capacity(live.len());

    let mut buf = Vec::new();
    for node in &live {
        let id = node.ptr_id();
        node_map.insert(id, node.clone());
        buf.clear();
        node.trace_children(&mut buf);
        for &child in &buf {
            *internal_counts.entry(child).or_insert(0) += 1;
        }
        children_map.insert(id, buf.clone());
    }

    // Any node with external references (strong_count > internal_counts) is a root.
    let mut marked: HashSet<usize> = HashSet::with_capacity(live.len());
    let mut worklist: Vec<usize> = Vec::new();
    for node in &live {
        let id = node.ptr_id();
        let internal = internal_counts.get(&id).copied().unwrap_or(0);
        if node.strong_count() > internal && marked.insert(id) {
            worklist.push(id);
        }
    }

    while let Some(id) = worklist.pop() {
        if let Some(children) = children_map.get(&id) {
            for &child in children {
                if node_map.contains_key(&child) && marked.insert(child) {
                    worklist.push(child);
                }
            }
        }
    }

    let mut collected = 0;
    for node in &live {
        if !marked.contains(&node.ptr_id()) {
            node.clear_for_gc();
            collected += 1;
        }
    }

    GC_NODES.with(|nodes| {
        nodes.borrow_mut().retain(|n| n.strong_count() > 0);
    });
    run_finalizers();
    collected
}

fn run_finalizers() {
    FINALIZATION_CLEANUPS.with(|list| {
        for f in list.borrow().iter() {
            f();
        }
    });
}
