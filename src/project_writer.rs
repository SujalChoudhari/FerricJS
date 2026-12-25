use std::{
    env,
    fs,
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
};

use crate::{GENERATED_BIN, Program, Result};

pub(super) fn write_project(directory: &Path, program: &Program) -> Result<()> {
    let src = directory.join("src");
    fs::create_dir_all(&src)?;
    if let Some(rust) = &program.direct_rust {
        return write_direct_project(directory, &src, rust, program);
    }
    write_embedded_project(directory, &src, program)
}

fn write_direct_project(directory: &Path, src: &Path, rust: &str, program: &Program) -> Result<()> {
        if program.vm_needs_parser {
            fs::write(
                directory.join("Cargo.toml"),
                include_str!("../templates/aot/Cargo.vm.toml"),
            )?;
            fs::write(
                directory.join("Cargo.lock"),
                include_str!("../templates/aot/Cargo.vm.lock"),
            )?;
        } else {
            fs::write(
                directory.join("Cargo.toml"),
                include_str!("../templates/aot/Cargo.toml"),
            )?;
            fs::write(
                directory.join("Cargo.lock"),
                include_str!("../templates/aot/Cargo.lock"),
            )?;
        }
        fs::write(
            directory.join("README.md"),
            include_str!("../templates/aot/README.md"),
        )?;
        fs::write(src.join("main.rs"), rust)?;
    write_aot_template_dirs(src, program.uses_ferric_vm)
}

fn write_template_dir(src: &Path, subdir: &str, files: &[(&str, &str)]) -> Result<()> {
    let dir = src.join(subdir);
    fs::create_dir_all(&dir)?;
    for (name, contents) in files {
        fs::write(dir.join(name), contents)?;
    }
    Ok(())
}

fn write_aot_template_dirs(src: &Path, uses_ferric_vm: bool) -> Result<()> {
    write_runtime_templates(src)?;
    write_stdlib_templates(src)?;
    write_temporal_and_vm_templates(src, uses_ferric_vm)
}

