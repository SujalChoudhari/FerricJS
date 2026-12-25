mod aot;
mod aot_inference;
mod dynamic_aot;
mod module_aot;
mod native_config;
mod packaging;
mod project_writer;

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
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
        /// Preflight direct AOT compilation without writing artifacts or invoking Cargo.
        #[arg(long, conflicts_with = "embedded", conflicts_with = "vm")]
        aot_only: bool,
        /// Preflight hybrid direct AOT + FerricVM lowering without writing artifacts.
        #[arg(long, conflicts_with = "embedded", conflicts_with = "aot_only")]
        vm: bool,
        /// Check embedded module graph and native crate config.
        #[arg(long)]
        embedded: bool,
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
        Command::Check {
            input,
            source_type,
            aot_only,
            vm,
            embedded: _,
        } => {
            if aot_only || vm {
                let program = read_program(&input, false, aot_only, vm, true, &[])?;
                println!(
                    "Checked {} ({})",
                    input.display(),
                    program.execution_path()
                );
                return Ok(());
            }
            let source_type = source_type.map_or_else(|| SourceType::from_path(&input), Into::into);
            let source = read_and_check(&input, source_type)?;
            if source_type == SourceType::Module {
                let config = native_config::Config::load(&input)?;
                let entry = input.canonicalize()?;
                let modules = collect_modules(&input, &entry, &source, &config, false)?;
                if !config.is_empty() {
                    let workspace = tempfile::tempdir()?;
                    project_writer::write_project(
                        workspace.path(),
                        &Program {
                            entry,
                            source,
                            modules,
                            config,
                            direct_rust: None,
                            uses_ferric_vm: false,
                            vm_needs_parser: false,
                            specialization_note: None,
                        },
                    )?;
                    project_writer::cargo_command()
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
            project_writer::write_project(&project, &program)?;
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
            project_writer::write_project(workspace.path(), &program)?;
            let executable = project_writer::compile(workspace.path(), release, program.vm_needs_parser)?;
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

pub(crate) struct Program {
    pub(crate) entry: PathBuf,
    pub(crate) source: String,
    pub(crate) modules: Vec<packaging::ModuleSource>,
    pub(crate) direct_rust: Option<String>,
    pub(crate) uses_ferric_vm: bool,
    pub(crate) vm_needs_parser: bool,
    pub(crate) specialization_note: Option<&'static str>,
    pub(crate) config: native_config::Config,
}

impl Program {
    fn execution_path(&self) -> String {
        let base = if self.uses_ferric_vm {
            "direct Rust compilation + FerricVM"
        } else if self.direct_rust.is_some() {
            "direct Rust compilation"
        } else {
            "embedded Boa runtime"
        };
        match self.specialization_note {
            Some(note) => format!("{base}; {note}"),
            None => base.to_owned(),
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
    let specialization_note = if embedded {
        None
    } else if source_type == SourceType::Module {
        if !specialize {
            eprintln!(
                "note: {}: --no-type-specialization has no effect for ES module builds (modules use general Value lowering)",
                input.display()
            );
        }
        Some("general Value (module lowering)")
    } else if specialize {
        Some("type-specialized")
    } else {
        Some("general Value")
    };
    let (direct_rust, uses_ferric_vm, vm_needs_parser) = if embedded {
        (None, false, false)
    } else {
        lower_direct_program(input, source_type, &source, &preludes, &entry, &modules, script_has_import, &script_requests, aot_only, vm, specialize)?
    };
    Ok(Program {
        entry,
        source,
        modules,
        direct_rust,
        uses_ferric_vm,
        vm_needs_parser,
        specialization_note,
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


fn lower_direct_program(
    input: &Path,
    source_type: SourceType,
    source: &str,
    preludes: &[String],
    entry: &Path,
    modules: &[packaging::ModuleSource],
    script_has_import: bool,
    script_requests: &[String],
    aot_only: bool,
    vm: bool,
    specialize: bool,
) -> Result<(Option<String>, bool, bool)> {
    let mut uses_ferric_vm = false;
    let mut vm_needs_parser = false;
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
            let advice = if reason.contains("FerricVM")
                || reason.contains("eval")
                || reason.contains("new Function")
                || reason.contains("runtime-generated")
                || reason.contains("runtime-created")
            {
                "Omit --aot-only (or pass --vm) to bundle FerricVM, or use --embedded for Boa."
            } else if reason.contains("ferric:csv")
                || reason.contains("rust:")
                || reason.contains("unavailable standalone import")
                || reason.contains("native modules require relative source imports")
            {
                "Use --embedded for ferric:csv / rust:* host bindings, or use relative ./ / ../ module paths."
            } else {
                "Use --embedded to package the program with a JavaScript engine."
            };
            format!(
                "{}: direct compilation unavailable: {reason}\n  {advice}",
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
    Ok((Some(rust), uses_ferric_vm, vm_needs_parser))
}
