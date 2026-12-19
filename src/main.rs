mod aot;
mod aot_inference;
mod dynamic_aot;
mod module_aot;
mod native_config;
mod packaging;

use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command as Process, ExitCode, Stdio},
};

use clap::{Parser, Subcommand, ValueEnum};
use ferricjs::SourceType;

const GENERATED_BIN: &str = "ferricjs-program";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(name = "shipment", version, about = "Build standalone JavaScript programs through Rust")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check JavaScript syntax without running it.
    Check {
        input: PathBuf,
        #[arg(long, value_enum)]
        source_type: Option<ParseGoal>,
    },
    /// Generate a Cargo project from a JavaScript entry.
    EmitRust {
        input: PathBuf,
        /// Require direct JavaScript-to-Rust compilation (the default).
        #[arg(long, hide = true, conflicts_with = "embedded")]
        aot_only: bool,
        #[arg(long, hide = true, conflicts_with = "embedded")]
        test_script: Vec<PathBuf>,
        /// Opt into packaging JavaScript with Boa.
        #[arg(long)]
        embedded: bool,
        /// Force bundling FerricVM alongside direct Rust compilation.
        #[arg(long, conflicts_with = "embedded", conflicts_with = "aot_only")]
        vm: bool,
        /// Disable inference-based native specialization.
        #[arg(long, conflicts_with = "embedded")]
        no_type_specialization: bool,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Build a native executable from a JavaScript entry.
    Build {
        input: PathBuf,
        /// Require direct JavaScript-to-Rust compilation (the default).
        #[arg(long, hide = true, conflicts_with = "embedded")]
        aot_only: bool,
        #[arg(long, hide = true, conflicts_with = "embedded")]
        test_script: Vec<PathBuf>,
        /// Opt into packaging JavaScript with Boa.
        #[arg(long)]
        embedded: bool,
        /// Force bundling FerricVM alongside direct Rust compilation.
        #[arg(long, conflicts_with = "embedded", conflicts_with = "aot_only")]
        vm: bool,
        /// Disable inference-based native specialization.
        #[arg(long, conflicts_with = "embedded")]
        no_type_specialization: bool,
        /// Build an optimized executable.
        #[arg(long)]
        release: bool,
        /// Output path (defaults to the entry filename without its extension).
        #[arg(short, long, value_name = "PATH")]
        output: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ParseGoal {
    Script,
    Module,
}

impl From<ParseGoal> for SourceType {
    fn from(goal: ParseGoal) -> Self {
        match goal {
            ParseGoal::Script => Self::Script,
            ParseGoal::Module => Self::Module,
        }
    }
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    let res = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || run(command).map_err(|e| e.to_string()))
        .expect("failed to spawn compiler thread")
        .join()
        .expect("compiler thread panicked");
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("shipment: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Check { input, source_type } => {
            let source_type = source_type.map_or_else(|| SourceType::from_path(&input), Into::into);
            let source = read_and_check(&input, source_type)?;
            if source_type == SourceType::Module {
                let config = native_config::Config::load(&input)?;
                let entry = input.canonicalize()?;
                let modules = collect_modules(&input, &entry, &source, &config, false)?;
                if !config.is_empty() {
                    let workspace = tempfile::tempdir()?;
                    write_project(
                        workspace.path(),
                        &Program {
                            entry,
                            source,
                            modules,
                            config,
                            direct_rust: None,
                            uses_ferric_vm: false,
                            vm_needs_parser: false,
                        },
                    )?;
                    cargo_command()
                        .args(["check", "--locked", "--no-default-features"])
                        .current_dir(workspace.path())
                        .status()
                        .and_then(|status| {
                            if status.success() {
                                Ok(())
                            } else {
                                Err(std::io::Error::other(format!(
                                    "Cargo check failed ({status})"
                                )))
                            }
                        })?;
                }
            }
        }
        Command::EmitRust {
            input,
            output,
            aot_only,
            test_script,
            embedded,
            vm,
            no_type_specialization,
        } => {
            let program = read_program(&input, embedded, aot_only, vm, !no_type_specialization, &test_script)?;
            let staging = tempfile::tempdir_in(output_parent(&output))?;
            let project = staging.path().join("project");
            write_project(&project, &program)?;
            fs::create_dir(&output).map_err(|error| format!("{}: {error}", output.display()))?;
            if let Err(error) = fs::rename(&project, &output) {
                let _ = fs::remove_dir(&output);
                return Err(format!("{}: {error}", output.display()).into());
            }
            println!(
                "Created {} ({})",
                output.display(),
                program.execution_path()
            );
        }
        Command::Build {
            input,
            output,
            aot_only,
            test_script,
            embedded,
            vm,
            release,
            no_type_specialization,
        } => {
            let output = output.map_or_else(|| default_executable_path(&input), Ok)?;
            validate_executable_destination(&input, &output)?;
            for script in &test_script {
                validate_executable_destination(script, &output)?;
            }
            let program = read_program(&input, embedded, aot_only, vm, !no_type_specialization, &test_script)?;
            for module in &program.modules {
                validate_executable_destination(&module.path, &output)?;
            }
            let workspace = tempfile::tempdir()?;
            write_project(workspace.path(), &program)?;
            let executable = compile(workspace.path(), release, program.vm_needs_parser)?;
            let staging = tempfile::tempdir_in(output_parent(&output))?;
            let staged_executable = staging.path().join("program");
            fs::copy(executable, &staged_executable)?;
            fs::rename(staged_executable, &output)
                .map_err(|error| format!("{}: {error}", output.display()))?;
            println!("Built {} ({})", output.display(), program.execution_path());
        }
    }

    Ok(())
}

