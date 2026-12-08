use std::{cell::Cell, path::Path};

use boa_engine::{JsData, NativeFunction, js_string, object::JsObject};
use boa_gc::{Finalize, Trace, force_collect};
use ferricjs::{Context, evaluate_script, register_callback, run_jobs};

thread_local! {
    static FINALIZED: Cell<usize> = const { Cell::new(0) };
}

#[derive(Trace, JsData)]
struct Probe;

impl Finalize for Probe {
    fn finalize(&self) {
        FINALIZED.with(|count| count.set(count.get() + 1));
    }
}

fn context() -> Context {
    let mut context = Context::default();
    register_callback(
        &mut context,
        js_string!("makeProbe"),
        0,
        NativeFunction::from_fn_ptr(
            |_, _, _| Ok(JsObject::from_proto_and_data(None, Probe).into()),
        ),
    )
    .unwrap();
    register_callback(
        &mut context,
        js_string!("collect"),
        0,
        NativeFunction::from_fn_ptr(|_, _, _| {
            force_collect();
            Ok(boa_engine::JsValue::undefined())
        }),
    )
    .unwrap();
    context
}

#[test]
fn unreachable_cycles_are_collected_but_rust_handles_keep_objects_alive() {
    let mut context = context();
    let file = Path::new("heap.js");
    force_collect();
    let initial = FINALIZED.with(Cell::get);
    let handle = evaluate_script(
        &mut context,
        r#"
        (() => {
          const left = makeProbe();
          const right = makeProbe();
          left.peer = right;
          right.peer = left;
          return left;
        })()
    "#,
        file,
    )
    .unwrap();
    force_collect();
    assert_eq!(FINALIZED.with(Cell::get), initial);
    let object = handle.as_object().unwrap();
    assert!(
        object
            .get(js_string!("peer"), &mut context)
            .unwrap()
            .is_object()
    );
    drop(object);
    drop(handle);
    force_collect();
    assert_eq!(FINALIZED.with(Cell::get), initial + 2);
}

#[test]
fn queued_callbacks_keep_arrays_and_shared_closure_state_alive() {
    let mut context = context();
    let file = Path::new("jobs.js");
    evaluate_script(
        &mut context,
        r#"
        let completed = false;
        (() => {
          const probe = makeProbe();
          const shared = [probe, 0];
          const read = () => shared[1];
          const increment = () => { shared[1] += 1; };
          Promise.resolve().then(() => {
            collect();
            if (shared[0] !== probe) throw Error("identity changed");
            increment();
            try { throw read(); } catch (value) { completed = value === 1; }
          });
        })();
    "#,
        file,
    )
    .unwrap();
    force_collect();
    assert!(
        !evaluate_script(&mut context, "completed", file)
            .unwrap()
            .to_boolean()
    );
    run_jobs(&mut context).unwrap();
    assert!(
        evaluate_script(&mut context, "completed", file)
            .unwrap()
            .to_boolean()
    );
}
