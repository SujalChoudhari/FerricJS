use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use boa_ast::{
    Declaration, ModuleItem, Statement, StatementListItem,
    declaration::{
        ExportDeclaration, ExportEntry, ImportName, LexicalDeclaration, ReExportImportName,
    },
    expression::{ImportCall, ImportPhase, literal::LiteralKind},
    operations::{ContainsSymbol, bound_names, contains, var_declared_names},
    scope::Scope,
    visitor::{VisitWith, Visitor},
};
use boa_interner::{Interner, Sym};
use boa_parser::{Parser, Source};

use crate::dynamic_aot::{self, ModuleStatement};
use crate::packaging::ModuleSource;

type Result<T> = std::result::Result<T, String>;
type ExportName = Vec<u16>;


mod plan;
mod resolve;

pub use plan::{dynamic_requests, literal_dynamic_requests};
use plan::{Export, Plan, native_plan, parse_plan};
use resolve::{Resolution, evaluation_order, export_names, resolve_export, resolve_import};

#[allow(dead_code)]
pub fn lower(entry: &Path, sources: &[ModuleSource], test_scripts: &[String]) -> Result<String> {
    Ok(lower_with_vm(entry, sources, test_scripts, false, false, false)?.rust)
}

pub fn lower_with_vm(
    entry: &Path,
    sources: &[ModuleSource],
    test_scripts: &[String],
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    specialize: bool,
) -> Result<dynamic_aot::LoweredScript> {
    let graph = lower_graph(
        entry, sources, test_scripts, allow_ferric_vm, force_ferric_vm, specialize, None,
    )?;
    let mut rust = String::from(dynamic_aot::RUST_PREAMBLE);
    if graph.uses_ferric_vm {
        rust.push_str("mod ferric_vm;\n");
    }
    rust.push_str(&graph.rust);
    rust.push_str(if test_scripts.is_empty() { dynamic_aot::RUST_MAIN } else { dynamic_aot::TEST_MAIN });
    Ok(dynamic_aot::LoweredScript { rust, ..graph })
}

pub fn lower_script_graph(
    entry: &Path,
    sources: &[ModuleSource],
    requests: &[String],
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
) -> Result<dynamic_aot::LoweredScript> {
    lower_graph(entry, sources, &[], allow_ferric_vm, force_ferric_vm, false, Some(requests))
}

fn lower_graph(
    entry: &Path,
    sources: &[ModuleSource],
    test_scripts: &[String],
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    specialize: bool,
    script_requests: Option<&[String]>,
) -> Result<dynamic_aot::LoweredScript> {
    let (plans, mut failures, mut next_slot, entry_index, script_index) =
        parse_graph_plans(entry, sources, script_requests)?;
    let mut order = Vec::new();
    let mut required = vec![false; plans.len()];
    evaluation_order(&plans, entry_index, &mut required, &mut order);

    let mut uses_ferric_vm = force_ferric_vm;
    let mut vm_needs_parser = force_ferric_vm;
    let mut modules_out = String::new();
    let prelude = if test_scripts.is_empty() {
        None
    } else {
        Some(dynamic_aot::lower_test_prelude(test_scripts)?)
    };
    if let Some(prelude) = &prelude {
        writeln!(modules_out, "fn test_prelude() -> JsResult<Vec<runtime::Binding>> {{\n{}\n}}", prelude.rust).unwrap();
    }
    let globals = prelude.as_ref().map(|prelude| prelude.bindings.as_slice());
    let body_out = emit_graph_bodies(
        entry, sources, &plans, &mut failures, &required, script_index, globals,
        allow_ferric_vm, force_ferric_vm, specialize, &mut uses_ferric_vm, &mut vm_needs_parser,
    )?;
    modules_out.push_str(&body_out);
    emit_graph_evaluation(
        entry, sources, &plans, &failures, &required, &mut order, &mut modules_out,
        &mut next_slot, entry_index, script_index, script_requests,
        prelude.is_some(), force_ferric_vm, uses_ferric_vm, vm_needs_parser,
    )
}