struct Program {
    entry: PathBuf,
    source: String,
    modules: Vec<packaging::ModuleSource>,
    direct_rust: Option<String>,
    uses_ferric_vm: bool,
    vm_needs_parser: bool,
    config: native_config::Config,
}

impl Program {
    fn execution_path(&self) -> &'static str {
        if self.uses_ferric_vm {
            "direct Rust compilation + FerricVM"
        } else if self.direct_rust.is_some() {
            "direct Rust compilation"
        } else {
            "embedded Boa runtime"
        }
    }
}

fn read_program(
    input: &Path,
    embedded: bool,
    aot_only: bool,
    vm: bool,
    specialize: bool,
    test_scripts: &[PathBuf],
) -> Result<Program> {
    let source_type = SourceType::from_path(input);
    let source = read_and_check(input, source_type)?;
    let preludes = test_scripts.iter()
        .map(|script| read_and_check(script, SourceType::Script))
        .collect::<Result<Vec<_>>>()?;
    let (script_has_import, script_requests) = if !embedded && source_type == SourceType::Script {
        let mut has_import = false;
        let mut requests = Vec::new();
        for script in preludes.iter().map(String::as_str).chain([source.as_str()]) {
            let (present, literals) = module_aot::dynamic_requests(input, script, source_type)?;
            has_import |= present;
            requests.extend(literals.into_iter().filter(|request| request.starts_with("./") || request.starts_with("../")));
        }
        requests.sort();
        requests.dedup();
        (has_import, requests)
    } else {
        (false, Vec::new())
    };
    let (entry, modules, config) = if source_type == SourceType::Module {
        let path = input.canonicalize()?;
        let config = native_config::Config::load(input)?;
        let modules = collect_modules(input, &path, &source, &config, !embedded)?;
        (path, modules, config)
    } else if script_has_import {
        let entry = input.canonicalize()?;
        let config = native_config::Config::default();
        let modules = packaging::collect(&entry, String::new(), &config, true, Some(&script_requests))
            .map_err(|error| format!("{}: Boa module loading error: {error}", input.display()))?;
        (entry, modules, config)
    } else {
        (
            input.to_owned(),
            Vec::new(),
            native_config::Config::default(),
        )
    };
    if entry.to_str().is_none() || modules.iter().any(|module| module.path.to_str().is_none()) {
        return Err("source paths must be valid UTF-8 to package an executable".into());
    }
    let mut uses_ferric_vm = false;
    let mut vm_needs_parser = false;
    let direct_rust = if embedded {
        None
    } else {
        let script_referrer = script_has_import.then_some(modules.len());
        let mut rust = match source_type {
            SourceType::Script if !preludes.is_empty() => dynamic_aot::lower_test_scripts(&preludes, &source, script_referrer),
            SourceType::Script => {
                let allow_vm = !aot_only;
                if vm {
                    dynamic_aot::lower_script_with_graph(&source, specialize, true, true, script_referrer).map(|lowered| {
                        uses_ferric_vm = lowered.uses_ferric_vm;
                        vm_needs_parser = lowered.vm_needs_parser;
                        lowered.rust
                    })
                } else if specialize && script_referrer.is_none() {
                    aot::lower(&source).or_else(|_| {
                        dynamic_aot::lower_with_vm(&source, true, allow_vm, false).map(|lowered| {
                            uses_ferric_vm = lowered.uses_ferric_vm;
                            vm_needs_parser = lowered.vm_needs_parser;
                            lowered.rust
                        })
                    })
                } else {
                    dynamic_aot::lower_script_with_graph(&source, specialize, allow_vm, false, script_referrer).map(|lowered| {
                        uses_ferric_vm = lowered.uses_ferric_vm;
                        vm_needs_parser = lowered.vm_needs_parser;
                        lowered.rust
                    })
                }
            }
            SourceType::Module => module_aot::lower_with_vm(
                &entry,
                &modules,
                &preludes,
                !aot_only && preludes.is_empty(),
                vm,
            )
            .map(|lowered| {
                uses_ferric_vm = lowered.uses_ferric_vm;
                vm_needs_parser = lowered.vm_needs_parser;
                lowered.rust
            }),
        }
        .map_err(|reason| {
            format!(
                "{}: direct compilation unavailable: {reason}\n  Use --embedded to package the program with a JavaScript engine.",
                input.display()
            )
        })?;
        if script_referrer.is_some() {
            let graph = module_aot::lower_script_graph(
                &entry, &modules, &script_requests, !aot_only && preludes.is_empty(), (vm || vm_needs_parser) && preludes.is_empty(),
            ).map_err(|reason| format!("{}: direct compilation unavailable: {reason}", input.display()))?;
            if graph.uses_ferric_vm && !uses_ferric_vm {
                rust.push_str("mod ferric_vm;\n");
            }
            rust.push_str(&graph.rust);
            uses_ferric_vm |= graph.uses_ferric_vm;
            vm_needs_parser |= graph.vm_needs_parser;
        }
        if uses_ferric_vm {
            if vm_needs_parser {
                eprintln!(
                    "warning: {}: bundling FerricVM (+ boa_parser) for runtime JavaScript source; pass --aot-only to forbid",
                    input.display()
                );
            } else {
                eprintln!(
                    "warning: {}: bundling FerricVM bytecode runtime; pass --aot-only to forbid",
                    input.display()
                );
            }
        }
        Some(rust)
    };
    Ok(Program {
        entry,
        source,
        modules,
        direct_rust,
        uses_ferric_vm,
        vm_needs_parser,
        config,
    })
}

