use std::{path::Path, rc::Rc};

use boa_engine::{JsError, builtins::promise::PromiseState};
use ferricjs::{Context, evaluate_module, evaluate_script, host::HostModuleLoader, run_jobs};

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let loader = Rc::new(HostModuleLoader::default());
    let mut context = Context::builder().module_loader(loader).build()?;
    let value = evaluate_script(&mut context, "21 * 2", Path::new("/page.js"))?;
    assert_eq!(value.as_number(), Some(42.0));

    for module in ["ferric:cli", "ferric:fs", "rust:my_stats"] {
        let source = format!("import \"{module}\";");
        let promise = evaluate_module(&mut context, &source, Path::new("/page.mjs"))?;
        run_jobs(&mut context)?;
        let PromiseState::Rejected(error) = promise.state() else {
            panic!("browser host unexpectedly supplied {module}");
        };
        assert!(JsError::from_opaque(error).to_string().contains(module));
    }
    Ok(())
}
