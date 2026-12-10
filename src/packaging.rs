use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use boa_engine::{
    Context, JsError, JsNativeError, JsResult,
    builtins::promise::PromiseState,
    module::{
        Module, ModuleLoader, ModuleRequest, Referrer, SyntheticModuleInitializer,
        resolve_module_specifier,
    },
};

#[derive(Default)]
struct RecordingLoader {
    native: RefCell<BTreeMap<String, Module>>,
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
        if request.attributes().is_empty()
            && let Some(module) = self.native.borrow().get(&specifier)
        {
            return Ok(module.clone());
        }
        if specifier.starts_with("ferric:") || specifier.starts_with("rust:") {
            return Err(JsNativeError::typ()
                .with_message(format!("unavailable standalone import {specifier:?}"))
                .into());
        }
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
        let module =
            ferricjs::parse_module(&mut context.borrow_mut(), &source, &path).map_err(|error| {
                JsNativeError::syntax().with_message(format!("{}: {error}", path.display()))
            })?;
        self.modules
            .borrow_mut()
            .insert(path, (source, module.clone()));
        Ok(module)
    }
}

fn load_graph(module: &Module, context: &mut Context) -> JsResult<()> {
    let promise = module.load(context);
    context.run_jobs()?;
    match promise.state() {
        PromiseState::Fulfilled(_) => module.link(context),
        PromiseState::Rejected(error) => Err(JsError::from_opaque(error)),
        PromiseState::Pending => Err(JsNativeError::typ()
            .with_message("module loading did not finish")
            .into()),
    }
}

fn include_literal_imports(loader: &RecordingLoader, context: &mut Context) {
    let mut scanned = BTreeSet::new();
    loop {
        let next = loader
            .modules
            .borrow()
            .iter()
            .find(|(path, _)| !scanned.contains(*path))
            .map(|(path, (source, _))| (path.clone(), source.clone()));
        let Some((path, source)) = next else { break };
        scanned.insert(path.clone());
        let Ok(requests) = crate::module_aot::literal_dynamic_requests(&path, &source) else {
            continue;
        };
        for request in requests {
            if !request.starts_with("./") && !request.starts_with("../") {
                continue;
            }
            let Ok(candidate) = path
                .parent()
                .unwrap_or(Path::new(""))
                .join(request)
                .canonicalize()
            else {
                continue;
            };
            if loader.modules.borrow().contains_key(&candidate) {
                continue;
            }
            let Ok(source) = fs::read_to_string(&candidate) else {
                continue;
            };
            let Ok(module) = ferricjs::parse_module(context, &source, &candidate) else {
                continue;
            };
            // Optional imports may never execute. Preserve the original graph if
            // this candidate cannot be linked.
            let previous = loader.modules.borrow().clone();
            loader
                .modules
                .borrow_mut()
                .insert(candidate, (source, module.clone()));
            if load_graph(&module, context).is_err() {
                *loader.modules.borrow_mut() = previous;
            }
        }
    }
}

pub fn collect(
    entry: &Path,
    source: String,
    config: &crate::native_config::Config,
    include_dynamic: bool,
) -> JsResult<Vec<(PathBuf, String)>> {
    let loader = Rc::new(RecordingLoader::default());
    let context = &mut Context::builder().module_loader(loader.clone()).build()?;
    let native = ferricjs::host::standalone_exports()
        .map(|(name, exports)| {
            (
                name.to_owned(),
                exports.into_iter().map(str::to_owned).collect(),
            )
        })
        .chain(config.exports())
        .map(|(name, exports)| {
            let names = exports
                .iter()
                .map(|export: &String| boa_engine::JsString::from(export.as_str()))
                .collect::<Vec<_>>();
            let module = Module::synthetic(
                &names,
                SyntheticModuleInitializer::from_copy_closure(|_, _| Ok(())),
                None,
                None,
                context,
            );
            (name, module)
        })
        .collect();
    *loader.native.borrow_mut() = native;
    let module = ferricjs::parse_module(context, &source, entry)?;
    loader
        .modules
        .borrow_mut()
        .insert(entry.to_owned(), (source, module.clone()));
    load_graph(&module, context)?;
    if include_dynamic {
        include_literal_imports(&loader, context);
    }

    Ok(loader
        .modules
        .borrow()
        .iter()
        .map(|(path, (source, _))| (path.clone(), source.clone()))
        .collect())
}