fn collect_modules(
    input: &Path,
    entry: &Path,
    source: &str,
    config: &native_config::Config,
    include_dynamic: bool,
) -> Result<Vec<packaging::ModuleSource>> {
    packaging::collect(entry, source.to_owned(), config, include_dynamic, None)
        .map_err(|error| format!("{}: Boa module loading error: {error}", input.display()).into())
}

fn read_and_check(input: &Path, source_type: SourceType) -> Result<String> {
    let source =
        fs::read_to_string(input).map_err(|error| format!("{}: {error}", input.display()))?;
    ferricjs::check(&source, input, source_type)
        .map_err(|error| format!("{}: Boa parse error: {error}", input.display()))?;
    Ok(source)
}

fn output_parent(output: &Path) -> &Path {
    output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn default_executable_path(input: &Path) -> Result<PathBuf> {
    let name = input
        .file_stem()
        .ok_or("the input must have a filename; use --output to specify the executable path")?;
    let output = PathBuf::from(name);
    if input.extension().is_none() {
        Ok(output.with_extension("out"))
    } else {
        Ok(output)
    }
}

fn validate_executable_destination(input: &Path, output: &Path) -> Result<()> {
    match fs::symlink_metadata(output) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(format!("{}: expected a regular file", output.display()).into());
            }
            if fs::canonicalize(input)? == fs::canonicalize(output)? {
                return Err(format!("{}: would overwrite the input", output.display()).into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", output.display()).into()),
    }

    Ok(())
}

fn write_project(directory: &Path, program: &Program) -> Result<()> {
    let src = directory.join("src");
    fs::create_dir_all(&src)?;
    if let Some(rust) = &program.direct_rust {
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
        let runtime_dir = src.join("runtime");
        fs::create_dir_all(&runtime_dir)?;
        for (name, contents) in [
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
        ] {
            fs::write(runtime_dir.join(name), contents)?;
        }
        fs::write(
            src.join("promise.rs"),
            include_str!("../templates/aot/promise.rs"),
        )?;
        fs::write(
            src.join("modules.rs"),
            include_str!("../templates/aot/modules.rs"),
        )?;
        let write_template_dir = |subdir: &str, files: &[(&str, &str)]| -> Result<()> {
            let dir = src.join(subdir);
            fs::create_dir_all(&dir)?;
            for (name, contents) in files {
                fs::write(dir.join(name), contents)?;
            }
            Ok(())
        };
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
        if program.uses_ferric_vm {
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
        return Ok(());
    }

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

fn cargo_command() -> Process {
    Process::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

fn compile(directory: &Path, release: bool, vm_parser: bool) -> Result<PathBuf> {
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
