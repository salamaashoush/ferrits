//! Discovers the host LLVM + LLD installation via `llvm-config` and compiles
//! the thin C++ bridge (`cpp/backend.cpp`) into a static archive linked into
//! `tsllvm`, enabling in-process IR parsing, NewPM optimization, object /
//! bitcode emission, and ELF linking without spawning `clang`.
use std::path::{Path, PathBuf};
use std::process::Command;

fn llvm_config(tool: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(tool).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn find_llvm_config() -> Option<String> {
    if let Ok(v) = std::env::var("TSLLVM_LLVM_CONFIG") {
        return Some(v);
    }
    for cand in ["llvm-config", "llvm-config-23", "llvm-config-22", "llvm-config-21", "llvm-config-20"] {
        if llvm_config(cand, &["--version"]).is_some() {
            return Some(cand.to_string());
        }
    }
    None
}

fn has_lld(includedir: &Path, libdir: &Path) -> (bool, bool, bool) {
    let header = includedir.join("lld/Common/Driver.h");
    if !header.is_file() {
        return (false, false, false);
    }
    let has_lib = |name: &str| {
        libdir.join(format!("lib{name}.so")).exists()
            || libdir.join(format!("lib{name}.a")).exists()
            || libdir.join(format!("lib{name}.dylib")).exists()
    };
    let has_common = has_lib("lldCommon");
    if !has_common {
        return (false, false, false);
    }
    (has_lib("lldELF"), has_lib("lldWasm"), has_lib("lldMachO"))
}

fn main() {
    println!("cargo:rerun-if-changed=cpp/backend.cpp");
    println!("cargo:rerun-if-env-changed=TSLLVM_LLVM_CONFIG");
    println!("cargo:rerun-if-env-changed=TSLLVM_CXX");
    println!("cargo:rerun-if-env-changed=TSLLVM_NO_LLVM_BACKEND");
    println!("cargo:rustc-check-cfg=cfg(tsllvm_has_llvm)");
    println!("cargo:rustc-check-cfg=cfg(tsllvm_has_lld)");
    println!("cargo:rustc-check-cfg=cfg(tsllvm_has_lld_wasm)");
    println!("cargo:rustc-check-cfg=cfg(tsllvm_has_lld_macho)");

    if std::env::var_os("TSLLVM_NO_LLVM_BACKEND").is_some() {
        println!("cargo:rustc-env=TSLLVM_LLVM_VERSION=none");
        return;
    }

    let Some(cfg) = find_llvm_config() else {
        println!("cargo:rustc-env=TSLLVM_LLVM_VERSION=none");
        return;
    };
    let Some(version) = llvm_config(&cfg, &["--version"]) else {
        println!("cargo:rustc-env=TSLLVM_LLVM_VERSION=none");
        return;
    };
    let libdir = PathBuf::from(llvm_config(&cfg, &["--libdir"]).expect("llvm-config --libdir"));
    let includedir = PathBuf::from(llvm_config(&cfg, &["--includedir"]).expect("llvm-config --includedir"));
    let cxxflags = llvm_config(&cfg, &["--cxxflags"]).expect("llvm-config --cxxflags");
    let shared_libs = llvm_config(&cfg, &["--link-shared", "--libs"]);

    let (lld_elf, lld_wasm, lld_macho) = has_lld(&includedir, &libdir);
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let obj = out.join("backend.o");
    let lib = out.join("libtsllvm_backend.a");

    let cxx = std::env::var("TSLLVM_CXX")
        .or_else(|_| std::env::var("CXX"))
        .unwrap_or_else(|_| "clang++".to_string());

    let mut cmd = Command::new(&cxx);
    cmd.args(["-O2", "-fPIC", "-c"]);
    for flag in cxxflags.split_whitespace() {
        cmd.arg(flag);
    }
    if lld_elf {
        cmd.arg("-DTSLLVM_HAS_LLD=1");
    }
    if lld_wasm {
        cmd.arg("-DTSLLVM_HAS_LLD_WASM=1");
    }
    if lld_macho {
        cmd.arg("-DTSLLVM_HAS_LLD_MACHO=1");
    }
    cmd.arg("cpp/backend.cpp").arg("-o").arg(&obj);
    let status = cmd.status().unwrap_or_else(|e| panic!("running {cxx}: {e}"));
    assert!(status.success(), "{cxx} failed compiling cpp/backend.cpp");

    let _ = std::fs::remove_file(&lib);
    let ar = std::env::var("AR").unwrap_or_else(|_| "ar".to_string());
    let status = Command::new(&ar)
        .args(["crs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("running {ar}: {e}"));
    assert!(status.success(), "{ar} failed creating libtsllvm_backend.a");

    println!("cargo:rustc-cfg=tsllvm_has_llvm");
    println!("cargo:has_llvm=1");
    println!("cargo:rustc-env=TSLLVM_LLVM_VERSION={version}");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", libdir.display());
    println!("cargo:rustc-link-lib=static=tsllvm_backend");

    if lld_elf || lld_wasm || lld_macho {
        if lld_elf {
            println!("cargo:rustc-cfg=tsllvm_has_lld");
            println!("cargo:rustc-link-lib=dylib=lldELF");
        }
        if lld_wasm {
            println!("cargo:rustc-cfg=tsllvm_has_lld_wasm");
            println!("cargo:rustc-link-lib=dylib=lldWasm");
        }
        if lld_macho {
            println!("cargo:rustc-cfg=tsllvm_has_lld_macho");
            println!("cargo:rustc-link-lib=dylib=lldMachO");
        }
        println!("cargo:rustc-link-lib=dylib=lldCommon");
    }

    if let Some(libs) = shared_libs {
        for tok in libs.split_whitespace() {
            if let Some(name) = tok.strip_prefix("-l") {
                println!("cargo:rustc-link-lib=dylib={name}");
            }
        }
    } else {
        println!("cargo:rustc-link-lib=dylib=LLVM");
    }

    if cfg!(target_os = "macos") {
        println!("cargo:rustc-link-lib=dylib=c++");
    } else {
        println!("cargo:rustc-link-lib=dylib=stdc++");
    }
}
