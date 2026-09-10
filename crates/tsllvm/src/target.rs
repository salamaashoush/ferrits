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
    /// A WebAssembly build, which is `wasm32-wasip1` and nothing else yet.
    pub wasm: bool,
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
        Target { wasm: false, ptr_bytes: 8 }
    }

    pub fn wasm32() -> Target {
        Target { wasm: true, ptr_bytes: 4 }
    }

    /// The target a triple names, where the compiler's own layouts have to
    /// know it; a Linux triple of any width this project builds for is the
    /// host's shape.
    pub fn of(triple: Option<&str>) -> Target {
        match triple {
            Some(t) if is_wasm(t) => Target::wasm32(),
            _ => Target::host(),
        }
    }
}

/// Whether a triple is the WebAssembly one, under any of the spellings the
/// toolchains use for it.
pub fn is_wasm(triple: &str) -> bool {
    triple.starts_with("wasm32-")
}
