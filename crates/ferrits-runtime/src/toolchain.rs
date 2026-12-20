//! Which compiler drives a build, and what it is building for.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fail;
use crate::target::Wasm;

pub fn clang() -> String {
    std::env::var("FERRITS_CLANG").unwrap_or_else(|_| "clang".into())
}

pub fn cpu_flag(target: Option<&str>, arch: &str, cpu: &str) -> String {
    if target.is_some_and(|t| !crate::target::is_wasm(t)) {
        // Zig spells LLVM CPU names as identifiers and parses '-' as a feature switch.
        format!("-mcpu={}", cpu.replace('-', "_"))
    } else if arch == "x86_64" {
        format!("-march={cpu}")
    } else {
        format!("-mcpu={cpu}")
    }
}

/// Which compiler drives a build, and what it is building for.
///
/// Everything without `--target` is the machine's own clang building for the
/// machine, which is every build this project did before cross-compilation and
/// is what the gates measure. A target that is not this machine needs the
/// target's headers and its libc, and clang carries neither: `zig cc` carries
/// both, for every platform it knows, in one download. So the flag selects the
/// driver rather than the driver being a setting of its own.
///
/// `zig cc` is not the default and is not faster. Measured on the same module
/// at `-O1`, clang 22 assembles it in 249 ms and zig's clang 21 in 330. What
/// it is, is the only one of the two that can answer for another platform.
#[derive(Clone)]
pub struct Toolchain {
    /// The command and the arguments in front of whatever a compile writes:
    /// `["clang"]`, or `["zig", "cc"]` for a target.
    pub cc: Vec<String>,
    /// The same for a unit that is C++. `zig cc` carries no C++ standard
    /// library headers, so `ada.cpp` fails on `#include <memory>` under it and
    /// `zig c++` is what has them.
    pub cxx: Vec<String>,
    /// The archiver the runtime's objects go through. `ar` for every object
    /// this machine's linker reads; a WebAssembly archive needs the symbol
    /// index only `llvm-ar` can write for its members.
    pub ar: Vec<String>,
    /// The triple a build asked for, where it asked for one.
    pub target: Option<String>,
    /// A WebAssembly build under wasi-sdk, and which WASI it is for.
    pub wasm: Option<Wasm>,
}

/// The triple a WebAssembly build is for where nothing said which.
///
/// In the spelling wasi-sdk's clang takes. `wasm32-wasi` is the older name
/// of the same thing and is accepted; `target::Wasm::of` is every spelling.
pub const WASM_TRIPLE: &str = "wasm32-wasip1";

impl Toolchain {
    /// The driver for a target, or the host's clang where there is none.
    ///
    /// A triple this compiler has not built for is refused by name rather than
    /// attempted: what a wrong sysroot produces is a link error a page long,
    /// several layers below anything the person who asked for it wrote.
    pub fn select(target: Option<String>) -> Toolchain {
        let Some(t) = target else {
            let cc = vec![clang()];
            return Toolchain { cxx: cc.clone(), cc, ar: vec!["ar".into()], target: None, wasm: None };
        };
        if crate::target::is_wasm(&t) {
            return Toolchain::wasm(&t);
        }
        // Only what has been built and run. `NEXT-CLI.md` and `README.md`
        // carry what each of the others is missing; the messages here say it
        // where a person asking for one will read it.
        if !t.contains("-linux-gnu") && !t.contains("-linux-musl") {
            let why = if t.contains("macos") || t.contains("darwin") || t.contains("ios") {
                "the raylib units need the macOS SDK's frameworks, which no compiler bundles"
            } else if t.contains("windows") {
                "`statx`, `arc4random_buf` and the poller are POSIX, and there is no win32 arm behind them"
            } else {
                "this compiler builds `<arch>-linux-gnu` and `<arch>-linux-musl`, and nothing else yet"
            };
            fail(&format!("--target {t}: {why}"));
        }
        if which(&PathBuf::from("zig")).is_none() {
            fail(&format!(
                "--target {t} needs zig on the path: it carries the target's headers and libc, and clang carries neither"
            ));
        }
        Toolchain {
            cc: vec!["zig".into(), "cc".into()],
            cxx: vec!["zig".into(), "c++".into()],
            ar: vec!["ar".into()],
            target: Some(t),
            wasm: None,
        }
    }

