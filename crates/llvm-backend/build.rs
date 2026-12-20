//! Discovers the host LLVM + LLD installation via `llvm-config` and compiles
//! the thin C++ bridge (`cpp/backend.cpp`) into a static archive linked into
//! `ferrits`, enabling in-process IR building, NewPM optimization, object /
//! bitcode emission, and ELF/Mach-O/Wasm linking without spawning `clang`.
//!
//! `ferrits` has a single compiler backend: LLVM + LLD. Set
//! `FERRITS_LLVM_CONFIG` to point to a specific `llvm-config`, and set
//! `FERRITS_LLVM_STATIC=1` to statically link `libLLVM*.a` and `liblld*.a`
//! into a portable self-contained `ferrits` binary (used by release builds).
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
    if let Ok(v) = std::env::var("FERRITS_LLVM_CONFIG")
        && !v.is_empty()
    {
        return Some(v);
    }
    let candidates = [
        "llvm-config",
        "llvm-config-23",
        "llvm-config-22",
        "llvm-config-21",
        "llvm-config-20",
        "llvm-config-19",
        "llvm-config-18",
        "/opt/homebrew/opt/llvm@20/bin/llvm-config",
        "/usr/local/opt/llvm@20/bin/llvm-config",
        "/opt/homebrew/opt/llvm/bin/llvm-config",
        "/usr/local/opt/llvm/bin/llvm-config",
    ];
    for cand in candidates {
        if llvm_config(cand, &["--version"]).is_some() {
            return Some(cand.to_string());
        }
    }
    None
}

fn find_lld_dirs(llvm_includedir: &Path, llvm_libdir: &Path) -> (PathBuf, PathBuf) {
    let mut inc = llvm_includedir.to_path_buf();
    let mut lib = llvm_libdir.to_path_buf();
    if let Ok(v) = std::env::var("FERRITS_LLD_INCLUDEDIR")
        && !v.is_empty()
    {
        inc = PathBuf::from(v);
    }
    if let Ok(v) = std::env::var("FERRITS_LLD_LIBDIR")
        && !v.is_empty()
    {
        lib = PathBuf::from(v);
    }
    // Homebrew installs `lld@20` / `lld` in its own prefix beside `llvm@20`.
    if !inc.join("lld/Common/Driver.h").is_file() {
        for prefix in [
            "/opt/homebrew/opt/lld@20",
            "/usr/local/opt/lld@20",
            "/opt/homebrew/opt/lld",
            "/usr/local/opt/lld",
        ] {
            let p = Path::new(prefix);
            if p.join("include/lld/Common/Driver.h").is_file() {
                inc = p.join("include");
                lib = p.join("lib");
                break;
            }
        }
    }
    (inc, lib)
}

fn lib_exists(libdir: &Path, name: &str, prefer_static: bool) -> Option<&'static str> {
    let has_a = libdir.join(format!("lib{name}.a")).exists();
    let has_shared = libdir.join(format!("lib{name}.so")).exists()
        || libdir.join(format!("lib{name}.dylib")).exists();
    if prefer_static {
        if has_a {
            return Some("static");
        }
        if has_shared {
            return Some("dylib");
        }
    } else {
        if has_shared {
            return Some("dylib");
        }
        if has_a {
            return Some("static");
        }
    }
    None
}

fn find_static_lib(name: &str, search_dirs: &[PathBuf]) -> Option<PathBuf> {
    let fname = format!("lib{name}.a");
    for dir in search_dirs {
        let p = dir.join(&fname);
        if p.is_file() {
            return Some(dir.clone());
        }
    }
    None
}

