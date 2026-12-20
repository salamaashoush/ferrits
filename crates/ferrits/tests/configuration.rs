use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Project(PathBuf);

impl Project {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "ferrits-configuration-{}-{}",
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
        Command::new(env!("CARGO_BIN_EXE_ferrits"))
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
import { target as output, feature as enabled } from "ferrits:build";
import * as build from "ferrits:build";
console.log(output.arch === Ferrits.build.target.arch);
console.log(output.environment === Ferrits.build.target.environment);
console.log(output.pointerWidth === Ferrits.build.target.pointerWidth);
console.log(enabled("physics"), build.feature("physics"), Ferrits.build.feature("physics"));
"#,
    );
    p.write(
        "ferrits.toml",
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
import { target } from "ferrits:build";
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
import { target } from "ferrits:build";
function local(Ferrits: {build:{target:{environment:string}}}, process: {platform:string}, target: {environment:string}) {
  if (Ferrits.build.target.environment === "browser") console.log("global shadow");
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
    for query in ["feature", "Ferrits.build.feature"] {
        let p = Project::new(&format!(
            "import {{ feature }} from \"ferrits:build\";\nif ({query}(\"typo\")) console.log(1);\n"
        ));
        refused(p.run(&["check"]), "undeclared feature `typo`");
        p.write("main.ts", &format!("import {{ feature }} from \"ferrits:build\";\nlet name = \"physics\"; console.log({query}(name));\n"));
        refused(p.run(&["check"]), "requires exactly one string literal");
    }
    let p = Project::new("console.log(1);");
    p.write("ferrits.toml", "[features]\nphysics = [\"typo\"]\n");
    refused(p.run(&["check"]), "enables undeclared feature `typo`");
}

#[test]
fn features_exclude_unavailable_modules() {
    let p = Project::new(
        r#"
if (Ferrits.build.feature("physics")) {
  const { missing } = await import("./missing.ts"); missing();
} else { console.log("disabled"); }
"#,
    );
    p.write("ferrits.toml", "[features]\nphysics = []\n");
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
        "import { test } from 'node:test'; test('configuration', () => console.log(Ferrits.build.feature('physics')));\n",
    );
    p.write(
        "ferrits.toml",
        "[features]\ndefault = [\"physics\"]\nphysics = []\n",
    );
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ferrits"))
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
import {{ target, feature }} from "ferrits:build";
console.log(typeof Ferrits, typeof Ferrits.build, typeof target, typeof feature);
console.log(globalThis.Ferrits.build.target.arch === target.arch);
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
    for target in ["Ferrits.build.target", "target"] {
        let p = Project::new(&format!(
            "import {{ target }} from 'ferrits:build'; {target}.arch = 'other';"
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
        "import { target } from 'ferrits:build'; console.log(target.arch, process.platform, process.arch, target.pointerWidth); if (target.environment === 'browser') console.log('inactive-browser-marker');",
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
if (globalThis["Ferrits"].build.target.environment !== "native") {
  await import("./unavailable.ts");
}
console.log("selected");
"#,
    );
    assert_eq!(success(p.run(&["run"])), "selected\n");
    p.write(
        "main.ts",
        "if (Ferrits.build['target.environment'] === 'native') console.log(1);",
    );
    assert!(!p.run(&["check"]).status.success());
}

impl Project {
    fn package(&self, name: &str, config: &str, source: &str) {
        self.write(
            &format!("node_modules/{name}/package.json"),
            &format!(r#"{{"name":"{name}","exports":"./main.ts"}}"#),
        );
        self.write(&format!("node_modules/{name}/ferrits.toml"), config);
        self.write(&format!("node_modules/{name}/main.ts"), source);
    }
}

#[test]
fn dependency_features_unify_before_source_selection() {
    let p = Project::new("import 'acme-left'; import 'acme-right';");
    p.write(
        "ferrits.toml",
        "[dependencies]\nacme-left = {}\nacme-right = {}\n",
    );
    p.package(
        "acme-left",
        "[dependencies]\nacme-shared = { features = ['left'], default-features = false }\n",
        "import 'acme-shared';",
    );
    p.package(
        "acme-right",
        "[dependencies]\nacme-shared = { features = ['right'] }\n",
        "import 'acme-shared';",
    );
    p.package("acme-shared", "[features]\ndefault = ['base']\nbase = []\nleft = []\nright = []\n", r#"
if (Ferrits.build.feature('left') && Ferrits.build.feature('right') && Ferrits.build.feature('base')) console.log('unified');
else { await import('./unavailable.ts'); }
"#);
    assert_eq!(
        success(p.run(&["run", "-O0", "--no-default-features"])),
        "unified\n"
    );
    let report: serde_json::Value = serde_json::from_str(&success(p.run(&["config"]))).unwrap();
    let shared: Vec<_> = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["path"].as_str().unwrap().ends_with("acme-shared"))
        .collect();
    assert_eq!(shared.len(), 1);
    assert_eq!(
        shared[0]["features"],
        serde_json::json!(["base", "default", "left", "right"])
    );
}

#[test]
fn optional_dependencies_and_weak_forwarding() {
    let p = Project::new(
        "if (Ferrits.build.feature('renderer')) { await import('acme-renderer'); } else console.log('off');",
    );
    p.write("ferrits.toml", "[features]\nrenderer = ['dep:acme-renderer']\nquality = ['acme-renderer?/high']\n[dependencies]\nacme-renderer = { optional = true, default-features = false }\n");
    assert_eq!(success(p.run(&["run", "--features=quality"])), "off\n");
    p.package(
        "acme-renderer",
        "[features]\ndefault = ['base']\nbase = []\nhigh = []\n",
        "console.log(Ferrits.build.feature('high'), Ferrits.build.feature('base'));",
    );
    assert_eq!(
        success(p.run(&["run", "--features=quality,renderer"])),
        "true false\n"
    );
    assert_eq!(
        success(p.run(&["run", "--all-features", "--no-default-features"])),
        "true false\n"
    );
    refused(
        p.run(&["check", "--features=acme-renderer"]),
        "undeclared feature `acme-renderer`",
    );
    p.write("main.ts", "import 'acme-renderer';");
    refused(p.run(&["check"]), "dependency `acme-renderer` is inactive");
    assert_eq!(
        success(p.run(&["run", "--features=acme-renderer/high"])),
        "true false\n"
    );
}

#[test]
fn package_features_are_scoped_and_versions_are_independent() {
    let p = Project::new("import 'acme-left'; import 'acme-right';");
    p.write(
        "ferrits.toml",
        "[features]\nroot = []\n[dependencies]\nacme-left = {}\nacme-right = {}\n",
    );
    p.package(
        "acme-left",
        "[dependencies]\nacme-shared = { features = ['extra'] }\n",
        "import 'acme-shared';",
    );
    p.package(
        "acme-right",
        "[dependencies]\nacme-shared = {}\n",
        "import 'acme-shared';",
    );
    p.package(
        "acme-shared",
        "[features]\nextra = []\n",
        "console.log(Ferrits.build.feature('extra'));",
    );
    p.package(
        "acme-right/node_modules/acme-shared",
        "[features]\nextra = []\n",
        "console.log(Ferrits.build.feature('extra'));",
    );
    assert_eq!(success(p.run(&["run", "--features=root"])), "true\nfalse\n");
    p.write(
        "node_modules/acme-left/main.ts",
        "console.log(Ferrits.build.feature('root'));",
    );
    refused(
        p.run(&["check", "--features=root"]),
        "undeclared feature `root`",
    );
}

#[test]
fn target_dependencies_do_not_contribute_features_on_other_targets() {
    let p = Project::new(
        "if (Ferrits.build.target.environment === 'browser') { await import('acme-browser'); } else console.log('native');",
    );
    p.write(
        "ferrits.toml",
        "[dependencies]\nacme-browser = { environments = ['browser'], features = ['web'] }\n",
    );
    assert_eq!(success(p.run(&["run"])), "native\n");
    p.package(
        "acme-browser",
        "[features]\nweb = []\n",
        "if (!Ferrits.build.feature('web')) { await import('./missing.ts'); }",
    );
    success(p.run(&["check", "--target=wasm32-browser"]));
}

#[test]
fn cyclic_dependency_requests_and_scoped_cli_names() {
    let p = Project::new("import '@acme/left';");
    p.write("ferrits.toml", "[dependencies]\n'@acme/left' = {}\n");
    p.package(
        "@acme/left",
        "[features]\nextra = []\n[dependencies]\nacme-right = { features = ['extra'] }\n",
        "console.log(Ferrits.build.feature('extra'));",
    );
    p.package(
        "acme-right",
        "[features]\nextra = ['@acme/left/extra']\n[dependencies]\n'@acme/left' = {}\n",
        "export {};",
    );
    assert_eq!(
        success(p.run(&["run", "--features=@acme/left/extra"])),
        "true\n"
    );
    refused(
        p.run(&["check", "--features=@acme/left/typo"]),
        "undeclared feature `typo`",
    );
}

#[test]
fn cpu_queries_follow_effective_backend_options() {
    let feature = if std::env::consts::ARCH == "x86_64" {
        "avx2"
    } else {
        "aes"
    };
    let p = Project::new(&format!(
        "import {{ target }} from 'ferrits:build'; console.log(target.hasFeature('{feature}'), Ferrits.build.target.hasFeature('{feature}'));"
    ));
    assert_eq!(
        success(p.run(&["run", &format!("--target-features=+{feature}")])),
        "true true\n"
    );
    assert_eq!(
        success(p.run(&["run", &format!("--target-features=-{feature}")])),
        "false false\n"
    );
    p.write(
        "ferrits.toml",
        &format!("[build]\ntarget-features = ['+{feature}']\n"),
    );
    assert_eq!(
        success(p.run(&["run", &format!("--target-features=-{feature}")])),
        "false false\n"
    );
    let report: serde_json::Value = serde_json::from_str(&success(p.run(&["config"]))).unwrap();
    assert!(
        report["target"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == feature)
    );
    refused(
        p.run(&["check", "--target-features=+sashoush-unknown"]),
        "unknown or unsupported target feature",
    );
    refused(
        p.run(&["check", "--target-features=avx2"]),
        "requires a + or - prefix",
    );
    p.write(
        "main.ts",
        "if (Ferrits.build.target.hasFeature('sashoush-unknown')) console.log(1);",
    );
    refused(p.run(&["check"]), "unknown or unsupported target feature");
    p.write(
        "main.ts",
        "let name = 'avx2'; console.log(Ferrits.build.target.hasFeature(name));",
    );
    refused(p.run(&["check"]), "requires exactly one string literal");
}

#[test]
fn cpu_guards_exclude_imports_without_runtime_queries() {
    let feature = if std::env::consts::ARCH == "x86_64" {
        "avx2"
    } else {
        "aes"
    };
    let p = Project::new(&format!(
        "if (Ferrits.build.target.hasFeature('{feature}')) console.log('enabled'); else {{ await import('./unavailable.ts'); }}"
    ));
    let flag = format!("--target-features=+{feature}");
    let ir = success(p.run(&["build", "--emit=llvm-ir", "-O0", &flag]));
    assert!(!ir.contains("unavailable"));
    assert!(!ir.contains("hasFeature"));
    assert_eq!(success(p.run(&["run", "-O0", &flag])), "enabled\n");
}

#[test]
fn package_metadata_does_not_require_an_exported_root() {
    let p = Project::new("import 'acme-parts/part';");
    p.write(
        "ferrits.toml",
        "[dependencies]\nacme-parts = { features = ['extra'] }\n",
    );
    p.package(
        "acme-parts",
        "[features]\nextra = []\n",
        "console.log(Ferrits.build.feature('extra'));",
    );
    p.write(
        "node_modules/acme-parts/package.json",
        r#"{"name":"acme-parts","exports":{"./part":"./main.ts"}}"#,
    );
    assert_eq!(success(p.run(&["run"])), "true\n");
}

#[test]
fn dev_features_only_unify_for_the_tested_package() {
    let p = Project::new(
        "import { test } from 'node:test'; import { enabled } from 'acme-shared'; test('features', () => console.log(enabled));",
    );
    p.write("ferrits.toml", "[dependencies]\nacme-shared = {}\n[dev-dependencies]\nacme-shared = { features = ['testing'] }\n");
    p.package(
        "acme-shared",
        "[features]\ntesting = []\n[dev-dependencies]\nacme-uninstalled = {}\n",
        "export const enabled = Ferrits.build.feature('testing');",
    );
    assert!(success(p.run(&["test"])).contains("true"));
    let report: serde_json::Value = serde_json::from_str(&success(p.run(&["config"]))).unwrap();
    let shared = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"].as_str().unwrap().ends_with("acme-shared"))
        .unwrap();
    assert_eq!(shared["features"], serde_json::json!([]));
}

#[test]
#[cfg(target_arch = "x86_64")]
fn native_cpu_and_raw_backend_flags_use_the_same_query() {
    let p = Project::new("console.log(Ferrits.build.target.hasFeature('sse4.2'));");
    assert_eq!(success(p.run(&["run", "--target-cpu=x86-64"])), "false\n");
    assert_eq!(success(p.run(&["run", "--target-cpu=x86-64-v2"])), "true\n");
    assert_eq!(
        success(p.run(&["run", "--target-cpu=x86-64-v2", "--cflag=-mno-sse4.2"])),
        "false\n"
    );
    refused(
        p.run(&["check", "--target-cpu=sashoush-unknown"]),
        "target feature query failed",
    );
}

#[test]
fn scoped_optional_dependencies_have_implicit_features() {
    let p = Project::new(
        "if (Ferrits.build.feature('@acme/renderer')) { await import('@acme/renderer'); } else console.log('off');",
    );
    p.write(
        "ferrits.toml",
        "[dependencies]\n'@acme/renderer' = { optional = true }\n",
    );
    assert_eq!(success(p.run(&["run"])), "off\n");
    p.package(
        "@acme/renderer",
        "[features]\nextra = []\n",
        "console.log('on');",
    );
    assert_eq!(
        success(p.run(&["run", "--features=@acme/renderer"])),
        "on\n"
    );
}

#[test]
fn dependency_configuration_changes_invalidate_test_binaries() {
    let p = Project::new(
        "import { test } from 'node:test'; import { enabled } from 'acme-shared'; test('features', () => console.log(enabled));",
    );
    p.write("ferrits.toml", "[dependencies]\nacme-shared = {}\n");
    p.package(
        "acme-shared",
        "[features]\ndefault = ['extra']\nextra = []\n",
        "export const enabled = Ferrits.build.feature('extra');",
    );
    assert!(success(p.run(&["test"])).contains("true"));
    p.write(
        "node_modules/acme-shared/ferrits.toml",
        "[features]\ndefault = []\nextra = []\n",
    );
    assert!(success(p.run(&["test"])).contains("false"));
    p.write(
        "node_modules/acme-shared/ferrits.toml",
        "[features]\ndefault = ['extra']\nextra = []\n",
    );
    assert!(success(p.run(&["test"])).contains("true"));
}

#[test]
#[cfg(unix)]
fn package_aliases_unify_by_canonical_directory() {
    let p = Project::new("import 'acme-shared'; import 'acme-alias';");
    p.write("ferrits.toml", "[dependencies]\nacme-shared = { features = ['left'] }\nacme-alias = { features = ['right'] }\n");
    p.package(
        "acme-shared",
        "[features]\nleft = []\nright = []\n",
        "console.log(Ferrits.build.feature('left'), Ferrits.build.feature('right'));",
    );
    std::os::unix::fs::symlink("acme-shared", p.0.join("node_modules/acme-alias")).unwrap();
    assert_eq!(success(p.run(&["run"])), "true true\n");
}

#[test]
#[cfg(target_arch = "x86_64")]
fn cpu_probe_reads_its_own_function_attributes() {
    let p = Project::new("console.log(Ferrits.build.target.hasFeature('avx2'));");
    p.write("specialized.h", "__attribute__((target(\"avx2\"))) static inline __attribute__((used)) int specialized(void) { return 0; }\n");
    let flag = format!("--cflag=-include{}", p.0.join("specialized.h").display());
    let report: serde_json::Value =
        serde_json::from_str(&success(p.run(&["config", &flag]))).unwrap();
    assert!(
        !report["target"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "avx2")
    );
}
