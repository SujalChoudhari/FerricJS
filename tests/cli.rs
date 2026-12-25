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
        (
            "await_using_multiline.js",
            "async function f() {\n  var o = { async m() {} };\n  {\n    await using resource = o;\n  }\n}\n",
            None,
        ),
        ("await_using_module.mjs", "\nawait using resource = null;\n", None),
        (
            "await_using_non_async.js",
            "function f() {\n  await using resource = null;\n}\n",
            Some("await"),
        ),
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
fn emits_and_disposes_module_using_scope() {
    let directory = tempfile::tempdir().unwrap();
    let dep = directory.path().join("dep.mjs");
    let entry = directory.path().join("entry.mjs");
    let out = directory.path().join("out");
    fs::write(
        &dep,
        "using r = { [Symbol.dispose]() { console.log('dep'); } };\n",
    )
    .unwrap();
    fs::write(
        &entry,
        "import './dep.mjs';\nawait using m = { async [Symbol.asyncDispose]() { console.log('entry'); } };\n",
    )
    .unwrap();
    let output = shipment()
        .arg("emit-rust")
        .arg("--aot-only")
        .arg(&entry)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let main_rs = fs::read_to_string(out.join("src/main.rs")).unwrap();
    assert!(main_rs.contains("let mut _using_scope = runtime::extras::UsingScope::new();"));
    assert!(main_rs.contains("_using_scope.dispose()"));
    assert!(main_rs.contains("_using_scope.dispose_async().await"));
    assert!(main_rs.contains("runtime::extras::UsingScope::finish("));
}

#[test]
fn emits_ferric_cli_and_fs_in_strict_aot_without_boa_or_vm() {
    let directory = tempfile::tempdir().unwrap();
    let entry = directory.path().join("app.mjs");
    let out = directory.path().join("out");
    fs::write(
        &entry,
        "import { args, readStdin, writeStdout, writeStderr, exit } from 'ferric:cli';\n\
         import { readText, writeText } from 'ferric:fs';\n\
         const argv = args();\n\
         writeStdout(readStdin());\n\
         writeText(argv[0], readText(argv[0]));\n\
         writeStderr('ok');\n\
         exit(0);\n",
    )
    .unwrap();
    let output = shipment()
        .arg("emit-rust")
        .arg("--aot-only")
        .arg(&entry)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cargo_toml = fs::read_to_string(out.join("Cargo.toml")).unwrap();
    assert!(!cargo_toml.contains("boa_engine"), "{cargo_toml}");
    assert!(!cargo_toml.contains("boa_parser"), "{cargo_toml}");
    let main_rs = fs::read_to_string(out.join("src/main.rs")).unwrap();
    assert!(!main_rs.contains("mod ferric_vm"), "{main_rs}");
    assert!(main_rs.contains("runtime::host_modules::cli_args"), "{main_rs}");
    assert!(main_rs.contains("runtime::host_modules::fs_read_text"), "{main_rs}");
    assert!(main_rs.contains("runtime::host_modules::fs_write_text"), "{main_rs}");
}

#[test]
fn preflight_check_distinguishes_aot_vm_and_embedded_and_surfaces_specialization() {
    let directory = tempfile::tempdir().unwrap();
    let eval_js = directory.path().join("eval.js");
    fs::write(&eval_js, "console.log(eval('1 + 2'));\n").unwrap();

    // Default check validates syntax only.
    let ok_default = shipment().arg("check").arg(&eval_js).output().unwrap();
    assert!(ok_default.status.success());

    // Strict AOT preflight rejects eval with FerricVM advice.
    let fail_aot = shipment()
        .arg("check")
        .arg("--aot-only")
        .arg(&eval_js)
        .output()
        .unwrap();
    assert!(!fail_aot.status.success());
    let err_aot = String::from_utf8_lossy(&fail_aot.stderr);
    assert!(err_aot.contains("--vm"), "{err_aot}");

    // VM preflight accepts eval.
    let ok_vm = shipment()
        .arg("check")
        .arg("--vm")
        .arg(&eval_js)
        .output()
        .unwrap();
    assert!(ok_vm.status.success(), "{}", String::from_utf8_lossy(&ok_vm.stderr));
    assert!(String::from_utf8_lossy(&ok_vm.stdout).contains("FerricVM"));

    // Unsupported host/bare import in strict AOT advises --embedded / relative paths.
    let bare_mjs = directory.path().join("bare.mjs");
    fs::write(&bare_mjs, "import 'lodash';\n").unwrap();
    let fail_bare = shipment()
        .arg("check")
        .arg("--aot-only")
        .arg(&bare_mjs)
        .output()
        .unwrap();
    assert!(!fail_bare.status.success());
    let err_bare = String::from_utf8_lossy(&fail_bare.stderr);
    assert!(err_bare.contains("relative"), "{err_bare}");

    // ferric:csv is accepted in strict AOT preflight.
    let csv_mjs = directory.path().join("csv.mjs");
    fs::write(&csv_mjs, "import { parse } from 'ferric:csv';\nconsole.log(parse('a,b'));\n").unwrap();
    let ok_csv = shipment()
        .arg("check")
        .arg("--aot-only")
        .arg(&csv_mjs)
        .output()
        .unwrap();
    assert!(ok_csv.status.success(), "{}", String::from_utf8_lossy(&ok_csv.stderr));

    // --no-type-specialization on an ES module switches between specialized and general module lowering.
    let mod_mjs = directory.path().join("mod.mjs");
    let out_dir = directory.path().join("out");
    let out_dir_spec = directory.path().join("out_spec");
    fs::write(&mod_mjs, "export const x = 1 + 2;\nconsole.log(x);\n").unwrap();
    let emit_spec = shipment()
        .arg("emit-rust")
        .arg(&mod_mjs)
        .arg("-o")
        .arg(&out_dir_spec)
        .output()
        .unwrap();
    assert!(emit_spec.status.success(), "{}", String::from_utf8_lossy(&emit_spec.stderr));
    assert!(String::from_utf8_lossy(&emit_spec.stdout).contains("type-specialized (module lowering)"));

    let emit_mod = shipment()
        .arg("emit-rust")
        .arg("--no-type-specialization")
        .arg(&mod_mjs)
        .arg("-o")
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(emit_mod.status.success(), "{}", String::from_utf8_lossy(&emit_mod.stderr));
    assert!(String::from_utf8_lossy(&emit_mod.stdout).contains("general Value (module lowering)"));
}

#[test]
fn bundles_fixture_targets_for_computed_dynamic_imports() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = directory.path().join("mod_FIXTURE.mjs");
    let entry = directory.path().join("entry.js");
    let out = directory.path().join("out");
    fs::write(&fixture, "export const value = 42;\n").unwrap();
    fs::write(
        &entry,
        "const suffix = '_FIXTURE.mjs';\nasync function main() { return await import('./mod' + suffix); }\nmain();\n",
    )
    .unwrap();
    let output = shipment()
        .arg("emit-rust")
        .arg("--aot-only")
        .arg(&entry)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let main_rs = fs::read_to_string(out.join("src/main.rs")).unwrap();
    assert!(main_rs.contains("mod_FIXTURE.mjs"), "{main_rs}");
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
