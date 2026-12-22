use std::{fs, path::Path, process::Command};

fn shipment() -> Command {
    Command::new(env!("CARGO_BIN_EXE_shipment"))
}

#[test]
fn build_defaults_to_entry_stem_and_keeps_compatibility_flag() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sources")).unwrap();
    fs::write(dir.path().join("sources/demo.js"), "let invalid = ;").unwrap();
    fs::write(dir.path().join("demo"), "previous output").unwrap();
    let output = shipment()
        .current_dir(dir.path())
        .args(["build", "sources/demo.js", "--aot-only"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Boa parse error"));
    assert_eq!(
        fs::read_to_string(dir.path().join("demo")).unwrap(),
        "previous output"
    );

    fs::remove_file(dir.path().join("demo")).unwrap();
    fs::create_dir(dir.path().join("demo")).unwrap();
    let output = shipment()
        .current_dir(dir.path())
        .args(["build", "sources/demo.js"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("demo: expected a regular file"));

    let help = shipment().args(["build", "--help"]).output().unwrap();
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--output"));
    assert!(!help.contains("--aot-only"));
    let version = shipment().arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim_end(),
        concat!("shipment ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn checks_scripts_without_evaluating_or_writing_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("throw.js"),
        "throw new Error('not executed');",
    )
    .unwrap();
    let check = shipment()
        .current_dir(dir.path())
        .args(["check", "throw.js"])
        .output()
        .unwrap();
    assert!(check.status.success(), "{check:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn reports_parse_and_toolchain_errors_and_preserves_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.js");
    let app = dir.path().join("app");
    fs::write(&input, "let x = ;").unwrap();
    fs::write(&app, "previous output").unwrap();

    let check = shipment().arg("check").arg(&input).output().unwrap();
    let diagnostic = String::from_utf8_lossy(&check.stderr);
    assert!(!check.status.success());
    assert!(
        diagnostic.contains("input.js: Boa parse error"),
        "{diagnostic}"
    );
    assert!(diagnostic.contains("line 1"), "{diagnostic}");

    fs::write(&input, "console.log('hello');").unwrap();
    let build = shipment()
        .env("CARGO", dir.path().join("missing-cargo"))
        .args(["build", "--embedded"])
        .arg(&input)
        .arg("-o")
        .arg(&app)
        .output()
        .unwrap();
    assert!(!build.status.success());
    assert!(String::from_utf8_lossy(&build.stderr).contains("could not start Cargo"));
    assert_eq!(fs::read_to_string(&app).unwrap(), "previous output");
}

#[test]
fn parses_reference_fixtures() {
    let cases = [
        ("legacy.js", "script", false),
        ("legacy.js", "module", false),
        ("html-comment.js", "script", false),
        ("html-comment.js", "module", false),
        ("strict.js", "script", true),
        ("module.mjs", "module", true),
        ("module.mjs", "script", false),
    ];
    for (file, goal, accepted) in cases {
        let path = Path::new("examples/conformance").join(file);
        let output = shipment()
            .args(["check", "--source-type", goal])
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            accepted,
            "{file} as {goal}: {output:?}"
        );
    }
    assert!(
        shipment()
            .args(["check", "examples/conformance/module.mjs"])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn checks_resource_declaration_placement() {
    let directory = tempfile::tempdir().unwrap();
    for (name, source, error) in [
        (
            "top.js",
            "using resource = null;",
            Some("top level of a script"),
        ),
        (
            "switch.mjs",
            "\nswitch (1) { case 1: await using resource = null; }",
            Some("inside a switch clause"),
        ),
        ("block.js", "{ using resource = null; }", None),
        ("module.mjs", "using resource = null;", None),
    ] {
        let path = directory.path().join(name);
        fs::write(&path, source).unwrap();
        let output = shipment().arg("check").arg(&path).output().unwrap();
        if let Some(error) = error {
            assert!(!output.status.success(), "{name}: {output:?}");
            let diagnostic = String::from_utf8_lossy(&output.stderr);
            assert!(diagnostic.contains("SyntaxError"), "{diagnostic}");
            assert!(diagnostic.contains(error), "{diagnostic}");
            assert!(diagnostic.contains("line "), "{diagnostic}");
        } else {
            assert!(output.status.success(), "{name}: {output:?}");
        }
    }

    let entry = directory.path().join("entry.mjs");
    fs::write(&entry, "import './switch.mjs';").unwrap();
    let output = shipment().arg("check").arg(&entry).output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("switch.mjs"), "{diagnostic}");
    assert!(
        diagnostic.contains("inside a switch clause"),
        "{diagnostic}"
    );
}

#[test]
fn checks_trailing_commas_after_object_rest_targets() {
    let directory = tempfile::tempdir().unwrap();
    for (source, invalid) in [
        ("var target; ({ ...target, } = {});", true),
        (
            "const x = '😀';\r\nvar target; ({ ...target /* comment */\u{2028}, } = {});",
            true,
        ),
        ("const x = {}; ({ ...x['target'], } = {});", true),
        ("const x = {}; ({ ...x['target'] /* , */ } = {});", false),
        ("const x = {...{},};", false),
        ("var [...target] = [];", false),
    ] {
        let path = directory.path().join("case.js");
        fs::write(&path, source).unwrap();
        let output = shipment().arg("check").arg(&path).output().unwrap();
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), !invalid, "{source}: {diagnostic}");
        if invalid {
            assert!(
                diagnostic.contains("rest property cannot have a trailing comma"),
                "{source}: {diagnostic}"
            );
        }
    }
}

