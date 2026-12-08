#[path = "../examples/browser_embed.rs"]
mod example;

#[test]
fn browser_style_host_runs_scripts_without_standalone_or_native_imports() {
    example::main().unwrap();
}