    /// The toolchain for a WebAssembly build, which is wasi-sdk's clang and
    /// nothing else.
    ///
    /// Not zig, though zig knows the triple, for two reasons that are both
    /// about exceptions. A program here catches through the exception
    /// handling proposal in its standardised form, `try_table` and `exnref`,
    /// which is the only form wasmtime runs; the backend still writes the
    /// legacy form unless told otherwise, and the telling is an LLVM option
    /// that has to reach the link as well as the compile under LTO, which
    /// zig's linker does not take. And zig's clang 21 puts the exception tag
    /// in the debug string section when a unit both throws and catches, and
    /// then refuses its own object. wasi-sdk carries a libc with `setjmp`
    /// built over the same proposal, a libunwind that defines the tag once,
    /// and a libc++ built to throw; the four are what `json.c`, `ts_throw`
    /// and `ada` need between them.
    ///
    /// Found through `WASI_SDK_PATH`, which is the variable wasi-sdk's own
    /// documentation names, then the two places it is usually unpacked.
    pub fn wasm(t: &str) -> Toolchain {
        let wasm = wasm_of(t);
        let Some(sdk) = wasi_sdk() else {
            fail(&format!(
                "--target {t} needs wasi-sdk, which carries clang, wasm-ld, a libc for WebAssembly and \
                 the exception-handling half of it: unpack a release from \
                 https://github.com/WebAssembly/wasi-sdk/releases and point `WASI_SDK_PATH` at it"
            ));
        };
        let bin = |name: &str| sdk.join("bin").join(name).display().to_string();
        Toolchain {
            cc: vec![bin("clang")],
            cxx: vec![bin("clang++")],
            ar: vec![bin("llvm-ar")],
            target: Some(wasm.triple().to_string()),
            wasm: Some(wasm),
        }
    }

    /// Whether this is building for something other than the machine it runs
    /// on, which is the question the raylib units and the link flags ask.
    pub fn cross(&self) -> bool {
        self.target.is_some()
    }

    /// The instruction set a build is for, where nothing said otherwise, and
    /// the one rule about floating point that goes with every one.
    ///
    /// An x86-64 build is for `x86-64-v2`: SSE4.1, SSE4.2 and POPCNT, which is
    /// every x86 since 2009 and what bun's own binary is built for, its
    /// `-march=nehalem`. The first x86-64 has no `roundsd`, so `Math.trunc`
    /// and `Math.floor` there are calls into libm with every live double
    /// spilled around them: `benchmarks/micro/temporal.ts` ran 968M cycles
    /// at that baseline and 824M here, with no core row moved. Not `v3`,
    /// which the low-end Intel parts sold until 2021 cannot run, and whose
    /// AVX2 had LLVM vectorise an integer matrix multiply with an emulated
    /// 64-bit multiply, 11% slower; not `native`, which is not for other
    /// machines at all and, under the tuning clang 22 carries for this one,
    /// measured slower than `v2` besides. rustc's default is the first
    /// x86-64 and so is node's binary; their JITs then emit for the CPU they
    /// find, which an ahead-of-time build cannot. A program that wants more
    /// says so in `[build] cflags`, which comes after this and wins.
    ///
    /// `-ffp-contract=off` on every target, because with FMA available clang
    /// fuses `a * b + c` inside a statement by default, and the runtime's
    /// answers, fdlibm's among them, have to be node's to the last bit; V8
    /// builds its own copy under the same flag. An aarch64 build always has
    /// FMA, so this was already the difference between the two on one.
    pub fn arch_flags(&self, user: &[String]) -> Vec<String> {
        let mut out = vec!["-ffp-contract=off".to_string()];
        if let Some(w) = &self.wasm {
            out.extend(WASM_FEATURES.iter().map(|f| (*f).to_string()));
            // What the runtime's C reads to know a page is the host: the
            // loop returns to it instead of waiting, and the frame is the
            // browser's animation frame.
            if w.browser {
                out.push("-DTS_BROWSER=1".to_string());
            }
            return out;
        }
        let x86_64 = match &self.target {
            Some(t) => t.starts_with("x86_64"),
            None => cfg!(target_arch = "x86_64"),
        };
        let chosen = user.iter().any(|f| f.starts_with("-march=") || f.starts_with("-mcpu="));
        if x86_64 && !chosen {
            out.push(cpu_flag(self.target.as_deref(), "x86_64", "x86-64-v2"));
        }
        out
    }

