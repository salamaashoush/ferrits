//! The runtime's C surface against the table the emitter declares from.
//!
//! Compiles the runtime and checks every helper it exports against the table
//! the emitter writes its `declare` lines from. A signature that disagrees is
//! IR that verifies and then miscompiles, so this is the one place both halves
//! are looked at together. `crates/gate/` runs it as the `abi` group.

use std::path::PathBuf;
use std::process::Command;

use crate::runtime::objects::{node_version_define, version_define, C_FEATURE_MACROS};
use crate::runtime::pack::{locate_runtime, locate_vendor_cxx, runtime_dir, vendor_include};
use crate::runtime::units::{RUNTIME_UNITS, SQLITE_DEFINES};
use crate::toolchain::clang;
use crate::{api, emit, fail, rt};

/// Ratchet ceiling on the number of C translation units in `RUNTIME_UNITS`.
///
/// New Node/Web/ECMA surfaces belong in TypeScript under `lib/` (`docs/design/runtime.md`),
/// not in `runtime/*.c`. Temporarily 130 while `sdk.c` and `sdk_async.c` land
/// ahead of extracting raylib's 9 `gfx*.c` units (which drops this to 121).
pub const MAX_RUNTIME_C_UNITS: usize = 130;

/// What the four checks agree on, for the report.
pub struct Agreed {
    pub helpers: usize,
    pub layouts: usize,
    pub records: usize,
    pub events: usize,
    pub members: usize,
}

/// Every disagreement between the runtime and the tables, or what they agree
/// on where there is none.
pub fn check() -> Result<Agreed, Vec<String>> {
    // One unit at a time, because `-o -` cannot hold more than one output. A
    // helper and the layout it takes need not live in the same file, so the
    // table is checked against the runtime's IR as a whole rather than per
    // unit, and the pieces are concatenated first.
    //
    // The C++ units this project wrote are in it too. `math.cpp` exports
    // `ts_math_*`, which the table declares like any other helper, and without
    // them here the check passed while the link failed: the whole point of it
    // is that the two halves cannot disagree.
    let mut ir = String::new();
    let cxx: Vec<PathBuf> = locate_vendor_cxx()
        .into_iter()
        .filter(|p| !p.components().any(|c| c.as_os_str() == "vendor"))
        .collect();
    let c_units = locate_runtime();
    let c_end = c_units.len();
    for (i, unit) in c_units.into_iter().chain(cxx).enumerate() {
        // The same standard and the same feature macros the build uses, and
        // for the C half the macros are not optional: without them glibc hides
        // `clock_gettime` and this cannot compile `poll.c` at all, so the
        // check that holds the ABI together never ran on Linux.
        let mut flags: Vec<&str> = vec!["-S", "-emit-llvm", "-O0", "-o", "-"];
        let define = version_define();
        let node_define = node_version_define();
        if i < c_end {
            flags.push("-std=c23");
            flags.extend(C_FEATURE_MACROS);
            flags.push(&define);
            flags.push(&node_define);
            // The same defines the build gives `sqlite.c`, because half of
            // them decide what `sqlite3.h` declares: without them this cannot
            // compile the file at all and the check that holds the two halves
            // of the ABI together never runs.
            if RUNTIME_UNITS[i] == "sqlite.c" {
                flags.extend(SQLITE_DEFINES);
            }
        } else {
            flags.push("-std=c++20");
        }
        // This machine's compiler, never a target's: what is being checked is
        // that the runtime's C surface and the table the emitter writes its
        // `declare` lines from describe the same ABI, and both are this
        // build's.
        let out = Command::new(clang())
            .args(&flags)
            .args(vendor_include())
            .arg(&unit)
            .output();
        match out {
            Ok(o) if o.status.success() => ir.push_str(&String::from_utf8_lossy(&o.stdout)),
            Ok(o) => fail(&format!(
                "could not compile {}:\n{}",
                unit.display(),
                String::from_utf8_lossy(&o.stderr)
            )),
            Err(e) => fail(&format!("could not run clang: {e}")),
        }
    }
    let mut problems = rt::check_abi(&ir);
    problems.extend(rt::check_layouts(&ir, emit::PRELUDE));
    // The other end of the same join: a member's lowering names a helper, and
    // nothing until now compared that name against the runtime's table.
    problems.extend(api::check_table());
    // And the record shapes, whose two halves are the compiler's layout rule
    // and a C struct. A field added on one side and not the other is silent
    // memory corruption rather than a build failure, which is why this
    // compares them rather than trusting either.
    problems.extend(api::record::check(&ir));
    // And every event's listener helper, which is the same join one rung up:
    // an event is a member whose signature the literal at the call decides.
    problems.extend(api::event::check());
    // Runtime hygiene: enforce the TypeScript-first C-unit ratchet, verify no
    // orphaned top-level `.c` files linger in `runtime/`, and verify every
    // `lib/` module registered in `api::libs` is packed.
    problems.extend(check_runtime_hygiene());
    // Public C/C++ SDK header hygiene: verify `<tsllvm.h>` compiles cleanly
    // standalone under C11, C23, and C++20 with zero internal header leakage.
    problems.extend(check_sdk_headers());
    if problems.is_empty() {
        return Ok(Agreed {
            helpers: rt::count(),
            layouts: rt::shared_layouts(),
            records: api::record::count(),
            events: api::event::count(),
            members: api::member_count(),
        });
    }
    Err(problems)
}

