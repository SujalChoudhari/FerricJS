use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    crates: BTreeMap<String, Crate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Crate {
    path: PathBuf,
    package: String,
    exports: BTreeMap<String, Signature>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Signature {
    args: Vec<Kind>,
    returns: Kind,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Number,
    Boolean,
    String,
    Bytes,
}

impl Kind {
    fn rust(self) -> &'static str {
        match self {
            Self::Number => "f64",
            Self::Boolean => "bool",
            Self::String => "String",
            Self::Bytes => "Vec<u8>",
        }
    }

    fn typescript(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::String => "string",
            Self::Bytes => "Uint8Array",
        }
    }
}

impl Config {
    pub fn load(entry: &Path) -> crate::Result<Self> {
        let directory = entry.canonicalize()?;
        let directory = directory.parent().ok_or("entry path has no parent")?;
        let path = directory.join("ferric.json");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("{}: {error}", path.display()).into()),
        };
        let mut config: Self =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut paths = BTreeSet::new();
        for (name, krate) in &mut config.crates {
            if !identifier(name) || krate.package.is_empty() || krate.exports.is_empty() {
                return Err(format!(
                    "{}: invalid native crate configuration for {name:?}",
                    path.display()
                )
                .into());
            }
            if !krate.path.is_relative() {
                return Err(format!(
                    "{}: native crate {name:?} requires a relative path",
                    path.display()
                )
                .into());
            }
            krate.path = directory
                .join(&krate.path)
                .canonicalize()
                .map_err(|error| format!("{}: native crate {name:?}: {error}", path.display()))?;
            let cargo_path = krate
                .path
                .to_str()
                .ok_or("native Cargo paths must be UTF-8")?;
            if cargo_path.chars().any(char::is_control) || !krate.path.join("Cargo.toml").is_file()
            {
                return Err(format!(
                    "{}: expected a directory containing Cargo.toml for {name:?}",
                    path.display()
                )
                .into());
            }
            if !paths.insert(krate.path.clone()) {
                return Err(format!(
                    "{}: native crate path appears more than once",
                    path.display()
                )
                .into());
            }
            for export in krate.exports.keys() {
                if !identifier(export)
                    || matches!(
                        export.as_str(),
                        "self" | "Self" | "super" | "crate" | "default"
                    )
                {
                    return Err(format!(
                        "{}: unsupported native export name {export:?}",
                        path.display()
                    )
                    .into());
                }
            }
        }
        Ok(config)
    }

    pub fn is_empty(&self) -> bool {
        self.crates.is_empty()
    }

    pub fn exports(&self) -> impl Iterator<Item = (String, Vec<String>)> + '_ {
        self.crates.iter().map(|(name, krate)| {
            (
                format!("rust:{name}"),
                krate.exports.keys().cloned().collect(),
            )
        })
    }

    pub fn add_dependencies(&self, manifest: &mut String) -> crate::Result<()> {
        for (index, krate) in self.crates.values().enumerate() {
            let path = serde_json::to_string(
                krate
                    .path
                    .to_str()
                    .ok_or("native Cargo paths must be UTF-8")?,
            )?;
            let package = serde_json::to_string(&krate.package)?;
            writeln!(
                manifest,
                "\n[dependencies.ferric_native_{index}]\npath = {path}\npackage = {package}"
            )?;
        }
        Ok(())
    }

    pub fn generate(&self) -> (String, String) {
        let mut rust = String::from(
            "pub fn install(_loader: &ferricjs::host::HostModuleLoader, _context: &mut boa_engine::Context) {\n",
        );
        let mut types = String::new();
        for (index, (name, krate)) in self.crates.iter().enumerate() {
            writeln!(types, "declare module \"rust:{name}\" {{").unwrap();
            writeln!(
                rust,
                "_loader.insert(\"rust:{name}\", ferricjs::host::native_module(&["
            )
            .unwrap();
            for (export, signature) in &krate.exports {
                let mut args = Vec::new();
                let mut ts_args = Vec::new();
                for (arg, kind) in signature.args.iter().enumerate() {
                    args.push(format!(
                        "ferricjs::host::argument::<{}>(args, {arg}, context)?",
                        kind.rust()
                    ));
                    ts_args.push(format!("arg{}: {}", arg + 1, kind.typescript()));
                }
                writeln!(
                    types,
                    "  export function {export}({}): {};",
                    ts_args.join(", "),
                    signature.returns.typescript()
                )
                .unwrap();
                let arg_name = if args.is_empty() { "_args" } else { "args" };
                writeln!(
                    rust,
                    "(\"{export}\", {}, |_, {arg_name}, context| {{",
                    args.len()
                )
                .unwrap();
                writeln!(
                    rust,
                    "let result: Result<{}, _> = ferric_native_{index}::r#{export}({});",
                    signature.returns.rust(),
                    args.join(", ")
                )
                .unwrap();
                rust.push_str("ferricjs::host::native_result(result, context)\n}),\n");
            }
            types.push_str("}\n");
            rust.push_str("], _context));\n");
        }
        rust.push_str("}\n");
        (rust, types)
    }
}

fn identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && name != "_"
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
