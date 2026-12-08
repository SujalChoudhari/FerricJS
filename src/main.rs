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
#[command(version, about = "Build standalone JavaScript programs through Rust")]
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
    /// Generate a Cargo project that embeds a classic script.
    EmitRust {
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Build a native executable from a classic script.
    Build {
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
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
    match run(Cli::parse().command) {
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
            read_and_check(&input, source_type)?;
        }
        Command::EmitRust { input, output } => {
            let source = read_classic_script(&input)?;
            let staging = tempfile::tempdir_in(output_parent(&output))?;
            let project = staging.path().join("project");
            write_project(&project, &input, &source)?;
            fs::create_dir(&output).map_err(|error| format!("{}: {error}", output.display()))?;
            if let Err(error) = fs::rename(&project, &output) {
                let _ = fs::remove_dir(&output);
                return Err(format!("{}: {error}", output.display()).into());
            }
            println!("Created {} (embedded Boa runtime)", output.display());
        }
        Command::Build { input, output } => {
            validate_executable_destination(&input, &output)?;
            let source = read_classic_script(&input)?;
            let workspace = tempfile::tempdir()?;
            write_project(workspace.path(), &input, &source)?;
            let executable = compile(workspace.path())?;
            let staging = tempfile::tempdir_in(output_parent(&output))?;
            let staged_executable = staging.path().join("program");
            fs::copy(executable, &staged_executable)?;
            fs::rename(staged_executable, &output)
                .map_err(|error| format!("{}: {error}", output.display()))?;
            println!("Built {} (embedded Boa runtime)", output.display());
        }
    }

    Ok(())
}

fn read_classic_script(input: &Path) -> Result<String> {
    if SourceType::from_path(input) == SourceType::Module {
        let source = read_and_check(input, SourceType::Module)?;
        check_local_imports(input, &source)?;
        return Err(format!(
            "{}: unsupported build feature: ES module packaging is not implemented (use shipment check to validate the module)",
            input.display()
        )
        .into());
    }

    read_and_check(input, SourceType::Script)
}

fn check_local_imports(input: &Path, source: &str) -> Result<()> {
    use std::rc::Rc;

    use boa_engine::{
        Context, JsError, Source,
        builtins::promise::PromiseState,
        module::{Module, SimpleModuleLoader},
    };

    let path = input.canonicalize()?;
    let loader = SimpleModuleLoader::new(output_parent(&path))?;
    let context = &mut Context::builder().module_loader(Rc::new(loader)).build()?;
    let module = Module::parse(Source::from_bytes(source).with_path(&path), None, context)?;
    let pending = module.load(context);
    context.run_jobs()?;
    match pending.state() {
        PromiseState::Fulfilled(_) => Ok(()),
        PromiseState::Rejected(error) => Err(format!(
            "{}: Boa module loading error: {}",
            input.display(),
            JsError::from_opaque(error)
        )
        .into()),
        PromiseState::Pending => {
            Err(format!("{}: Boa module loading did not finish", input.display()).into())
        }
    }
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

fn write_project(directory: &Path, input: &Path, source: &str) -> Result<()> {
    let src = directory.join("src");
    fs::create_dir_all(&src)?;
    let manifest = include_str!("../Cargo.toml").replace(
        "name = \"shipment\"",
        &format!("name = \"{GENERATED_BIN}\""),
    );
    fs::write(directory.join("Cargo.toml"), manifest)?;
    fs::write(directory.join("Cargo.lock"), include_str!("../Cargo.lock"))?;
    fs::write(src.join("lib.rs"), include_str!("lib.rs"))?;
    fs::write(
        src.join("main.rs"),
        include_str!("../templates/launcher.rs"),
    )?;
    fs::write(src.join("program.js"), source)?;
    fs::write(
        src.join("source-name.txt"),
        input.to_string_lossy().as_bytes(),
    )?;
    fs::write(
        directory.join("README.md"),
        include_str!("../templates/README.md"),
    )?;
    Ok(())
}

fn compile(directory: &Path) -> Result<PathBuf> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Process::new(&cargo)
        .args([
            "build",
            "--locked",
            "--no-default-features",
            "--message-format=json-render-diagnostics",
        ])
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
