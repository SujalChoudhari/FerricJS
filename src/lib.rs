mod early_errors;
pub mod host;
mod host_event_loop;

use std::path::Path;

use boa_engine::{JsResult, JsValue, Source, module::Module, script::Script};

pub use boa_engine::Context;
pub use early_errors::preprocess_await_using;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceType {
    Script,
    Module,
}

impl SourceType {
    pub fn from_path(path: &Path) -> Self {
        if path.extension().is_some_and(|extension| extension == "mjs") {
            Self::Module
        } else {
            Self::Script
        }
    }
}

pub fn check(source: &str, path: &Path, source_type: SourceType) -> JsResult<()> {
    let mut context = Context::default();
    let preprocessed = early_errors::preprocess_await_using(source);
    let effective = preprocessed.as_ref();
    match source_type {
        SourceType::Script => {
            Script::parse(
                Source::from_bytes(effective).with_path(path),
                None,
                &mut context,
            )?;
            early_errors::check(effective, path, source_type)
        }
        SourceType::Module => parse_module(&mut context, effective, path).map(|_| ()),
    }
}

/// Parse a module in the caller's context and apply FerricJS early errors.
pub fn parse_module(context: &mut Context, source: &str, path: &Path) -> JsResult<Module> {
    let preprocessed = early_errors::preprocess_await_using(source);
    let effective = preprocessed.as_ref();
    let module = Module::parse(Source::from_bytes(effective).with_path(path), None, context)?;
    early_errors::check(effective, path, SourceType::Module)?;
    Ok(module)
}

pub fn evaluate_script(context: &mut Context, source: &str, path: &Path) -> JsResult<JsValue> {
    context.eval(Source::from_bytes(source).with_path(path))
}

/// Register a native host function on a caller-owned context.
pub fn register_callback(
    context: &mut Context,
    name: boa_engine::JsString,
    length: usize,
    function: boa_engine::NativeFunction,
) -> JsResult<()> {
    context.register_global_builtin_callable(name, length, function)
}

/// Start module evaluation using the caller's configured module loader.
///
/// The caller controls Promise job execution and observes the returned Promise.
pub fn evaluate_module(
    context: &mut Context,
    source: &str,
    path: &Path,
) -> JsResult<boa_engine::object::builtins::JsPromise> {
    let module = parse_module(context, source, path)?;
    Ok(evaluate_loaded_module(context, &module))
}

pub fn run_jobs(context: &mut Context) -> JsResult<()> {
    context.run_jobs()
}

/// Evaluate a module already registered with the host's loader.
pub fn evaluate_loaded_module(
    context: &mut Context,
    module: &Module,
) -> boa_engine::object::builtins::JsPromise {
    module.load_link_evaluate(context)
}