fn parse_graph_plans(
    entry: &Path,
    sources: &[ModuleSource],
    script_requests: Option<&[String]>,
) -> Result<(Vec<Plan>, Vec<Option<String>>, usize, usize, Option<usize>)> {
    let mut paths = HashMap::new();
    for (index, module) in sources.iter().enumerate() {
        let path = &module.path;
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if paths.insert(canonical, index).is_some() {
            return Err("module graph has conflicting source paths".into());
        }
    }
    let script_index = script_requests.map(|_| sources.len());
    let entry_index = match script_index {
        Some(index) => index,
        None => paths.get(entry).copied().ok_or("entry module is missing")?,
    };
    let sources: Vec<_> = sources.iter()
        .map(|module| (module.path.as_path(), module.source.as_deref().map_err(String::as_str)))
        .chain(script_index.map(|_| (entry, Ok(""))))
        .collect();
    let native_specs: &[(&str, &[&str])] = &[
        ("ferric:cli", &["args", "readStdin", "writeStdout", "writeStderr", "exit"]),
        ("ferric:fs", &["readText", "writeText"]),
        ("ferric:csv", &["parse"]),
    ];
    let native_base = sources.len();
    let native_indices: HashMap<&str, usize> = native_specs
        .iter()
        .enumerate()
        .map(|(offset, (spec, _))| (*spec, native_base + offset))
        .collect();
    let mut next_slot = 0;
    let mut failures = vec![None; sources.len() + native_specs.len()];
    let mut plans = Vec::with_capacity(sources.len() + native_specs.len());
    for (index, (path, source)) in sources.iter().enumerate() {
        let plan = match source.map_err(str::to_owned)
            .and_then(|source| parse_plan(path, source, &paths, &native_indices, &mut next_slot))
        {
            Ok(plan) => plan,
            Err(reason) => {
                failures[index] = Some(reason);
                parse_plan(path, "", &paths, &native_indices, &mut next_slot)?
            }
        };
        plans.push(plan);
    }
    for (spec, exports) in native_specs {
        plans.push(native_plan(spec, exports, &mut next_slot));
    }
    if let Some(requests) = script_requests {
        plans[entry_index].literal_imports = requests.iter().filter_map(|request| {
            if let Some(&native_index) = native_indices.get(request.as_str()) {
                return Some((request.clone(), native_index));
            }
            let path = entry.with_file_name(request).canonicalize().ok()?;
            Some((request.clone(), *paths.get(&path)?))
        }).collect();
    }
    Ok((plans, failures, next_slot, entry_index, script_index))
}

