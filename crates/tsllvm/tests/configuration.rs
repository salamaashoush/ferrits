use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Project(PathBuf);

impl Project {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "tsllvm-configuration-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let out = Self(root);
        out.write("main.ts", source);
        out
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tsllvm"))
            .args(args)
            .arg(self.0.join("main.ts"))
            .output()
            .unwrap()
    }
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn refused(output: Output, message: &str) {
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn aliases_values_and_feature_dependencies() {
    let p = Project::new(
        r#"
import { target as output, feature as enabled } from "tsllvm:build";
import * as build from "tsllvm:build";
console.log(output.arch === Tsllvm.build.target.arch);
console.log(output.environment === Tsllvm.build.target.environment);
console.log(output.pointerWidth === Tsllvm.build.target.pointerWidth);
console.log(enabled("physics"), build.feature("physics"), Tsllvm.build.feature("physics"));
"#,
    );
    p.write(
        "tsllvm.toml",
        "[features]\ndefault = [\"game\"]\ngame = [\"physics\"]\nphysics = [\"game\"]\n",
    );
    assert_eq!(
        success(p.run(&["run"])),
        "true\ntrue\ntrue\ntrue true true\n"
    );
    assert_eq!(
        success(p.run(&["run", "--no-default-features"])),
        "true\ntrue\ntrue\nfalse false false\n"
    );
    assert_eq!(
        success(p.run(&["run", "--no-default-features", "--features=physics,physics"])),
        "true\ntrue\ntrue\ntrue true true\n"
    );
}

#[test]
fn output_target_selects_imports_before_checking() {
    let p = Project::new(
        r#"
import { target } from "tsllvm:build";
if (target.environment === "browser" && target.arch === "wasm32" && target.pointerWidth === 32 && process.arch === "wasm32" && process.platform === "wasi") {
  const { value } = await import("./browser.ts"); console.log(value);
} else { const { missing } = await import("./missing.ts"); missing(); }
"#,
    );
    p.write("browser.ts", "export const value = 42;\n");
    success(p.run(&["check", "--target=wasm32-browser", "-O0"]));
    refused(p.run(&["check"]), "missing.ts");
    refused(p.run(&["check", "--target=wasm32-wasip1"]), "missing.ts");
}

#[test]
fn shadowed_names_and_short_circuit_effects() {
    let p = Project::new(
        r#"
import { target } from "tsllvm:build";
function local(Tsllvm: {build:{target:{environment:string}}}, process: {platform:string}, target: {environment:string}) {
  if (Tsllvm.build.target.environment === "browser") console.log("global shadow");
  if (process.platform === "other") console.log("process shadow");
  if (target.environment === "other") console.log("import shadow");
}
local({build:{target:{environment:"browser"}}}, {platform:"other"}, {environment:"other"});
function effect(): boolean { console.log("effect"); return true; }
if (effect() && false) console.log("unreachable");
if (effect() || true) console.log("after");
console.log(target.environment === "native");
"#,
    );
    assert_eq!(
        success(p.run(&["run", "-O0"])),
        "global shadow\nprocess shadow\nimport shadow\neffect\neffect\nafter\ntrue\n"
    );
}

#[test]
fn feature_diagnostics_match_for_both_spellings() {
    for query in ["feature", "Tsllvm.build.feature"] {
        let p = Project::new(&format!(
            "import {{ feature }} from \"tsllvm:build\";\nif ({query}(\"typo\")) console.log(1);\n"
        ));
        refused(p.run(&["check"]), "undeclared feature `typo`");
        p.write("main.ts", &format!("import {{ feature }} from \"tsllvm:build\";\nlet name = \"physics\"; console.log({query}(name));\n"));
        refused(p.run(&["check"]), "requires exactly one string literal");
    }
    let p = Project::new("console.log(1);");
    p.write("tsllvm.toml", "[features]\nphysics = [\"typo\"]\n");
    refused(p.run(&["check"]), "enables undeclared feature `typo`");
}

#[test]
fn features_exclude_unavailable_modules() {
    let p = Project::new(
        r#"
if (Tsllvm.build.feature("physics")) {
  const { missing } = await import("./missing.ts"); missing();
} else { console.log("disabled"); }
"#,
    );
    p.write("tsllvm.toml", "[features]\nphysics = []\n");
    assert_eq!(success(p.run(&["run"])), "disabled\n");
    refused(p.run(&["check", "--features=physics"]), "missing.ts");
}

#[test]
fn package_exports_use_the_output_environment() {
    let p = Project::new("import { value } from 'acme-renderer'; console.log(value);\n");
    p.write(
        "node_modules/acme-renderer/package.json",
        r#"{"name":"acme-renderer","exports":{"browser":"./browser.ts","node":"./native.ts"}}"#,
    );
    p.write(
        "node_modules/acme-renderer/native.ts",
        "export const value = 'native';\n",
    );
    p.write(
        "node_modules/acme-renderer/browser.ts",
        "import './browser-selected.ts'; export const value = 'browser';\n",
    );
    assert_eq!(success(p.run(&["run"])), "native\n");
    refused(
        p.run(&["check", "--target=wasm32-browser"]),
        "browser-selected.ts",
    );
    p.write(
        "node_modules/acme-renderer/browser-selected.ts",
        "export {};\n",
    );
    success(p.run(&["check", "--target=wasm32-browser"]));
}

#[test]
fn runtime_platform_agrees_with_configuration() {
    let p = Project::new(
        "import * as os from 'node:os'; console.log(process.platform === os.platform(), process.arch === os.arch());\n",
    );
    assert_eq!(success(p.run(&["run"])), "true true\n");
}

#[test]
fn test_runner_uses_project_features_and_separates_cached_binaries() {
    let p = Project::new(
        "import { test } from 'node:test'; test('configuration', () => console.log(Tsllvm.build.feature('physics')));\n",
    );
    p.write(
        "tsllvm.toml",
        "[features]\ndefault = [\"physics\"]\nphysics = []\n",
    );
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tsllvm"))
            .arg("test")
            .args(flags)
            .arg(p.0.join("main.ts"))
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
            .output()
            .unwrap()
    };
    assert!(success(run(&[])).contains("true"));
    let disabled = success(run(&["--no-default-features"]));
    assert!(disabled.contains("false"), "{disabled}");
    assert!(success(run(&[])).contains("true"));
}

