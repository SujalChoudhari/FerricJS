use super::plan::{Import, Plan};
use super::*;

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Resolution {
    Missing,
    Binding(usize),
    Ambiguous,
}

pub(super) fn resolve_import(
    plans: &[Plan],
    import: &Import,
    seen: &mut HashSet<(usize, ExportName)>,
) -> Result<Resolution> {
    match import {
        Import::Named(dependency, name) => resolve_export(plans, *dependency, name, seen),
        Import::Namespace(dependency) => Ok(Resolution::Binding(plans[*dependency].namespace)),
    }
}

pub(super) fn resolve_export(
    plans: &[Plan],
    index: usize,
    name: &ExportName,
    seen: &mut HashSet<(usize, ExportName)>,
) -> Result<Resolution> {
    if !seen.insert((index, name.clone())) {
        return Ok(Resolution::Missing);
    }
    let module = &plans[index];
    match module.exports.get(name) {
        Some(Export::Local(symbol)) => {
            if let Some(&(slot, _)) = module.local.get(symbol) {
                return Ok(Resolution::Binding(slot));
            }
            if let Some(import) = module.imports.get(symbol) {
                return resolve_import(plans, import, seen);
            }
            Err("module export refers to an unknown binding".into())
        }
        Some(Export::Indirect(import)) => resolve_import(plans, import, seen),
        None => {
            if *name == "default".encode_utf16().collect::<Vec<_>>() {
                return Ok(Resolution::Missing);
            }
            let mut resolved = Resolution::Missing;
            for &other in &module.stars {
                let current = resolve_export(plans, other, name, seen)?;
                if current == Resolution::Missing {
                    continue;
                }
                if current == Resolution::Ambiguous
                    || (resolved != Resolution::Missing && resolved != current)
                {
                    return Ok(Resolution::Ambiguous);
                }
                resolved = current;
            }
            Ok(resolved)
        }
    }
}

pub(super) fn export_names(
    plans: &[Plan],
    index: usize,
    visited: &mut HashSet<usize>,
    names: &mut BTreeSet<ExportName>,
    include_default: bool,
) {
    if !visited.insert(index) {
        return;
    }
    let default = "default".encode_utf16().collect::<Vec<_>>();
    names.extend(
        plans[index]
            .exports
            .keys()
            .filter(|name| include_default || **name != default)
            .cloned(),
    );
    for &other in &plans[index].stars {
        export_names(plans, other, visited, names, false);
    }
}

pub(super) fn evaluation_order(plans: &[Plan], index: usize, visited: &mut [bool], order: &mut Vec<usize>) {
    if std::mem::replace(&mut visited[index], true) {
        return;
    }
    for &dependency in &plans[index].dependencies {
        evaluation_order(plans, dependency, visited, order);
    }
    order.push(index);
}
