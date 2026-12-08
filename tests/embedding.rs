#[path = "../examples/embedded.rs"]
mod example;

#[test]
fn caller_owns_state_callbacks_and_job_checkpoints() {
    example::main().unwrap();
}

#[test]
fn module_api_uses_the_callers_loader() {
    use std::{path::Path, rc::Rc};

    use boa_engine::{
        Source,
        builtins::promise::PromiseState,
        module::{MapModuleLoader, Module},
    };
    use ferricjs::{Context, evaluate_module, evaluate_script, run_jobs};

    let loader = Rc::new(MapModuleLoader::new());
    let mut context = Context::builder()
        .module_loader(loader.clone())
        .build()
        .unwrap();
    let path = Path::new("/host/value.mjs");
    let dependency = Module::parse(
        Source::from_bytes("export const value = 42;").with_path(path),
        None,
        &mut context,
    )
    .unwrap();
    loader.insert("/host/value.mjs", dependency);
    let promise = evaluate_module(
        &mut context,
        "import { value } from './value.mjs'; globalThis.moduleValue = value;",
        Path::new("/host/entry.mjs"),
    )
    .unwrap();
    run_jobs(&mut context).unwrap();
    assert!(matches!(promise.state(), PromiseState::Fulfilled(_)));
    assert_eq!(
        evaluate_script(&mut context, "moduleValue", Path::new("check.js"))
            .unwrap()
            .as_number(),
        Some(42.0)
    );
}