    /// A command with the driver and the target already on it. `cxx` picks the
    /// C++ driver, which only matters under zig.
    pub fn command(&self, cxx: bool) -> Command {
        let argv = if cxx { &self.cxx } else { &self.cc };
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]);
        if let Some(t) = &self.target {
            c.arg("-target").arg(t);
        }
        c
    }

    /// The archiver, with its arguments in front.
    pub fn archiver(&self) -> Command {
        let mut c = Command::new(&self.ar[0]);
        c.args(&self.ar[1..]);
        c
    }

    /// Everything a cache key has to cover about the toolchain: which programs
    /// they are, where they are, and what they were asked to build for.
    ///
    /// The path and its stamp rather than the name alone, because a name
    /// resolved to a newer compiler is a build linking objects an older one
    /// produced, which is a miscompile rather than a stale timestamp.
    pub fn hash_into(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        for argv in [&self.cc, &self.cxx] {
            argv.hash(h);
            let p = which(&PathBuf::from(&argv[0])).unwrap_or_else(|| PathBuf::from(&argv[0]));
            p.hash(h);
            if let Ok(m) = std::fs::metadata(&p) {
                m.len().hash(h);
                if let Ok(t) = m.modified() {
                    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).ok().hash(h);
                }
            }
        }
        self.target.hash(h);
    }
}

/// What every WebAssembly unit and the program's own module are compiled
/// with, on top of the flags a native build takes.
///
/// The proposals that are in every engine a program here could run on, and
/// none that is not. SIMD, since every browser and every runtime has had it
/// for years and the vector proposal is what makes a loop over doubles the
/// same speed it is natively. Tail calls, for the same reason a native build
/// gets them for nothing. Exception handling, because a `throw` here is one
/// and the standardised `exnref` form of it is what wasmtime runs, so the
/// backend is told to write that rather than the legacy form it still
/// defaults to. Bulk memory, sign extension, non-trapping conversions,
/// mutable globals, multiple values and reference types are the backend's
/// own baseline. Not relaxed SIMD, whose point is that an engine may answer
/// either of two results; not threads, which a browser tab runs none of and
/// which the counting is not written for; not memory64, which is slower
/// where it runs at all and which no WASI host speaks yet.
///
/// The two `-mllvm` options are the same two again at the link, where LTO
/// runs the backend a second time over the whole program: `driver::link`
/// puts them there, since a flag the compile saw and the link did not is a
/// module half in each form.
pub const WASM_FEATURES: &[&str] = &[
    "-msimd128",
    "-mtail-call",
    "-mexception-handling",
    "-fwasm-exceptions",
    "-mllvm",
    "-wasm-use-legacy-eh=false",
    "-mllvm",
    "-wasm-enable-sjlj",
    // Not a sibling call from C, whatever the proposal allows. The backend
    // in wasi-sdk 34 turns a call in tail position into `return_call` and,
    // for a struct passed by value, copies the struct into the caller's
    // shadow-stack frame, restores the stack pointer, and then tail-calls
    // with pointers into the frame it just gave up: the callee's own frame
    // lands on the copies. raylib passes every struct by value, and
    // `UpdateModelAnimation(*model, *anim, frame)` posed nothing under a
    // browser until a read after the call kept it from being a tail call.
    // The program's own IR passes no struct by value and keeps its tail
    // calls; this attribute reaches only what clang's C front end emits.
    "-fno-optimize-sibling-calls",
    // What wasi-libc declares only when asked: `signal`, `getpid` and the
    // process clocks `clock` and `getrusage` read. Each is an emulation
    // over what preview 1 has, and each has a library to link beside it,
    // which `WASM_LIBS` names.
    "-D_WASI_EMULATED_SIGNAL",
    "-D_WASI_EMULATED_PROCESS_CLOCKS",
    "-D_WASI_EMULATED_GETPID",
];

