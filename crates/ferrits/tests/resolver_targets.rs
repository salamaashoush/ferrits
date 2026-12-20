use std::path::Path;
use std::process::Command;

use oxc_resolver::ResolveError;

#[test]
fn recursive_package_targets_match_node() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/resolver-targets");
    let cases = [
        ("null", "blocked"),
        ("conditional-null", "blocked"),
        ("nested-null", "blocked"),
        ("unmatched", "fallback.js"),
        ("empty-array", "blocked"),
        ("array-null-file", "selected.js"),
        ("array-invalid-file", "selected.js"),
        ("array-invalid-null", "blocked"),
        ("array-null-invalid", "ERR_INVALID_PACKAGE_TARGET"),
        ("array-null-unmatched", "blocked"),
        ("array-unmatched", "fallback.js"),
        ("array-invalid-unmatched", "ERR_INVALID_PACKAGE_TARGET"),
        ("array-invalid-null-unmatched", "blocked"),
        ("array-null-invalid-unmatched", "ERR_INVALID_PACKAGE_TARGET"),
        ("invalid-bool", "ERR_INVALID_PACKAGE_TARGET"),
        ("invalid-number", "ERR_INVALID_PACKAGE_TARGET"),
        ("invalid-array-bool", "selected.js"),
        ("default-first", "fallback.js"),
        ("active-first", "selected.js"),
        ("pattern/fallback", "blocked"),
        ("selected/selected", "selected.js"),
    ];
    let resolver = ferrits::loader::resolver(false);
    for (prefix, blocked) in [
        ("resolver-targets/", "ERR_PACKAGE_PATH_NOT_EXPORTED"),
        ("#", "ERR_PACKAGE_IMPORT_NOT_DEFINED"),
    ] {
        let mut cases = cases.to_vec();
        if prefix == "#" {
            cases.extend([
                ("missing-bare", "ERR_MODULE_NOT_FOUND"),
                ("null-missing-bare", "ERR_MODULE_NOT_FOUND"),
                ("invalid-missing-bare", "ERR_MODULE_NOT_FOUND"),
                ("missing-bare-file", "ERR_MODULE_NOT_FOUND"),
            ]);
        }
        let specifiers: Vec<_> = cases.iter().map(|(name, _)| format!("{prefix}{name}")).collect();
        let output = Command::new("node").arg("--conditions=ferrits")
            .arg(root.join("oracle.js")).args(&specifiers).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stdout = String::from_utf8(output.stdout).unwrap();
        let oracle: Vec<_> = stdout.lines().collect();
        assert_eq!(oracle.len(), cases.len());
        for ((specifier, (_, expected)), node) in specifiers.iter().zip(cases).zip(oracle) {
            let expected = if expected == "blocked" { blocked } else { expected };
            assert_eq!(node, expected, "Node: {specifier}");
            let actual = match resolver.resolve_file(root.join("oracle.js"), specifier) {
                Ok(resolution) => resolution.path().file_name().unwrap().to_str().unwrap().to_string(),
                Err(ResolveError::PackagePathNotExported { .. }) => "ERR_PACKAGE_PATH_NOT_EXPORTED".into(),
                Err(ResolveError::PackageImportNotDefined(..)) => "ERR_PACKAGE_IMPORT_NOT_DEFINED".into(),
                Err(ResolveError::InvalidPackageTarget(..)) => "ERR_INVALID_PACKAGE_TARGET".into(),
                Err(ResolveError::NotFound(..)) => "ERR_MODULE_NOT_FOUND".into(),
                Err(error) => panic!("{specifier}: {error}"),
            };
            assert_eq!(actual, expected, "{specifier}");
        }
    }
}

#[test]
fn compiler_rejects_a_blocked_conditional_export() {
    let entry = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/resolver-targets/blocked.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .arg("check").arg(entry).output().unwrap();
    assert!(!output.status.success(), "the blocked fallback was compiled");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("not exported"), "{stderr}");
}
