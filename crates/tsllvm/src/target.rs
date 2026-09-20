//! What a build is for, as far as the compiler's own layouts and the emitter
//! need to know it.
//!
//! Nearly everything the emitter writes is neutral: a `ptr` is laid out by
//! the backend, an `i64` is eight bytes everywhere. What is not neutral is
//! every place the compiler computes a byte count of its own, which is the
//! size of a class, the offset of a field the runtime is told about and the
//! stride of an element, and every one of those goes through `Ty::layout`
//! with this in hand so that a pointer is four bytes where it is four bytes.
//! The other half is the shape of an exception, which on WebAssembly is a
//! `catchpad` rather than a `landingpad`, and the name of the entry point.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Target {
    pub arch: &'static str,
    /// A WebAssembly build. Which WASI it is for is `Wasm`'s question and
    /// the toolchain's; the layouts and the emitter are the same for all of
    /// them.
    pub wasm: bool,
    /// A WebAssembly build a page hosts, which the emitter writes one more
    /// export for: the loop's turn, under the catch-all the entry has.
    pub browser: bool,
    /// How wide a pointer is, which is every counted value, every closure and
    /// every `unknown`.
    pub ptr_bytes: u64,
}

impl Default for Target {
    fn default() -> Target {
        Target::host()
    }
}

impl Target {
    /// The machine this compiler runs on.
    pub fn host() -> Target {
        Target { arch: std::env::consts::ARCH, wasm: false, browser: false, ptr_bytes: 8 }
    }

    pub fn wasm32() -> Target {
        Target { arch: "wasm32", wasm: true, browser: false, ptr_bytes: 4 }
    }

    /// The target a triple names, including cross-compilation's architecture.
    pub fn of(triple: Option<&str>) -> Target {
        Description::resolve(triple).unwrap_or_else(|message| crate::fail(&message)).layout
    }

}

/// Whether a triple is a WebAssembly one, under any of the spellings the
/// toolchains use for it.
pub fn is_wasm(triple: &str) -> bool {
    triple.starts_with("wasm32-")
}

/// Which WASI a WebAssembly build is for.
///
/// Preview 1 is the syscall-shaped one: a core module importing
/// `wasi_snapshot_preview1`, which every host speaks, including browsers
/// through a shim and this compiler's own reader. Preview 2 is a component
/// over `wasi:cli`, `wasi:sockets` and the rest, and the value of it is
/// `connect` and `listen`. Preview 3 is preview 2 with async: `stream`,
/// `future` and imports that return before they finish.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wasi {
    P1,
    P2,
    P3,
}

/// What a WebAssembly build is for: which WASI, and whether it is the
/// threaded form of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Wasm {
    pub wasi: Wasi,
    /// `wasm32-wasip1-threads`: a shared memory, real `pthread`s over
    /// `wasi:thread-spawn`, and every module binding a thread-local.
    pub threads: bool,
    /// `wasm32-browser`: the preview 1 code model hosted by a page rather
    /// than a WASI runtime. The module is the same shape, and what differs
    /// is on the other side of the imports: the JavaScript `driver::link`
    /// writes beside it supplies the WASI a page can, drives the loop from
    /// the browser's own timers and animation frames, and puts WebGL behind
    /// raylib's GL calls. `docs/design/wasm.md` has the decision.
    pub browser: bool,
}

impl Wasm {
    /// The build a triple names, or `None` for a spelling this compiler has
    /// not built for.
    ///
    /// `wasm32-wasi` is the older name of preview 1.
    pub fn of(triple: &str) -> Option<Wasm> {
        let wasi = match triple {
            "wasm32-browser" => return Some(Wasm { wasi: Wasi::P1, threads: false, browser: true }),
            "wasm32-wasip1" | "wasm32-wasi" | "wasm32-unknown-wasi" | "wasm32-unknown-wasip1" => Wasi::P1,
            "wasm32-wasip2" | "wasm32-unknown-wasip2" => Wasi::P2,
            "wasm32-wasip3" | "wasm32-unknown-wasip3" => Wasi::P3,
            "wasm32-wasip1-threads" | "wasm32-wasi-threads" | "wasm32-unknown-wasip1-threads" => {
                return Some(Wasm { wasi: Wasi::P1, threads: true, browser: false });
            }
            _ => return None,
        };
        Some(Wasm { wasi, threads: false, browser: false })
    }

    /// The triple in the spelling wasi-sdk's clang takes.
    ///
    /// It selects the sysroot and, for a component, the linker that wraps it.
    pub fn triple(&self) -> &'static str {
        match (self.wasi, self.threads) {
            (Wasi::P1, false) => "wasm32-wasip1",
            (Wasi::P1, true) => "wasm32-wasip1-threads",
            (Wasi::P2, _) => "wasm32-wasip2",
            (Wasi::P3, _) => "wasm32-wasip3",
        }
    }

    /// Whether the output is a component rather than a core module.
    ///
    /// A component is what a preview 2 or 3 host runs and what nothing that
    /// speaks preview 1 can import.
    pub fn component(&self) -> bool {
        self.wasi != Wasi::P1
    }

    /// Whether the WASI has `connect` and `listen`, which preview 1 has not.
    pub fn sockets(&self) -> bool {
        self.wasi != Wasi::P1
    }

    /// The name a person wrote, for a message: the browser build is told
    /// apart from the preview 1 module it is compiled as.
    pub fn name(&self) -> &'static str {
        if self.browser { "wasm32-browser" } else { self.triple() }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Description {
    pub triple: Option<String>,
    pub layout: Target,
    pub arch: &'static str,
    pub os: &'static str,
    pub environment: &'static str,
    pub abi: &'static str,
    pub vendor: &'static str,
    pub threads: bool,
}

