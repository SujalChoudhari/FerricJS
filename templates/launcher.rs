use std::{path::Path, process::ExitCode};

use boa_engine::JsResult;
use boa_runtime::{Console, console::DefaultLogger};
use ferricjs::{Context, evaluate_script};

fn run() -> JsResult<()> {
    let mut context = Context::default();
    Console::register_with_logger(DefaultLogger, &mut context)?;
    evaluate_script(
        &mut context,
        include_str!("program.js"),
        Path::new("program.js"),
    )?;
    context.run_jobs()
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
