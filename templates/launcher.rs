use std::{path::Path, process::ExitCode, rc::Rc};

use boa_engine::{
    JsError, JsNativeError, JsResult, Source, builtins::promise::PromiseState, module::Module,
};
use boa_runtime::{Console, console::DefaultLogger};
use ferricjs::{
    Context, evaluate_loaded_module, evaluate_script,
    host::{HostModuleLoader, install_standalone},
    run_jobs,
};

const SOURCE_NAME: &str = include_str!("source-name.txt");
const MODULES: &[(&str, &str)] = include!("modules.rs");
mod native_modules {
    include!("native_modules.rs");
}

fn run() -> JsResult<()> {
    let loader = Rc::new(HostModuleLoader::default());
    let mut context = Context::builder().module_loader(loader.clone()).build()?;
    Console::register_with_logger(DefaultLogger, &mut context)?;
    install_standalone(&loader, &mut context);
    native_modules::install(&loader, &mut context);

    if MODULES.is_empty() {
        evaluate_script(
            &mut context,
            include_str!("program.js"),
            Path::new(SOURCE_NAME),
        )?;
        return run_jobs(&mut context);
    }

    let mut entry = None;
    for (name, source) in MODULES {
        let module = Module::parse(
            Source::from_bytes(*source).with_path(Path::new(name)),
            None,
            &mut context,
        )?;
        if *name == SOURCE_NAME {
            entry = Some(module.clone());
        }
        loader.insert(name, module);
    }
    let entry =
        entry.ok_or_else(|| JsNativeError::typ().with_message("packaged entry is missing"))?;
    let pending = evaluate_loaded_module(&mut context, &entry);
    run_jobs(&mut context)?;
    match pending.state() {
        PromiseState::Fulfilled(_) => Ok(()),
        PromiseState::Rejected(error) => Err(JsError::from_opaque(error)),
        PromiseState::Pending => Err(JsNativeError::typ()
            .with_message("entry module did not settle")
            .into()),
    }
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("{SOURCE_NAME}: uncaught JavaScript error: {error}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