fn check_runtime_hygiene() -> Vec<String> {
    let mut problems = Vec::new();
    if RUNTIME_UNITS.len() > MAX_RUNTIME_C_UNITS {
        problems.push(format!(
            "RUNTIME_UNITS has {} C units (ratchet ceiling is {MAX_RUNTIME_C_UNITS}); \
             write new high-level Node/Web/ECMA surfaces in TypeScript under `lib/` \
             (see docs/design/runtime.md) rather than adding `runtime/*.c` units",
            RUNTIME_UNITS.len()
        ));
    }
    let dir = runtime_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let registered: std::collections::HashSet<&str> = RUNTIME_UNITS.iter().copied().collect();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("c") {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            // `sme.c` is the aarch64-only streaming-SVE helper compiled separately on ARM64.
            if name == "sme.c" {
                continue;
            }
            if !registered.contains(name) {
                problems.push(format!(
                    "orphaned C file `runtime/{name}` is packed but not listed in RUNTIME_UNITS; \
                     delete it if migrated to `lib/` or register it in `runtime/units.rs`"
                ));
            }
        }
    }
    for (spec, rel) in api::libs::NODE_SOURCES
        .iter()
        .chain(api::libs::NODE_OVERLAYS.iter())
        .chain(api::libs::GLOBAL_SOURCES.iter())
    {
        let full = dir.join(rel);
        if !full.is_file() {
            problems.push(format!(
                "library entry `{spec}` points to `{rel}`, which is missing from the packed `lib/` tree"
            ));
        }
    }
    problems
}

/// Verify that the public `<tsllvm.h>` C/C++ SDK header is self-contained and
/// warning-free under C11, C23, and C++20 using only the public include dir.
fn check_sdk_headers() -> Vec<String> {
    use std::io::Write;
    use std::process::Stdio;
    let inc = crate::runtime::pack::sdk_include_dir();
    if !inc.join("tsllvm.h").is_file() {
        return vec![format!(
            "public SDK header `tsllvm.h` is missing from {}",
            inc.display()
        )];
    }
    let mut problems = Vec::new();
    let probe = b"#include <tsllvm.h>\nint tsllvm_sdk_probe(void) { return (int)tsllvm_abi_version(); }\n";
    let modes: &[(&str, &str)] = &[("c", "c11"), ("c", "c23"), ("c++", "c++20")];
    for &(lang, std) in modes {
        let mut child = match Command::new(clang())
            .args([
                "-x", lang,
                &format!("-std={std}"),
                "-fsyntax-only",
                "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                "-I", &inc.display().to_string(),
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                problems.push(format!("could not run clang for SDK header check ({std}): {e}"));
                continue;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(probe);
        }
        match child.wait_with_output() {
            Ok(out) if out.status.success() => {}
            Ok(out) => problems.push(format!(
                "`<tsllvm.h>` failed standalone {std} compile check:\n{}",
                String::from_utf8_lossy(&out.stderr)
            )),
            Err(e) => problems.push(format!("SDK header check ({std}) failed: {e}")),
        }
    }
    problems
}
