use std::path::Path;

use boa_engine::{JsResult, JsValue, Source, module::Module, script::Script};

pub use boa_engine::Context;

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
    let source = Source::from_bytes(source).with_path(path);
    let mut context = Context::default();

    match source_type {
        SourceType::Script => Script::parse(source, None, &mut context).map(|_| ()),
        SourceType::Module => Module::parse(source, None, &mut context).map(|_| ()),
    }
}

pub fn evaluate_script(context: &mut Context, source: &str, path: &Path) -> JsResult<JsValue> {
    context.eval(Source::from_bytes(source).with_path(path))
}