#[test]
fn global_namespace_type_queries_and_declarations() {
    let declarations = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lib/types/build.d.ts");
    let p = Project::new(&format!(
        r#"
/// <reference path="{}" />
import {{ target, feature }} from "tsllvm:build";
console.log(typeof Tsllvm, typeof Tsllvm.build, typeof target, typeof feature);
console.log(globalThis.Tsllvm.build.target.arch === target.arch);
"#,
        declarations.display()
    ));
    assert_eq!(
        success(p.run(&["run"])),
        "object object object function\ntrue\n"
    );
}

#[test]
fn configuration_properties_are_read_only() {
    for target in ["Tsllvm.build.target", "target"] {
        let p = Project::new(&format!(
            "import {{ target }} from 'tsllvm:build'; {target}.arch = 'other';"
        ));
        let output = p.run(&["check"]);
        assert!(
            !output.status.success(),
            "configuration assignment was accepted"
        );
    }
}

#[test]
fn configuration_reads_emit_constants_at_o0() {
    let p = Project::new(
        "import { target } from 'tsllvm:build'; console.log(target.arch, process.platform, process.arch, target.pointerWidth); if (target.environment === 'browser') console.log('inactive-browser-marker');",
    );
    let ir = success(p.run(&["build", "--emit=llvm-ir", "-O0"]));
    assert!(!ir.contains("@ts_platform"));
    assert!(!ir.contains("@ts_os_arch"));
    assert!(!ir.contains("inactive-browser-marker"));
}

#[test]
fn optional_guards_and_computed_keys_preserve_binding_identity() {
    let p = Project::new(
        r#"
if (globalThis?.Bun || globalThis["Bun"] || !process?.versions?.node) {
  await import("./unavailable.ts");
}
if (globalThis["Tsllvm"].build.target.environment !== "native") {
  await import("./unavailable.ts");
}
console.log("selected");
"#,
    );
    assert_eq!(success(p.run(&["run"])), "selected\n");
    p.write(
        "main.ts",
        "if (Tsllvm.build['target.environment'] === 'native') console.log(1);",
    );
    assert!(!p.run(&["check"]).status.success());
}
