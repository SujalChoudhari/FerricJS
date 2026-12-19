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

pub struct ModuleSource {
    pub path: PathBuf,
    pub source: Result<String, String>,
}

#[derive(Default)]
struct RecordingLoader {
    canonical_paths: bool,
    native: RefCell<BTreeMap<String, Module>>,
    modules: RefCell<BTreeMap<PathBuf, (String, Module)>>,
    invalid_sources: RefCell<BTreeMap<PathBuf, String>>,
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
        let path = if self.canonical_paths {
            path.canonicalize().map_err(|error| {
                JsNativeError::typ().with_message(format!("{specifier:?}: {error}"))
            })?
        } else {
            path
        };
        if let Some((_, module)) = self.modules.borrow().get(&path) {
            return Ok(module.clone());
        }
        let source = fs::read_to_string(&path).map_err(|error| {
            JsNativeError::typ().with_message(format!(
                "{} importing {specifier:?}: {error}",
                referrer.path().unwrap_or(Path::new("<entry>")).display()
            ))
        })?;
        let module = match ferricjs::parse_module(&mut context.borrow_mut(), &source, &path) {
            Ok(module) => module,
            Err(error) => {
                let message = format!("{}: {error}", path.display());
                self.invalid_sources.borrow_mut().insert(path, error.to_string());
                return Err(JsNativeError::syntax().with_message(message).into());
            }
        };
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

fn include_literal_imports(
    loader: &RecordingLoader,
    context: &mut Context,
    entry: &Path,
    script_requests: &[String],
) {
    let mut scanned = BTreeSet::new();
    let mut requests: Vec<_> = script_requests.iter()
        .map(|request| (entry.to_owned(), request.clone()))
        .collect();
    loop {
        for (path, request) in requests.drain(..) {
            if !request.starts_with("./") && !request.starts_with("../") {
                continue;
            }
            let Ok(candidate) = path.with_file_name(&request).canonicalize() else {
                continue;
            };
            if candidate.to_str().is_none()
                || loader.modules.borrow().contains_key(&candidate)
                || loader.invalid_sources.borrow().contains_key(&candidate)
            {
                continue;
            }
            let Ok(source) = fs::read_to_string(&candidate) else {
                continue;
            };
            let module = match ferricjs::parse_module(context, &source, &candidate) {
                Ok(module) => module,
                Err(error) => {
                    loader.invalid_sources.borrow_mut().insert(candidate, error.to_string());
                    continue;
                }
            };
            // Keep syntax and linkage failures in the graph so import() can
            // reject its promise when the module is requested.
            let previous = loader.modules.borrow().clone();
            loader.modules.borrow_mut().insert(candidate, (source, module.clone()));
            if let Err(error) = load_graph(&module, context)
                && !error.try_native(context).is_ok_and(|native| native.is_syntax())
            {
                *loader.modules.borrow_mut() = previous;
            }
        }
        let next = loader.modules.borrow().iter()
            .find(|(path, _)| !scanned.contains(*path))
            .map(|(path, (source, _))| (path.clone(), source.clone()));
        let Some((path, source)) = next else { break };
        scanned.insert(path.clone());
        if let Ok(specifiers) = crate::module_aot::literal_dynamic_requests(
            &path, &source, ferricjs::SourceType::Module,
        ) {
            requests.extend(specifiers.into_iter().map(|specifier| (path.clone(), specifier)));
        }
    }
}

pub fn collect(
    entry: &Path,
    source: String,
    config: &crate::native_config::Config,
    include_dynamic: bool,
    script_requests: Option<&[String]>,
) -> JsResult<Vec<ModuleSource>> {
    let loader = Rc::new(RecordingLoader {
        canonical_paths: include_dynamic,
        ..RecordingLoader::default()
    });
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
    if script_requests.is_none() {
        let module = ferricjs::parse_module(context, &source, entry)?;
        loader
            .modules
            .borrow_mut()
            .insert(entry.to_owned(), (source, module.clone()));
        load_graph(&module, context)?;
    }
    if include_dynamic {
        include_literal_imports(&loader, context, entry, script_requests.unwrap_or_default());
    }

    let mut sources = BTreeMap::new();
    sources.extend(loader.modules.borrow().iter()
        .map(|(path, (source, _))| (path.clone(), Ok(source.clone()))));
    sources.extend(std::mem::take(&mut *loader.invalid_sources.borrow_mut())
        .into_iter().map(|(path, error)| (path, Err(error))));
    Ok(sources.into_iter().map(|(path, source)| ModuleSource { path, source }).collect())
}