fn emit_graph_bodies(
    entry: &Path,
    sources: &[ModuleSource],
    plans: &[Plan],
    failures: &mut [Option<String>],
    required: &[bool],
    script_index: Option<usize>,
    globals: Option<&[(Vec<u16>, bool)]>,
    allow_ferric_vm: bool,
    force_ferric_vm: bool,
    specialize: bool,
    uses_ferric_vm: &mut bool,
    vm_needs_parser: &mut bool,
) -> Result<String> {
    let mut modules_out = String::new();
    for (index, module) in plans.iter().enumerate() {
        if script_index == Some(index) {
            continue;
        }
        if let Some(specifier) = module.native {
            let mut init_body = String::new();
            for (&sym, &(slot, _)) in &module.local {
                let name = module.interner.resolve_expect(sym).utf8().unwrap_or("");
                let func = match (specifier, name) {
                    ("ferric:cli", "args") => "runtime::host_modules::cli_args",
                    ("ferric:cli", "readStdin") => "runtime::host_modules::cli_read_stdin",
                    ("ferric:cli", "writeStdout") => "runtime::host_modules::cli_write_stdout",
                    ("ferric:cli", "writeStderr") => "runtime::host_modules::cli_write_stderr",
                    ("ferric:cli", "exit") => "runtime::host_modules::cli_exit",
                    ("ferric:fs", "readText") => "runtime::host_modules::fs_read_text",
                    ("ferric:fs", "writeText") => "runtime::host_modules::fs_write_text",
                    ("ferric:csv", "parse") => "runtime::host_modules::csv_parse",
                    _ => unreachable!("unknown native export {specifier}:{name}"),
                };
                let utf16: Vec<u16> = name.encode_utf16().collect();
                writeln!(
                    init_body,
                    "bindings[{slot}].initialize(Value::function({func}).with_function_name(Value::static_text(&{utf16:?})));"
                )
                .unwrap();
            }
            writeln!(modules_out, "fn init{index}(bindings: &[runtime::Binding], _globals: &[runtime::Binding]) -> JsResult<()> {{\n{init_body}Ok(())\n}}").unwrap();
            writeln!(modules_out, "fn eval{index}(_bindings: &[runtime::Binding], _globals: &[runtime::Binding]) -> JsResult<()> {{ Ok(()) }}").unwrap();
            continue;
        }
        let lowered = (|| {
            if let Some(reason) = &failures[index] {
                return Err(reason.clone());
            }
            let mut bindings = module
                .local
                .iter()
                .map(|(&sym, &(slot, mutable))| (sym, slot, mutable))
                .collect::<Vec<_>>();
            for (&symbol, import) in &module.imports {
                let Resolution::Binding(slot) = resolve_import(&plans, import, &mut HashSet::new())?
                else {
                    return Err(format!(
                        "unresolved module import {:?}",
                        module.interner.resolve_expect(symbol).utf8()
                    ));
                };
                bindings.push((symbol, slot, false));
            }
            for (name, export) in &module.exports {
                if matches!(export, Export::Indirect(_))
                    && !matches!(resolve_export(&plans, index, name, &mut HashSet::new())?, Resolution::Binding(_))
                {
                    return Err(format!("unresolved module re-export {:?}", String::from_utf16_lossy(name)));
                }
            }
            dynamic_aot::lower_module_body_with_vm(
                &module.interner,
                &module.statements,
                &bindings,
                globals,
                module.has_await,
                index,
                allow_ferric_vm,
                force_ferric_vm,
                specialize,
            )
        })();
        let lowered = match lowered {
            Ok(lowered) => lowered,
            Err(reason) => {
                let reason = format!("{}: {reason}", sources.get(index).map_or(entry, |m| m.path.as_path()).display());
                if required[index] {
                    return Err(reason);
                }
                failures[index] = Some(reason);
                continue;
            }
        };
        *uses_ferric_vm |= lowered.uses_ferric_vm;
        *vm_needs_parser |= lowered.vm_needs_parser;
        let initialize = lowered.initialize;
        let evaluate = lowered.evaluate;
        writeln!(modules_out, "fn init{index}(bindings: &[runtime::Binding], globals: &[runtime::Binding]) -> JsResult<()> {{\n{initialize}\nOk(())\n}}")
            .unwrap();
        if module.has_await {
            writeln!(modules_out, "fn eval{index}(bindings: std::rc::Rc<[runtime::Binding]>, globals: std::rc::Rc<[runtime::Binding]>) -> Value {{\nruntime::promise::spawn(async move {{\n{evaluate}\nOk(Value::Undefined)\n}})\n}}").unwrap();
        } else {
            writeln!(modules_out, "fn eval{index}(bindings: &[runtime::Binding], globals: &[runtime::Binding]) -> JsResult<()> {{\n{evaluate}\nOk(())\n}}").unwrap();
        }
    }
    Ok(modules_out)
}