/// What a WebAssembly link takes after the runtime's archive.
pub const WASM_LIBS: &[&str] = &[
    "-lwasi-emulated-signal",
    "-lwasi-emulated-process-clocks",
    "-lwasi-emulated-getpid",
    // `setjmp` over the exception proposal, for `json.c`.
    "-lsetjmp",
    // The one definition of the exception tag a `throw` names.
    "-lunwind",
];

/// The same options as the LTO backend takes them at the link, which is a
/// fresh LLVM that saw none of the compile's.
///
/// `-wasm-enable-eh` is the one `-fwasm-exceptions` implied at the compile
/// and nothing implies here. Without it the backend has exceptions off,
/// lowers every `invoke` as a call and deletes every pad behind it, and the
/// link still succeeds: what came out ran every `try` as if it were not
/// there, and only under LTO. `wasm_link_features` is how each linker is
/// handed them.
pub const WASM_BACKEND_OPTIONS: &[&str] = &[
    "-wasm-enable-eh",
    "-wasm-use-legacy-eh=false",
    "-wasm-enable-sjlj",
    "-exception-model=wasm",
];

/// `WASM_BACKEND_OPTIONS` in the spelling the link takes.
///
/// Two spellings. wasm-ld takes `-mllvm <option>`. A component goes through
/// `wasm-component-ld`, whose own parser reads `-mllvm` as `-m llvm` and
/// the option after it as a run of short flags, and which forwards
/// `--mllvm=<option>` to wasm-ld by name.
pub fn wasm_link_features(w: &Wasm) -> Vec<String> {
    WASM_BACKEND_OPTIONS
        .iter()
        .map(|o| if w.component() { format!("-Wl,--mllvm={o}") } else { format!("-Wl,-mllvm,{o}") })
        .collect()
}

/// binaryen's `wasm-opt`, where a machine has one.
///
/// Named by `FERRITS_WASM_OPT`, or on the path. A `--release` link of a core
/// module runs it after wasm-ld, which `docs/design/wasm.md` measures at
/// twelve percent of size on every row of `benchmarks/core` and the
/// allocation row's loop halved. Not a dependency: without one the module
/// is a little larger and nothing else changes.
pub fn wasm_opt() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FERRITS_WASM_OPT") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    which(Path::new("wasm-opt"))
}

// Binaryen must not reintroduce proposals disabled for Clang.
pub fn wasm_opt_features(info: &crate::cpu::Info) -> Vec<String> {
    [
        ("simd128", "simd"), ("relaxed-simd", "relaxed-simd"),
        ("tail-call", "tail-call"), ("exception-handling", "exception-handling"),
        ("bulk-memory", "bulk-memory"), ("sign-ext", "sign-ext"),
        ("nontrapping-fptoint", "nontrapping-float-to-int"),
        ("mutable-globals", "mutable-globals"), ("multivalue", "multivalue"),
        ("reference-types", "reference-types"), ("atomics", "threads"),
        ("extended-const", "extended-const"), ("wide-arithmetic", "wide-arithmetic"),
    ].into_iter().map(|(backend, binaryen)| {
        let mode = if info.enabled.contains(backend) { "enable" } else { "disable" };
        format!("--{mode}-{binaryen}")
    }).collect()
}

/// The WebAssembly build a triple names, or a refusal by name.
///
/// What `ferrits check` needs of a wasm triple, since a check compiles no C
/// and so needs no wasi-sdk: which units the target leaves out is read off
/// the module, and a machine without the SDK can still be told.
pub fn wasm_of(t: &str) -> Wasm {
    Wasm::of(t).unwrap_or_else(|| {
        fail(&format!(
            "--target {t}: the WebAssembly targets this compiler builds are `wasm32-wasip1`, \
             `wasm32-wasip2`, `wasm32-wasip3`, `wasm32-wasip1-threads` and `wasm32-browser`"
        ))
    })
}

