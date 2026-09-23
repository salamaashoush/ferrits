use std::path::Path;
use std::process::Command;

#[test]
fn embedded_graphics_share_installed_math_types() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let project = std::env::temp_dir().join(format!("tsllvm-math-package-{}", std::process::id()));
    std::fs::create_dir(&project).unwrap();
    let fixture = project.join("main.ts");
    std::fs::write(&fixture, r#"
import { draw } from "tsllvm:raylib";
import { Vector2 } from "@tsllvm/math/linear";
import { Color } from "@tsllvm/math/colors";
draw.circle(new Vector2(1, 2), 3, new Color(4, 5, 6, 255));
"#).unwrap();
    let check = || {
        let output = Command::new(env!("CARGO_BIN_EXE_tsllvm"))
            .arg("check").arg(&fixture).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    check();
    let installed = project.join("node_modules/@tsllvm/math");
    std::fs::create_dir_all(&installed).unwrap();
    for entry in std::fs::read_dir(root.join("lib/@tsllvm/math")).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_dir() {
            std::fs::copy(entry.path(), installed.join(entry.file_name())).unwrap();
        }
    }
    check();
}
