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

fn write_aot_template_dirs(src: &Path, uses_ferric_vm: bool) -> Result<()> {
    let write_template_dir = |subdir: &str, files: &[(&str, &str)]| -> Result<()> {
        let dir = src.join(subdir);
        fs::create_dir_all(&dir)?;
        for (name, contents) in files {
            fs::write(dir.join(name), contents)?;
        }
        Ok(())
    };
    write_template_dir(
        "runtime",
        &[
            ("mod.rs", include_str!("../templates/aot/runtime/mod.rs")),
            ("array.rs", include_str!("../templates/aot/runtime/array.rs")),
            ("bigint.rs", include_str!("../templates/aot/runtime/bigint.rs")),
            ("classes.rs", include_str!("../templates/aot/runtime/classes.rs")),
            ("error.rs", include_str!("../templates/aot/runtime/error.rs")),
            ("function.rs", include_str!("../templates/aot/runtime/function.rs")),
            ("globals.rs", include_str!("../templates/aot/runtime/globals.rs")),
            ("iterator.rs", include_str!("../templates/aot/runtime/iterator.rs")),
            ("json.rs", include_str!("../templates/aot/runtime/json.rs")),
            ("math.rs", include_str!("../templates/aot/runtime/math.rs")),
            ("number_ops.rs", include_str!("../templates/aot/runtime/number_ops.rs")),
            ("object.rs", include_str!("../templates/aot/runtime/object.rs")),
            ("primitives.rs", include_str!("../templates/aot/runtime/primitives.rs")),
            ("property_ops.rs", include_str!("../templates/aot/runtime/property_ops.rs")),
            ("proxy_reflect.rs", include_str!("../templates/aot/runtime/proxy_reflect.rs")),
            ("string.rs", include_str!("../templates/aot/runtime/string.rs")),
            ("symbol.rs", include_str!("../templates/aot/runtime/symbol.rs")),
            ("uri.rs", include_str!("../templates/aot/runtime/uri.rs")),
            ("value.rs", include_str!("../templates/aot/runtime/value.rs")),
        ],
    )?;
    fs::write(
        src.join("promise.rs"),
        include_str!("../templates/aot/promise.rs"),
    )?;
    fs::write(
        src.join("modules.rs"),
        include_str!("../templates/aot/modules.rs"),
    )?;
        write_template_dir(
            "typed_array",
            &[
                ("mod.rs", include_str!("../templates/aot/typed_array/mod.rs")),
                ("array_buffer.rs", include_str!("../templates/aot/typed_array/array_buffer.rs")),
                ("atomics.rs", include_str!("../templates/aot/typed_array/atomics.rs")),
                ("data_view.rs", include_str!("../templates/aot/typed_array/data_view.rs")),
                ("typed_array_ops.rs", include_str!("../templates/aot/typed_array/typed_array_ops.rs")),
            ],
        )?;
        fs::write(
            src.join("gc.rs"),
            include_str!("../templates/aot/gc.rs"),
        )?;
        write_template_dir(
            "collections",
            &[
                ("mod.rs", include_str!("../templates/aot/collections/mod.rs")),
                ("map.rs", include_str!("../templates/aot/collections/map.rs")),
                ("set.rs", include_str!("../templates/aot/collections/set.rs")),
                ("weak.rs", include_str!("../templates/aot/collections/weak.rs")),
            ],
        )?;
        fs::write(
            src.join("regexp.rs"),
            include_str!("../templates/aot/regexp.rs"),
        )?;
        fs::write(
            src.join("date.rs"),
            include_str!("../templates/aot/date.rs"),
        )?;
        fs::write(
            src.join("generator.rs"),
            include_str!("../templates/aot/generator.rs"),
        )?;
        write_template_dir(
            "extras",
            &[
                ("mod.rs", include_str!("../templates/aot/extras/mod.rs")),
                ("disposable.rs", include_str!("../templates/aot/extras/disposable.rs")),
                ("iterator_helpers.rs", include_str!("../templates/aot/extras/iterator_helpers.rs")),
            ],
        )?;
        write_template_dir(
            "temporal",
            &[
                ("mod.rs", include_str!("../templates/aot/temporal/mod.rs")),
                ("duration.rs", include_str!("../templates/aot/temporal/duration.rs")),
                ("instant.rs", include_str!("../templates/aot/temporal/instant.rs")),
                ("options.rs", include_str!("../templates/aot/temporal/options.rs")),
                ("plain_date_time.rs", include_str!("../templates/aot/temporal/plain_date_time.rs")),
                ("zoned_date_time.rs", include_str!("../templates/aot/temporal/zoned_date_time.rs")),
            ],
        )?;
    if uses_ferric_vm {
            write_template_dir(
                "ferric_vm",
                &[
                    ("mod.rs", include_str!("../templates/aot/ferric_vm/mod.rs")),
                    ("compiler.rs", include_str!("../templates/aot/ferric_vm/compiler.rs")),
                    ("exec.rs", include_str!("../templates/aot/ferric_vm/exec.rs")),
                    ("frame.rs", include_str!("../templates/aot/ferric_vm/frame.rs")),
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