fn write_runtime_templates(src: &Path) -> Result<()> {
    write_template_dir(
        src,
        "runtime",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/mod.rs")),
            ("bigint.rs", include_str!("../templates/aot/runtime/bigint.rs")),
            ("classes.rs", include_str!("../templates/aot/runtime/classes.rs")),
            ("error.rs", include_str!("../templates/aot/runtime/error.rs")),
            ("function.rs", include_str!("../templates/aot/runtime/function.rs")),
            ("globals.rs", include_str!("../templates/aot/runtime/globals.rs")),
            ("host_modules.rs", include_str!("../templates/aot/runtime/host_modules.rs")),
            ("iterator.rs", include_str!("../templates/aot/runtime/iterator.rs")),
            ("math.rs", include_str!("../templates/aot/runtime/math.rs")),
            ("primitives.rs", include_str!("../templates/aot/runtime/primitives.rs")),
            ("proxy_reflect.rs", include_str!("../templates/aot/runtime/proxy_reflect.rs")),
            ("symbol.rs", include_str!("../templates/aot/runtime/symbol.rs")),
            ("uri.rs", include_str!("../templates/aot/runtime/uri.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/array",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/array/mod.rs")),
            ("storage.rs", include_str!("../templates/aot/runtime/array/storage.rs")),
            ("methods.rs", include_str!("../templates/aot/runtime/array/methods.rs")),
            ("mutating_methods.rs", include_str!("../templates/aot/runtime/array/mutating_methods.rs")),
            ("constructor.rs", include_str!("../templates/aot/runtime/array/constructor.rs")),
            ("extra_methods.rs", include_str!("../templates/aot/runtime/array/extra_methods.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/object",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/object/mod.rs")),
            ("storage.rs", include_str!("../templates/aot/runtime/object/storage.rs")),
            ("operations.rs", include_str!("../templates/aot/runtime/object/operations.rs")),
            ("keys.rs", include_str!("../templates/aot/runtime/object/keys.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/property_ops",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/property_ops/mod.rs")),
            ("lookup.rs", include_str!("../templates/aot/runtime/property_ops/lookup.rs")),
            ("define.rs", include_str!("../templates/aot/runtime/property_ops/define.rs")),
            ("set.rs", include_str!("../templates/aot/runtime/property_ops/set.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/number_ops",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/number_ops/mod.rs")),
            ("vec_ops.rs", include_str!("../templates/aot/runtime/number_ops/vec_ops.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/value",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/value/mod.rs")),
            ("ops.rs", include_str!("../templates/aot/runtime/value/ops.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/string",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/string/mod.rs")),
            ("extra_methods.rs", include_str!("../templates/aot/runtime/string/extra_methods.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "runtime/json",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/json/mod.rs")),
            ("parser.rs", include_str!("../templates/aot/runtime/json/parser.rs")),
            ("writer.rs", include_str!("../templates/aot/runtime/json/writer.rs")),
        ],
    )
}

fn write_stdlib_templates(src: &Path) -> Result<()> {
    write_template_dir(
        src,
        "promise",
        &[
            ("mod.rs", include_str!("../templates/aot/promise/mod.rs")),
            ("jobs.rs", include_str!("../templates/aot/promise/jobs.rs")),
            ("intrinsics.rs", include_str!("../templates/aot/promise/intrinsics.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "regexp",
        &[
            ("mod.rs", include_str!("../templates/aot/regexp/mod.rs")),
            ("intrinsics.rs", include_str!("../templates/aot/regexp/intrinsics.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "date",
        &[
            ("mod.rs", include_str!("../templates/aot/date/mod.rs")),
            ("intrinsics.rs", include_str!("../templates/aot/date/intrinsics.rs")),
        ],
    )?;
    fs::write(src.join("modules.rs"), include_str!("../templates/aot/modules.rs"))?;
    fs::write(src.join("gc.rs"), include_str!("../templates/aot/gc.rs"))?;
    fs::write(src.join("generator.rs"), include_str!("../templates/aot/generator.rs"))?;
    write_template_dir(
        src,
        "typed_array",
        &[
            ("mod.rs", include_str!("../templates/aot/typed_array/mod.rs")),
            ("array_buffer.rs", include_str!("../templates/aot/typed_array/array_buffer.rs")),
            ("atomics.rs", include_str!("../templates/aot/typed_array/atomics.rs")),
            ("data_view.rs", include_str!("../templates/aot/typed_array/data_view.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "typed_array/typed_array_ops",
        &[
            ("mod.rs", include_str!("../templates/aot/typed_array/typed_array_ops/mod.rs")),
            ("methods.rs", include_str!("../templates/aot/typed_array/typed_array_ops/methods.rs")),
            ("ctors.rs", include_str!("../templates/aot/typed_array/typed_array_ops/ctors.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "collections",
        &[
            ("mod.rs", include_str!("../templates/aot/collections/mod.rs")),
            ("map.rs", include_str!("../templates/aot/collections/map.rs")),
            ("set.rs", include_str!("../templates/aot/collections/set.rs")),
            ("weak.rs", include_str!("../templates/aot/collections/weak.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "extras",
        &[
            ("mod.rs", include_str!("../templates/aot/extras/mod.rs")),
            ("disposable.rs", include_str!("../templates/aot/extras/disposable.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "extras/iterator_helpers",
        &[
            ("mod.rs", include_str!("../templates/aot/extras/iterator_helpers/mod.rs")),
            ("methods.rs", include_str!("../templates/aot/extras/iterator_helpers/methods.rs")),
            ("transforms.rs", include_str!("../templates/aot/extras/iterator_helpers/transforms.rs")),
        ],
    )
}

fn write_temporal_and_vm_templates(src: &Path, uses_ferric_vm: bool) -> Result<()> {
    write_template_dir(
        src,
        "temporal",
        &[
            ("mod.rs", include_str!("../templates/aot/temporal/mod.rs")),
            ("duration.rs", include_str!("../templates/aot/temporal/duration.rs")),
            ("instant.rs", include_str!("../templates/aot/temporal/instant.rs")),
            ("options.rs", include_str!("../templates/aot/temporal/options.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "temporal/plain_date_time",
        &[
            ("mod.rs", include_str!("../templates/aot/temporal/plain_date_time/mod.rs")),
            ("dt.rs", include_str!("../templates/aot/temporal/plain_date_time/dt.rs")),
        ],
    )?;
    write_template_dir(
        src,
        "temporal/zoned_date_time",
        &[
            ("mod.rs", include_str!("../templates/aot/temporal/zoned_date_time/mod.rs")),
            ("zdt.rs", include_str!("../templates/aot/temporal/zoned_date_time/zdt.rs")),
            ("ym_md.rs", include_str!("../templates/aot/temporal/zoned_date_time/ym_md.rs")),
        ],
    )?;
    if uses_ferric_vm {
        write_template_dir(
            src,
            "ferric_vm",
            &[
                ("mod.rs", include_str!("../templates/aot/ferric_vm/mod.rs")),
                ("frame.rs", include_str!("../templates/aot/ferric_vm/frame.rs")),
            ],
        )?;
        write_template_dir(
            src,
            "ferric_vm/exec",
            &[
                ("mod.rs", include_str!("../templates/aot/ferric_vm/exec/mod.rs")),
                ("fast_sync.rs", include_str!("../templates/aot/ferric_vm/exec/fast_sync.rs")),
            ],
        )?;
        write_template_dir(
            src,
            "ferric_vm/compiler",
            &[
                ("mod.rs", include_str!("../templates/aot/ferric_vm/compiler/mod.rs")),
                ("eval_module.rs", include_str!("../templates/aot/ferric_vm/compiler/eval_module.rs")),
                ("stmt.rs", include_str!("../templates/aot/ferric_vm/compiler/stmt.rs")),
                ("expr.rs", include_str!("../templates/aot/ferric_vm/compiler/expr.rs")),
            ],
        )?;
    }
    Ok(())
}

fn write_embedded_project(directory: &Path, src: &Path, program: &Program) -> Result<()> {
    let mut manifest = include_str!("../Cargo.toml").replace(
        "name = \"shipment\"",
        &format!("name = \"{GENERATED_BIN}\""),
    );
    program.config.add_dependencies(&mut manifest)?;
    fs::write(directory.join("Cargo.toml"), manifest)?;
    fs::write(directory.join("Cargo.lock"), include_str!("../Cargo.lock"))?;
    fs::write(src.join("lib.rs"), include_str!("lib.rs"))?;
    fs::write(src.join("early_errors.rs"), include_str!("early_errors.rs"))?;
    fs::write(src.join("host.rs"), include_str!("host.rs"))?;
    fs::write(src.join("host_event_loop.rs"), include_str!("host_event_loop.rs"))?;
    fs::write(
        src.join("main.rs"),
        include_str!("../templates/launcher.rs"),
    )?;
    fs::write(src.join("program.js"), &program.source)?;
    fs::write(
        src.join("source-name.txt"),
        program.entry.to_string_lossy().as_bytes(),
    )?;
    let mut embedded = String::from("&[\n");
    for module in &program.modules {
        use std::fmt::Write;
        let source = module.source.as_ref().map_err(String::as_str)?;
        writeln!(
            embedded,
            "    ({:?}, {:?}),",
            module.path.to_string_lossy(),
            source
        )?;
    }
    embedded.push_str("]\n");
    fs::write(src.join("modules.rs"), embedded)?;
    let (registration, declarations) = program.config.generate();
    fs::write(src.join("native_modules.rs"), registration)?;
    if !program.config.is_empty() {
        fs::write(directory.join("ferric-native.d.ts"), declarations)?;
        let status = cargo_command()
            .arg("generate-lockfile")
            .current_dir(directory)
            .status()
            .map_err(|error| format!("could not start Cargo for native dependencies: {error}"))?;
        if !status.success() {
            return Err(format!("Cargo could not lock native dependencies ({status})").into());
        }
    }
    fs::write(
        directory.join("README.md"),
        include_str!("../templates/README.md"),
    )?;
    Ok(())
}


pub(super) fn cargo_command() -> Process {
    Process::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

pub(super) fn compile(directory: &Path, release: bool, vm_parser: bool) -> Result<PathBuf> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Process::new(&cargo);
    command.args([
        "build",
        "--locked",
        "--no-default-features",
        "--message-format=json-render-diagnostics",
    ]);
    if vm_parser {
        command.args(["--features", "parser"]);
    }
    if release {
        command.arg("--release");
    }
    let output = command
        .current_dir(directory)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| {
            format!(
                "could not start Cargo ({}): {error}",
                Path::new(&cargo).display()
            )
        })?;

    if !output.status.success() {
        return Err(format!("Cargo build failed ({})", output.status).into());
    }

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if message["reason"] == "compiler-artifact"
            && message["target"]["name"] == GENERATED_BIN
            && let Some(path) = message["executable"].as_str()
        {
            return Ok(PathBuf::from(path));
        }
    }

    Err("Cargo finished without reporting the executable path".into())
}