impl Description {
    pub fn resolve(triple: Option<&str>) -> Result<Self, String> {
        let wasm = triple.and_then(crate::target::Wasm::of);
        let (arch, os, environment, abi, vendor) = if let Some(w) = wasm {
            (
                "wasm32",
                if w.browser { "none" } else { "wasi" },
                if w.browser { "browser" } else { "wasi" },
                match w.wasi {
                    crate::target::Wasi::P1 => "wasip1",
                    crate::target::Wasi::P2 => "wasip2",
                    crate::target::Wasi::P3 => "wasip3",
                },
                "unknown",
            )
        } else if let Some(t) = triple {
            let arch = match t.split('-').next() {
                Some("x86_64") => "x86_64",
                Some("aarch64") => "aarch64",
                _ => return Err(format!("unsupported compilation target `{t}`")),
            };
            let suffix = t.strip_prefix(arch).unwrap_or_default();
            let abi = if suffix == "-linux-gnu"
                || suffix.strip_prefix("-linux-gnu.").is_some_and(|v| {
                    !v.is_empty()
                        && v.split('.')
                            .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
                }) {
                "gnu"
            } else if suffix == "-linux-musl" {
                "musl"
            } else {
                return Err(format!("unsupported compilation target `{t}`"));
            };
            (arch, "linux", "native", abi, "unknown")
        } else {
            let arch = match std::env::consts::ARCH {
                "x86_64" => "x86_64",
                "aarch64" => "aarch64",
                a => return Err(format!("unsupported host architecture `{a}`")),
            };
            let os = std::env::consts::OS;
            (
                arch,
                os,
                "native",
                if cfg!(target_env = "musl") {
                    "musl"
                } else if os == "linux" {
                    "gnu"
                } else {
                    ""
                },
                if os == "macos" { "apple" } else { "unknown" },
            )
        };

        let layout = match wasm {
            Some(w) => Target { browser: w.browser, ..Target::wasm32() },
            None => Target { arch, ..Target::host() },
        };
        Ok(Self {
            triple: triple.map(|t| wasm.map_or_else(|| t.to_string(), |w| w.name().to_string())),
            layout, arch, os, environment, abi, vendor,
            threads: wasm.is_none_or(|w| w.threads),
        })
    }
}

#[cfg(test)]
mod description_tests {
    use super::{Description, Target};

    #[test]
    fn layouts_retain_their_output_architecture() {
        assert_eq!(Target::host().arch, std::env::consts::ARCH);
        assert_eq!(Target::wasm32().arch, "wasm32");
        let native = Description::resolve(None).unwrap();
        assert_eq!(native.layout.arch, native.arch);
    }

    #[test]
    fn aliases_normalize_without_losing_the_environment() {
        let p1 = Description::resolve(Some("wasm32-wasip1")).unwrap();
        for alias in ["wasm32-wasi", "wasm32-unknown-wasi", "wasm32-unknown-wasip1"] {
            assert_eq!(Description::resolve(Some(alias)).unwrap(), p1);
        }
        let browser = Description::resolve(Some("wasm32-browser")).unwrap();
        assert_eq!(browser.layout.arch, "wasm32");
        assert_eq!((browser.arch, browser.os, browser.environment, browser.layout.ptr_bytes), ("wasm32", "none", "browser", 4));
        assert_ne!(browser, p1);
        assert!(!browser.threads);
        for (triple, abi, threads) in [("wasm32-wasip1", "wasip1", false), ("wasm32-wasip2", "wasip2", false), ("wasm32-wasip3", "wasip3", false), ("wasm32-wasip1-threads", "wasip1", true)] {
            let target = Description::resolve(Some(triple)).unwrap();
            assert_eq!(target.layout.arch, "wasm32");
            assert_eq!((target.os, target.environment, target.abi, target.threads), ("wasi", "wasi", abi, threads));
        }
    }

    #[test]
    fn native_cross_targets_do_not_inherit_host_architecture() {
        for arch in ["x86_64", "aarch64"] {
            for abi in ["gnu", "gnu.2.39", "musl"] {
                let target = Description::resolve(Some(&format!("{arch}-linux-{abi}"))).unwrap();
                assert_eq!(target.arch, arch);
                assert_eq!(target.layout.arch, arch);
                assert_eq!(target.os, "linux");
                assert_eq!(target.abi, abi.split('.').next().unwrap());
                assert_eq!(target.layout.ptr_bytes, 8);
                assert!(target.threads);
            }
        }
    }

    #[test]
    fn unknown_targets_cannot_inherit_a_host_layout() {
        for triple in ["i686-linux-gnu", "wasm32-missing", "x86_64-other-linux-gnu", "aarch64-linux-gnu.bad", "aarch64-linux-musl-extra", "aarch64-linux-gnu."] {
            assert!(Description::resolve(Some(triple)).is_err(), "{triple}");
        }
    }
}