fn emit_graph_evaluation(
    entry: &Path,
    sources: &[ModuleSource],
    plans: &[Plan],
    failures: &[Option<String>],
    required: &[bool],
    order: &mut Vec<usize>,
    modules_out: &mut String,
    next_slot: &mut usize,
    entry_index: usize,
    script_index: Option<usize>,
    script_requests: Option<&[String]>,
    has_prelude: bool,
    force_ferric_vm: bool,
    uses_ferric_vm: bool,
    vm_needs_parser: bool,
) -> Result<dynamic_aot::LoweredScript> {
    let mut output = std::mem::take(modules_out);
    let uses_dynamic = script_requests.is_some() || plans.iter().any(|module| module.has_dynamic);
    if uses_dynamic {
        order.extend((0..plans.len()).filter(|&index| !required[index]));
    }
    let function = if script_requests.is_some() { "install_script_modules" } else { "run" };
    writeln!(output, "fn {function}() -> JsResult<Value> {{").unwrap();
    if uses_ferric_vm {
        output.push_str("runtime::modules::set_runtime_loader(ferric_vm::import_runtime_module);\n");
        if force_ferric_vm && script_requests.is_none() {
            output.push_str("ferric_vm::install_globals()?;\n");
        }
    }
    writeln!(output, "let bindings: Vec<_> = (0..{next_slot}).map(|_| runtime::Binding::uninitialized()).collect();").unwrap();
    if has_prelude {
        output.push_str("let globals = test_prelude()?;\n");
    } else {
        output.push_str("let globals = [];\n");
    }
    for &index in order.iter() {
        let mut names = BTreeSet::new();
        export_names(&plans, index, &mut HashSet::new(), &mut names, true);
        writeln!(
            output,
            "bindings[{}].initialize(Value::namespace(vec![",
            plans[index].namespace
        )
        .unwrap();
        for name in names {
            if let Resolution::Binding(slot) =
                resolve_export(&plans, index, &name, &mut HashSet::new())?
            {
                writeln!(
                    output,
                    "(runtime::JsText::Static(&{name:?}), bindings[{slot}].clone()),"
                )
                .unwrap();
            }
        }
        output.push_str("]));\n");
    }
    for index in order.iter() {
        for symbol in &plans[*index].var_symbols {
            let (slot, _) = plans[*index].local[symbol];
            writeln!(output, "bindings[{slot}].initialize(Value::Undefined);").unwrap();
        }
    }
    for index in order.iter() {
        if failures[*index].is_none() && script_index != Some(*index) {
            writeln!(output, "init{index}(&bindings, &globals)?;").unwrap();
        }
    }
    if uses_dynamic || order.iter().any(|&index| plans[index].has_await) {
        output.push_str("runtime::modules::evaluate(&[\n");
        for (index, module) in plans.iter().enumerate() {
            let body = if script_index == Some(index) {
                "Script".to_owned()
            } else if let Some(reason) = &failures[index] {
                format!("Error({reason:?})")
            } else if module.has_await {
                format!("Async(eval{index})")
            } else {
                format!("Sync(eval{index})")
            };
            writeln!(output,
                "runtime::modules::Module {{ body: runtime::modules::Body::{body}, dependencies: &{:?}, path: {:?}, namespace: {}, literal_imports: &{:?} }},",
                module.dependencies, sources.get(index).map_or(entry, |m| m.path.as_path()).to_str().ok_or("module path must be valid UTF-8")?, module.namespace, module.literal_imports,
            ).unwrap();
        }
        let evaluate_entry = script_requests.is_none().then_some(entry_index);
        writeln!(output, "], {evaluate_entry:?}, bindings.into(), globals.into())?;").unwrap();
    } else {
        for index in order {
            writeln!(output, "eval{index}(&bindings, &globals)?;").unwrap();
        }
    }
    output.push_str("Ok(Value::Undefined)\n}\n");
    Ok(dynamic_aot::LoweredScript {
        rust: output,
        uses_ferric_vm,
        vm_needs_parser,
    })
}
