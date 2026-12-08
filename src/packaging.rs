use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use boa_engine::{
    Context, JsError, JsNativeError, JsResult, Source,
    builtins::promise::PromiseState,
    module::{Module, ModuleLoader, ModuleRequest, Referrer, resolve_module_specifier},
};

#[derive(Default)]
struct RecordingLoader {
    modules: RefCell<BTreeMap<PathBuf, (String, Module)>>,
}

impl ModuleLoader for RecordingLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let specifier = request.specifier().to_std_string_escaped();
        if !specifier.starts_with("./") && !specifier.starts_with("../")
            || !request.attributes().is_empty()
        {
            return Err(JsNativeError::typ().with_message(format!(
                "unsupported standalone import {specifier:?}; use a relative JavaScript path without attributes"
            )).into());
        }

        let path = resolve_module_specifier(
            None,
            request.specifier(),
            referrer.path(),
            &mut context.borrow_mut(),
        )?;
        if let Some((_, module)) = self.modules.borrow().get(&path) {
            return Ok(module.clone());
        }
        let source = fs::read_to_string(&path).map_err(|error| {
            JsNativeError::typ().with_message(format!(
                "{} importing {specifier:?}: {error}",
                referrer.path().unwrap_or(Path::new("<entry>")).display()
            ))
        })?;
        let module = Module::parse(
            Source::from_bytes(&source).with_path(&path),
            None,
            &mut context.borrow_mut(),
        )
        .map_err(|error| {
            JsNativeError::syntax().with_message(format!("{}: {error}", path.display()))
        })?;
        self.modules
            .borrow_mut()
            .insert(path, (source, module.clone()));
        Ok(module)
    }
}

pub fn collect(entry: &Path, source: String) -> JsResult<Vec<(PathBuf, String)>> {
    let loader = Rc::new(RecordingLoader::default());
    let context = &mut Context::builder().module_loader(loader.clone()).build()?;
    let module = Module::parse(Source::from_bytes(&source).with_path(entry), None, context)?;
    loader
        .modules
        .borrow_mut()
        .insert(entry.to_owned(), (source, module.clone()));
    let promise = module.load(context);
    context.run_jobs()?;
    match promise.state() {
        PromiseState::Fulfilled(_) => module.link(context)?,
        PromiseState::Rejected(error) => return Err(JsError::from_opaque(error)),
        PromiseState::Pending => {
            return Err(JsNativeError::typ()
                .with_message("module loading did not finish")
                .into());
        }
    }

    Ok(loader
        .modules
        .borrow()
        .iter()
        .map(|(path, (source, _))| (path.clone(), source.clone()))
        .collect())
}
