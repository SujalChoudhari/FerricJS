use std::{path::Path, process::ExitCode};

use boa_engine::JsResult;
use boa_runtime::{Console, console::DefaultLogger};
use ferricjs::{Context, evaluate_script};

const SOURCE_NAME: &str = include_str!("source-name.txt");

fn run() -> JsResult<()> {
    let mut context = Context::default();
    Console::register_with_logger(DefaultLogger, &mut context)?;
    evaluate_script(
        &mut context,
        include_str!("program.js"),
        Path::new(SOURCE_NAME),
    )?;
    context.run_jobs()
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("{SOURCE_NAME}: uncaught JavaScript error: {error}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