/// Where wasi-sdk is, if it is anywhere this compiler looks.
pub fn wasi_sdk() -> Option<PathBuf> {
    let has_clang = |p: &Path| p.join("bin").join("clang").is_file();
    if let Some(p) = std::env::var_os("WASI_SDK_PATH") {
        let p = PathBuf::from(p);
        return has_clang(&p).then_some(p);
    }
    let opt = PathBuf::from("/opt/wasi-sdk");
    if has_clang(&opt) {
        return Some(opt);
    }
    // The newest unpacked beside the user's other tools, by name, which
    // sorts by version for the names the releases have.
    let home = std::env::var_os("HOME")?;
    let share = PathBuf::from(home).join(".local").join("share");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&share)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("wasi-sdk"))
                && has_clang(p)
        })
        .collect();
    found.sort();
    found.pop()
}

/// wasmtime, on the path or where its own installer puts it.
pub fn wasmtime() -> Option<PathBuf> {
    which(Path::new("wasmtime")).or_else(|| {
        let home = std::env::var_os("HOME")?;
        let p = PathBuf::from(home).join(".wasmtime").join("bin").join("wasmtime");
        p.is_file().then_some(p)
    })
}

/// The wasmtime releases that run a threaded module.
///
/// A module here throws through the exception-handling proposal, which
/// wasmtime compiles from 37, and a threaded one imports
/// `wasi:thread-spawn`, which wasmtime 47 removed along with `-S threads`
/// and the crate behind it; the RFC that did so points at preview 3's
/// cooperative threads, which are not in wasi-sdk 34, and at the older
/// releases. So the engines are 37 to 46. From 45 the CLI warns on stderr
/// on every run that the flag is going, which a gate comparing merged
/// output reads as the program's, so 44 is what the gate wants and what
/// this was measured on. A `wasm32-wasip1-threads` build runs under the
/// engine `FERRITS_WASMTIME_THREADS` names, then a `wasmtime44` on the path
/// or beside the installer's own, then the ordinary wasmtime where its
/// major version is inside the window.
pub const WASMTIME_EXCEPTIONS: u32 = 37;
pub const WASMTIME_THREADS_WARNS: u32 = 45;
pub const WASMTIME_DROPPED_THREADS: u32 = 47;

pub fn wasmtime_threads() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FERRITS_WASMTIME_THREADS") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    if let Some(p) = which(Path::new("wasmtime44")) {
        return Some(p);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".wasmtime").join("bin").join("wasmtime44");
        if p.is_file() {
            return Some(p);
        }
    }
    let p = wasmtime()?;
    let major = wasmtime_major(&p)?;
    (WASMTIME_EXCEPTIONS..WASMTIME_DROPPED_THREADS).contains(&major).then_some(p)
}

/// The engine a WebAssembly build runs under, by what it was built for.
pub fn wasmtime_for(w: &Wasm) -> Option<PathBuf> {
    if w.threads { wasmtime_threads() } else { wasmtime() }
}

/// The major version `wasmtime --version` answers.
pub fn wasmtime_major(path: &Path) -> Option<u32> {
    let out = Command::new(path).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().nth(1)?.split('.').next()?.parse().ok()
}

/// The zone this machine keeps local time in, as `/etc/localtime` names it,
/// for a WASI host that has to be told.
pub fn host_zone() -> Option<String> {
    let target = std::fs::read_link("/etc/localtime").ok()?;
    let s = target.to_string_lossy();
    let (_, zone) = s.split_once("zoneinfo/")?;
    Some(zone.to_string())
}

/// Where a program actually is, resolved the way the shell resolves it.
pub fn which(name: &Path) -> Option<PathBuf> {
    if name.components().count() > 1 {
        return name.is_file().then(|| name.to_path_buf());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|d| d.join(name)).find(|c| c.is_file())
}
