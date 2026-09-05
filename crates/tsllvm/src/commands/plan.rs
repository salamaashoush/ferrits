//! `tsllvm runtime-plan`.

use crate::fail;
use crate::runtime::objects::{base_cflags, C_FEATURE_MACROS, NODE_COMPAT};
use crate::runtime::pack::{runtime_dir, vendor_include};
use crate::runtime::units::{runtime_units, Unit, ICU_DATA_UNIT};
use crate::toolchain::Toolchain;

/// The units and flags `runtime_objects` would
/// compile, printed rather than compiled.
pub fn run(args: &[String]) -> ! {
    let mut opt = "-O2".to_string();
    let mut defines: Vec<String> = Vec::new();
    for a in args {
        if a.starts_with("-O") {
            opt = a.clone();
        } else if a.starts_with("-D") {
            defines.push(a.clone());
        } else {
            fail(&format!("runtime-plan: unknown argument {a}"));
        }
    }
    let tc = Toolchain::select(None);
    let mut cflags = base_cflags(&opt);
    cflags.extend(defines);
    let units = runtime_units(&cflags, &opt, false, &[], false, &tc);
    let dir = runtime_dir();
    let kind_of = |u: &Unit| -> &'static str {
        let name = u.src.strip_prefix(&dir).unwrap_or(&u.src).to_string_lossy().into_owned();
        if name.starts_with("vendor/boringssl/") {
            if name.ends_with(".S") { "boringssl-asm" } else { "boringssl" }
        } else if name.starts_with("vendor/icu/") {
            "icu"
        } else if u.cxx {
            "cxx"
        } else if u.vendored {
            "vendor"
        } else {
            "runtime"
        }
    };
    let list: Vec<serde_json::Value> = units
        .iter()
        .map(|u| {
            serde_json::json!({
                "src": u.src.display().to_string(),
                "name": u.src.strip_prefix(&dir).unwrap_or(&u.src).display().to_string(),
                "obj": u.obj,
                "flags": u.flags,
                "cxx": u.cxx,
                "vendored": u.vendored,
                "kind": kind_of(u),
            })
        })
        .collect();
    let doc = serde_json::json!({
        "runtime_dir": dir.display().to_string(),
        "include": vendor_include(),
        "cc": tc.cc,
        "cxx": tc.cxx,
        "features": C_FEATURE_MACROS,
        "version": env!("CARGO_PKG_VERSION"),
        "node_version": NODE_COMPAT,
        "icu_data": ICU_DATA_UNIT,
        "units": list,
    });
    println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    std::process::exit(0)
}