fn macos_sdk_usr_lib() -> Option<PathBuf> {
    if let Ok(sdk) = std::env::var("SDKROOT")
        && !sdk.is_empty()
    {
        let p = PathBuf::from(sdk).join("usr/lib");
        if p.is_dir() {
            return Some(p);
        }
    }
    let out = Command::new("xcrun")
        .args(["--show-sdk-path"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sdk = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let p = PathBuf::from(sdk).join("usr/lib");
    p.is_dir().then_some(p)
}

fn emit_link_flags(raw: &str, force_static_llvm: bool, static_search_dirs: &[PathBuf]) {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        if tok == "-framework"
            && let Some(fw) = tokens.get(i + 1)
        {
            println!("cargo:rustc-link-lib=framework={fw}");
            i += 2;
            continue;
        }
        if let Some(dir) = tok.strip_prefix("-L") {
            if !dir.is_empty() {
                println!("cargo:rustc-link-search=native={dir}");
            }
        } else if let Some(name) = tok.strip_prefix("-l") {
            if name.is_empty() {
                i += 1;
                continue;
            }
            if force_static_llvm && (name.starts_with("LLVM") || name.starts_with("Polly")) {
                println!("cargo:rustc-link-lib=static={name}");
            } else if name == "zstd" && !static_search_dirs.is_empty()
                && let Some(dir) = find_static_lib("zstd", static_search_dirs)
            {
                println!("cargo:rustc-link-search=native={}", dir.display());
                println!("cargo:rustc-link-lib=static=zstd");
            } else if let Some(bare) = name.strip_prefix(':') {
                let stem = bare
                    .strip_prefix("lib")
                    .and_then(|s| s.strip_suffix(".a"))
                    .unwrap_or(bare);
                println!("cargo:rustc-link-lib=static={stem}");
            } else {
                println!("cargo:rustc-link-lib={name}");
            }
        } else if (tok.ends_with(".a") || tok.ends_with(".dylib") || tok.ends_with(".so"))
            && Path::new(tok).is_file()
        {
            let p = Path::new(tok);
            let is_a = tok.ends_with(".a");
            if let Some(parent) = p.parent() {
                println!("cargo:rustc-link-search=native={}", parent.display());
            }
            if let Some(fname) = p.file_name().and_then(|f| f.to_str()) {
                let stem = fname
                    .strip_prefix("lib")
                    .and_then(|s| {
                        s.strip_suffix(".a")
                            .or_else(|| s.strip_suffix(".dylib"))
                            .or_else(|| s.strip_suffix(".so"))
                    });
                if let Some(stem) = stem {
                    if is_a {
                        println!("cargo:rustc-link-lib=static={stem}");
                    } else if stem == "zstd" && !static_search_dirs.is_empty()
                        && let Some(dir) = find_static_lib("zstd", static_search_dirs)
                    {
                        println!("cargo:rustc-link-search=native={}", dir.display());
                        println!("cargo:rustc-link-lib=static=zstd");
                    } else {
                        println!("cargo:rustc-link-lib=dylib={stem}");
                    }
                }
            }
        }
        i += 1;
    }
}

fn main() {
    println!("cargo:rerun-if-changed=cpp/backend.cpp");
    println!("cargo:rerun-if-env-changed=FERRITS_LLVM_CONFIG");
    println!("cargo:rerun-if-env-changed=FERRITS_LLD_INCLUDEDIR");
    println!("cargo:rerun-if-env-changed=FERRITS_LLD_LIBDIR");
    println!("cargo:rerun-if-env-changed=FERRITS_LLVM_STATIC");
    println!("cargo:rerun-if-env-changed=FERRITS_CXX");
    println!("cargo:rustc-check-cfg=cfg(ferrits_has_llvm)");
    println!("cargo:rustc-check-cfg=cfg(ferrits_has_lld)");
    println!("cargo:rustc-check-cfg=cfg(ferrits_has_lld_wasm)");
    println!("cargo:rustc-check-cfg=cfg(ferrits_has_lld_macho)");

    let cfg = find_llvm_config().unwrap_or_else(|| {
        panic!(
            "llvm-config not found. ferrits requires LLVM + LLD development libraries \
             (set FERRITS_LLVM_CONFIG or install llvm-dev + liblld-dev / brew install llvm@20 lld@20)."
        );
    });
    let version = llvm_config(&cfg, &["--version"])
        .unwrap_or_else(|| panic!("failed to run `{cfg} --version`"));
    let libdir = PathBuf::from(llvm_config(&cfg, &["--libdir"]).expect("llvm-config --libdir"));
    let includedir =
        PathBuf::from(llvm_config(&cfg, &["--includedir"]).expect("llvm-config --includedir"));
    let cxxflags = llvm_config(&cfg, &["--cxxflags"]).expect("llvm-config --cxxflags");
    let prefer_static = std::env::var_os("FERRITS_LLVM_STATIC").is_some();

    let (lld_inc, lld_lib) = find_lld_dirs(&includedir, &libdir);
    let has_lld_hdr = lld_inc.join("lld/Common/Driver.h").is_file();
    let lld_common = has_lld_hdr
        .then(|| lib_exists(&lld_lib, "lldCommon", prefer_static))
        .flatten();
    let lld_elf = lld_common
        .and_then(|_| lib_exists(&lld_lib, "lldELF", prefer_static));
    let lld_wasm = lld_common
        .and_then(|_| lib_exists(&lld_lib, "lldWasm", prefer_static));
    let lld_macho = lld_common
        .and_then(|_| lib_exists(&lld_lib, "lldMachO", prefer_static));

    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let obj = out.join("backend.o");
    let lib = out.join("libferrits_backend.a");

    let cxx = std::env::var("FERRITS_CXX")
        .or_else(|_| std::env::var("CXX"))
        .unwrap_or_else(|_| "clang++".to_string());

    let mut cmd = Command::new(&cxx);
    cmd.args(["-O2", "-fPIC", "-c"]);
    for flag in cxxflags.split_whitespace() {
        cmd.arg(flag);
    }
    if lld_inc != includedir {
        cmd.arg(format!("-I{}", lld_inc.display()));
    }
    if lld_elf.is_some() {
        cmd.arg("-DFERRITS_HAS_LLD=1");
    }
    if lld_wasm.is_some() {
        cmd.arg("-DFERRITS_HAS_LLD_WASM=1");
    }
    if lld_macho.is_some() {
        cmd.arg("-DFERRITS_HAS_LLD_MACHO=1");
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
    assert!(status.success(), "{ar} failed creating libferrits_backend.a");

    println!("cargo:rustc-cfg=ferrits_has_llvm");
    println!("cargo:has_llvm=1");
    println!("cargo:rustc-env=FERRITS_LLVM_VERSION={version}");
    println!("cargo:rustc-link-search=native={}", out.display());
    // On macOS static release builds, prefer the macOS SDK's `/usr/lib` ahead of
    // Homebrew/Conda prefixes so system dylibs (`-lz`, `-lxml2`, `-lncurses`)
    // bind to Apple's OS libraries rather than `@rpath`/Homebrew dylibs.
    if cfg!(target_os = "macos") && prefer_static
        && let Some(sdk_lib) = macos_sdk_usr_lib()
    {
        println!("cargo:rustc-link-search=native={}", sdk_lib.display());
    }
    println!("cargo:rustc-link-search=native={}", libdir.display());
    if lld_lib != libdir {
        println!("cargo:rustc-link-search=native={}", lld_lib.display());
    }
    println!("cargo:rustc-link-lib=static=ferrits_backend");

    if let Some(common_kind) = lld_common {
        if let Some(kind) = lld_elf {
            println!("cargo:rustc-cfg=ferrits_has_lld");
            println!("cargo:rustc-link-lib={kind}=lldELF");
        }
        if let Some(kind) = lld_wasm {
            println!("cargo:rustc-cfg=ferrits_has_lld_wasm");
            println!("cargo:rustc-link-lib={kind}=lldWasm");
        }
        if let Some(kind) = lld_macho {
            println!("cargo:rustc-cfg=ferrits_has_lld_macho");
            println!("cargo:rustc-link-lib={kind}=lldMachO");
        }
        println!("cargo:rustc-link-lib={common_kind}=lldCommon");
    }

    if prefer_static {
        let static_libs = llvm_config(&cfg, &["--link-static", "--libs", "all"])
            .unwrap_or_else(|| {
                panic!("FERRITS_LLVM_STATIC=1 set, but `{cfg} --link-static --libs all` failed")
            });
        let sys_libs = llvm_config(&cfg, &["--link-static", "--system-libs"]).unwrap_or_default();
        let mut static_search_dirs = vec![libdir.clone(), lld_lib.clone()];
        for extra in [
            "/opt/homebrew/opt/zstd/lib",
            "/opt/homebrew/lib",
            "/usr/local/opt/zstd/lib",
            "/usr/local/lib",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu",
        ] {
            let p = PathBuf::from(extra);
            if p.is_dir() {
                static_search_dirs.push(p);
            }
        }
        for tok in sys_libs.split_whitespace() {
            if let Some(dir) = tok.strip_prefix("-L")
                && !dir.is_empty()
            {
                static_search_dirs.push(PathBuf::from(dir));
            }
        }
        emit_link_flags(&static_libs, true, &static_search_dirs);
        emit_link_flags(&sys_libs, false, &static_search_dirs);
    } else if let Some(libs) = llvm_config(&cfg, &["--link-shared", "--libs"]) {
        for tok in libs.split_whitespace() {
            if let Some(name) = tok.strip_prefix("-l") {
                println!("cargo:rustc-link-lib=dylib={name}");
            }
        }
        // Distros like Ubuntu ship `libLLVM.so` dynamically but `liblld*.a`
        // statically; static `liblldELF.a` calls zlib/zstd directly for
        // compressed debug sections.
        if lld_common == Some("static") {
            println!("cargo:rustc-link-lib=z");
            println!("cargo:rustc-link-lib=zstd");
        }
    } else {
        println!("cargo:rustc-link-lib=dylib=LLVM");
        if lld_common == Some("static") {
            println!("cargo:rustc-link-lib=z");
            println!("cargo:rustc-link-lib=zstd");
        }
    }

    if cfg!(target_os = "macos") {
        println!("cargo:rustc-link-lib=dylib=c++");
    } else {
        println!("cargo:rustc-link-lib=dylib=stdc++");
    }
}
