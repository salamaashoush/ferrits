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
    /// The machine this compiler runs on, and every `<arch>-linux-*` triple:
    /// none of those is 32-bit.
    pub fn host() -> Target {
        Target { wasm: false, browser: false, ptr_bytes: 8 }
    }

    pub fn wasm32() -> Target {
        Target { wasm: true, browser: false, ptr_bytes: 4 }
    }

    /// The target a triple names, where the compiler's own layouts have to
    /// know it; a Linux triple of any width this project builds for is the
    /// host's shape.
    pub fn of(triple: Option<&str>) -> Target {
        match triple {
            Some(t) if is_wasm(t) => {
                Target { browser: Wasm::of(t).is_some_and(|w| w.browser), ..Target::wasm32() }
            }
            _ => Target::host(),
        }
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
