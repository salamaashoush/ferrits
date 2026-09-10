//! Which compiler drives a build, and what it is building for.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fail;

pub fn clang() -> String {
    std::env::var("TSLLVM_CLANG").unwrap_or_else(|_| "clang".into())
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
    /// The triple a build asked for, where it asked for one.
    pub target: Option<String>,
}

impl Toolchain {
    /// The driver for a target, or the host's clang where there is none.
    ///
    /// A triple this compiler has not built for is refused by name rather than
    /// attempted: what a wrong sysroot produces is a link error a page long,
    /// several layers below anything the person who asked for it wrote.
    pub fn select(target: Option<String>) -> Toolchain {
        let Some(t) = target else {
            let cc = vec![clang()];
            return Toolchain { cxx: cc.clone(), cc, target: None };
        };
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
            target: Some(t),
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
        let x86_64 = match &self.target {
            Some(t) => t.starts_with("x86_64"),
            None => cfg!(target_arch = "x86_64"),
        };
        let chosen = user.iter().any(|f| f.starts_with("-march=") || f.starts_with("-mcpu="));
        if x86_64 && !chosen {
            out.push("-march=x86-64-v2".to_string());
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

/// Where a program actually is, resolved the way the shell resolves it.
pub fn which(name: &Path) -> Option<PathBuf> {
    if name.components().count() > 1 {
        return name.is_file().then(|| name.to_path_buf());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|d| d.join(name)).find(|c| c.is_file())
}
