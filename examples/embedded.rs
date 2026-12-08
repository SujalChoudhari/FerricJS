use std::{error::Error, path::Path};

use boa_engine::{NativeFunction, js_string};
use ferricjs::{Context, evaluate_script, register_callback, run_jobs};

pub fn main() -> Result<(), Box<dyn Error>> {
    let mut context = Context::default();
    register_callback(
        &mut context,
        js_string!("hostValue"),
        0,
        NativeFunction::from_fn_ptr(|_, _, _| Ok(42.into())),
    )?;
    let source = Path::new("example.js");
    evaluate_script(
        &mut context,
        "var value = 0; Promise.resolve().then(() => { value = hostValue(); });",
        source,
    )?;
    assert_eq!(
        evaluate_script(&mut context, "value", source)?.as_number(),
        Some(0.0)
    );
    run_jobs(&mut context)?;
    assert_eq!(
        evaluate_script(&mut context, "value", source)?.as_number(),
        Some(42.0)
    );
    Ok(())
}
