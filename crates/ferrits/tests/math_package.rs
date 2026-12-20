use std::path::Path;
use std::process::Command;

#[test]
fn embedded_graphics_share_installed_math_types() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let project = std::env::temp_dir().join(format!("ferrits-math-package-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    let raylib_dest = project.join("node_modules/@ferrits/raylib");
    std::fs::create_dir_all(raylib_dest.join("raw")).unwrap();
    let raylib_src = std::fs::canonicalize(root.join("packages/raylib")).unwrap();
    for entry in std::fs::read_dir(&raylib_src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let path = entry.path();
        if path.is_file() {
            std::fs::copy(&path, raylib_dest.join(&name)).unwrap();
        }
    }
    for entry in std::fs::read_dir(raylib_src.join("raw")).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() {
            std::fs::copy(entry.path(), raylib_dest.join("raw").join(entry.file_name())).unwrap();
        }
    }
    #[cfg(unix)]
    for dir in ["c", "vendor", "browser"] {
        std::os::unix::fs::symlink(raylib_src.join(dir), raylib_dest.join(dir)).unwrap();
    }
    let fixture = project.join("main.ts");
    std::fs::write(&fixture, r#"
import { draw } from "@ferrits/raylib";
import { Vector2 } from "@ferrits/math/linear";
import { Color } from "@ferrits/math/colors";
draw.circle(new Vector2(1, 2), 3, new Color(4, 5, 6, 255));
"#).unwrap();
    let check = || {
        let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
            .arg("check").arg(&fixture).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    check();
    let installed = project.join("node_modules/@ferrits/math");
    std::fs::create_dir_all(&installed).unwrap();
    for entry in std::fs::read_dir(root.join("lib/@ferrits/math")).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_dir() {
            std::fs::copy(entry.path(), installed.join(entry.file_name())).unwrap();
        }
    }
    check();
}