#[test]
fn emitted_project_is_documented_and_preserves_existing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("generated");
    let emit = || {
        shipment()
            .args(["emit-rust", "--embedded", "examples/hello.js", "-o"])
            .arg(&output)
            .output()
            .unwrap()
    };
    assert!(emit().status.success());
    for file in [
        "README.md",
        "Cargo.toml",
        "Cargo.lock",
        "src/program.js",
        "src/source-name.txt",
    ] {
        assert!(output.join(file).is_file(), "{file}");
    }
    assert!(!emit().status.success());
    assert_eq!(
        fs::read(output.join("Cargo.lock")).unwrap(),
        fs::read("Cargo.lock").unwrap()
    );
}

#[test]
fn reports_missing_imports_and_emits_without_running_module_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.mjs");
    let output = dir.path().join("app");
    fs::write(&entry, "import './dependency.mjs';").unwrap();

    let build = || {
        shipment()
            .args(["build", "--embedded"])
            .arg(&entry)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap()
    };
    let missing = build();
    assert!(!missing.status.success());
    let diagnostic = String::from_utf8_lossy(&missing.stderr);
    assert!(
        diagnostic.contains("Boa module loading error"),
        "{diagnostic}"
    );
    assert!(diagnostic.contains("dependency.mjs"), "{diagnostic}");

    fs::write(
        dir.path().join("dependency.mjs"),
        "throw new Error('must not execute');",
    )
    .unwrap();
    let emit = shipment()
        .args(["emit-rust", "--embedded"])
        .arg(&entry)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(emit.status.success(), "{emit:?}");
    assert!(
        fs::read_to_string(output.join("src/modules.rs"))
            .unwrap()
            .contains("dependency.mjs")
    );
}

#[test]
fn preflight_checks_the_selected_native_path_without_cargo() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("entry.mjs"), "import './dependency.mjs';").unwrap();
    fs::write(dir.path().join("dependency.mjs"), "console.log(eval('42'));").unwrap();
    let check = |flags: &[&str]| {
        shipment()
            .current_dir(dir.path())
            .env("CARGO", dir.path().join("missing-cargo"))
            .args(["check", "entry.mjs"])
            .args(flags)
            .output()
            .unwrap()
    };
    assert!(check(&[]).status.success());
    let direct = check(&["--aot-only"]);
    let diagnostic = String::from_utf8_lossy(&direct.stderr);
    assert!(!direct.status.success(), "{direct:?}");
    assert!(diagnostic.contains("dependency.mjs"), "{diagnostic}");
    assert!(diagnostic.contains("runtime-created JavaScript source"), "{diagnostic}");
    assert!(diagnostic.contains("FerricVM"), "{diagnostic}");
    let hybrid = check(&["--vm"]);
    assert!(hybrid.status.success(), "{hybrid:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn explains_why_es_module_specialization_toggle_has_no_effect() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("entry.mjs"), "export const answer = 42;").unwrap();
    let output = shipment()
        .current_dir(dir.path())
        .args(["emit-rust", "entry.mjs", "--no-type-specialization", "-o", "generated"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("ES modules already use general native lowering"), "{diagnostic}");

    fs::write(dir.path().join("entry.js"), "console.log(42);").unwrap();
    let output = shipment()
        .current_dir(dir.path())
        .args(["emit-rust", "entry.js", "--no-type-specialization", "-o", "script"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}
