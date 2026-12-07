//! Every translation unit the runtime is made of, and the flags each takes.

use std::path::{Path, PathBuf};

use super::objects::{C_FEATURE_MACROS, C_WARNINGS};
use super::pack::{
    locate_boringssl, locate_boringssl_asm, locate_icu, locate_runtime, locate_vendor,
    locate_vendor_cxx,
};
use crate::target::Wasm;
use crate::toolchain::Toolchain;

/// Modular runtime library components.
///
/// Each component builds into its own static archive (`libtsllvm_<name>.a`) so
/// programs compile and link only the subsystems they actually reach, and a
/// `rustc`-style sysroot can ship prebuilt archives per target and component.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Component {
    Core,
    Net,
    Tls,
    Sqlite,
    Icu,
    Wasm,
    Gfx,
    Media,
}

impl Component {
    /// All components in link order (consumers before providers).
    pub const ALL: [Component; 8] = [
        Component::Media,
        Component::Gfx,
        Component::Wasm,
        Component::Sqlite,
        Component::Icu,
        Component::Net,
        Component::Tls,
        Component::Core,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Component::Core => "core",
            Component::Net => "net",
            Component::Tls => "tls",
            Component::Sqlite => "sqlite",
            Component::Icu => "icu",
            Component::Wasm => "wasm",
            Component::Gfx => "gfx",
            Component::Media => "media",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "core" => Some(Component::Core),
            "net" => Some(Component::Net),
            "tls" => Some(Component::Tls),
            "sqlite" => Some(Component::Sqlite),
            "icu" => Some(Component::Icu),
            "wasm" => Some(Component::Wasm),
            "gfx" => Some(Component::Gfx),
            "media" => Some(Component::Media),
            _ => None,
        }
    }

    pub fn archive_name(self) -> String {
        format!("libtsllvm_{}.a", self.name())
    }

    /// Expands `requested` with transitive component dependencies in link order
    /// (consumers before providers). `Core` is always included.
    pub fn expand_deps(requested: &[Component], canvas: bool) -> Vec<Component> {
        let mut have = [false; 8];
        let idx = |c: Component| -> usize {
            match c {
                Component::Media => 0,
                Component::Gfx => 1,
                Component::Wasm => 2,
                Component::Sqlite => 3,
                Component::Icu => 4,
                Component::Net => 5,
                Component::Tls => 6,
                Component::Core => 7,
            }
        };
        have[idx(Component::Core)] = true;
        for &c in requested {
            have[idx(c)] = true;
        }
        if canvas {
            have[idx(Component::Gfx)] = true;
            have[idx(Component::Icu)] = true;
        }
        // Transitive closure over the verified ELF symbol dependency graph.
        if have[idx(Component::Media)] {
            have[idx(Component::Gfx)] = true;
            have[idx(Component::Net)] = true;
            have[idx(Component::Tls)] = true;
        }
        if have[idx(Component::Wasm)] {
            have[idx(Component::Net)] = true;
            have[idx(Component::Tls)] = true;
        }
        if have[idx(Component::Net)] || have[idx(Component::Tls)] {
            have[idx(Component::Net)] = true;
            have[idx(Component::Tls)] = true;
        }
        Component::ALL.into_iter().filter(|&c| have[idx(c)]).collect()
    }
}

/// What marks the unit whose contracted multiply-adds are made exact fused
/// ones, for a target whose backend would otherwise split them.
pub const FUSED: &str = "-DTSLLVM_FUSED_MULADD=1";

/// One translation unit of the runtime: where it is, what it is compiled with,
/// and whether anyone here edits it.
pub struct Unit {
    pub src: PathBuf,
    /// The path under `runtime/`, which is how the lists below name it.
    pub name: String,
    pub obj: String,
    pub flags: Vec<String>,
    pub vendored: bool,
    /// The unit is C++, so it takes the C++ driver. Only `zig cc` and
    /// `zig c++` are different programs; clang is one either way and reads the
    /// suffix itself.
    pub cxx: bool,    /// The unit is nasm's syntax, so it is assembled by the nasm
    /// `nasm::binary` builds and its flags are that program's.
    pub asm: bool,
}

impl Unit {
    pub fn new(src: &Path, name: &str, flags: &[String]) -> Unit {
        Unit {
            src: src.to_path_buf(),
            name: name.to_string(),
            obj: format!("{}.o", name.replace('/', "_")),
            flags: flags.to_vec(),
            // The relative source path is the partition boundary. Parent
            // directories in the user's cache must not affect ownership.
            vendored: Path::new(name).starts_with("vendor"),
            cxx: matches!(
                src.extension().and_then(|e| e.to_str()),
                Some("cc") | Some("cpp") | Some("cxx")
            ),
            asm: src.extension().and_then(|e| e.to_str()) == Some("asm"),
        }
    }

    /// One source compiled a second time under other flags, as libjpeg-turbo
    /// compiles its sample-precision sources at 12 and 16 bits beside 8: the
    /// same name, and an object of its own.
    pub fn variant(src: &Path, name: &str, tag: &str, flags: &[String]) -> Unit {
        let mut unit = Unit::new(src, name, flags);
        unit.obj = format!("{}.{tag}.o", name.replace('/', "_"));
        unit
    }

    /// Which of the six sets a unit belongs to, for a build of the runtime
    /// that is not this compiler's own: the C tests under `runtime/tests/`
    /// link the project's own units and take BoringSSL and ICU from the
    /// archive, and the container gate compiles each set with its own flags.
    pub fn kind(&self) -> &'static str {
        if self.asm {
            "asm"
        } else if self.name.starts_with("vendor/boringssl/") {
            if self.name.ends_with(".S") { "boringssl-asm" } else { "boringssl" }
        } else if self.name.starts_with("vendor/icu/") {
            "icu"
        } else if self.cxx {
            "cxx"
        } else if self.vendored {
            "vendor"
        } else {
            "runtime"
        }
    }

    /// Which modular runtime archive this translation unit belongs to.
    pub fn component(&self) -> Component {
        let n = self.name.as_str();
        if n.starts_with("vendor/icu/") || n == "intl.c" {
            return Component::Icu;
        }
        if n.starts_with("vendor/boringssl/") || matches!(n, "crypto.c" | "subtle.c" | "tls.c") {
            return Component::Tls;
        }
        if n.starts_with("vendor/sqlite/") || n == "sqlite.c" {
            return Component::Sqlite;
        }
        if n.starts_with("vendor/libaom/")
            || n.starts_with("vendor/libvpx/")
            || n.starts_with("vendor/dav1d/")
            || n.starts_with("vendor/openh264/")
            || n.starts_with("vendor/libyuv/")
            || n.starts_with("vendor/opus/")
            || n.starts_with("vendor/libjpeg-turbo/")
            || n.starts_with("vendor/dr_libs/")
            || n.starts_with("vendor/libva/")
            || n.starts_with("vendor/stb/")
            || n.starts_with("vendor/pffft/")
            || n.starts_with("vendor/skcms/")
            || n.starts_with("vendor/chromium/")
            || n.starts_with("vendor/w3c/")
            || n.starts_with("audio")
            || n.starts_with("codec_")
            || n.starts_with("video_")
            || n.starts_with("h264_")
            || n.starts_with("image_")
            || matches!(n, "media.c" | "hardware.c" | "vaapi.c" | "sinc.c")
        {
            return Component::Media;
        }
        if n.starts_with("vendor/raylib/")
            || n.starts_with("vendor/raygui/")
            || n.starts_with("vendor/sdl3/")
            || n.starts_with("vendor/dawn/")
            || n.starts_with("webgpu")
            || n.starts_with("window_")
            || n.starts_with("gfx")
            || matches!(n, "canvas.c" | "skia.cc")
        {
            return Component::Gfx;
        }
        if n == "wasm.c" || n.starts_with("wasi") {
            return Component::Wasm;
        }
        if n.starts_with("vendor/ada/")
            || n.starts_with("vendor/picohttpparser/")
            || n.starts_with("vendor/nghttp2/")
            || n.starts_with("vendor/ngtcp2/")
            || n.starts_with("vendor/nghttp3/")
            || n.starts_with("vendor/zlib-ng/")
            || n.starts_with("vendor/whatwg/")
            || n.starts_with("http")
            || n == "dom_api.c"
            || matches!(
                n,
                "url.c"
                    | "glob.c"
                    | "net.c"
                    | "dgram.c"
                    | "dns.c"
                    | "quic.c"
                    | "ws.c"
                    | "ws_web.c"
                    | "zlib.c"
                    | "pg.c"
                    | "fetch_web.c"
                    | "message.c"
                    | "formdata.c"
            )
        {
            return Component::Net;
        }
        Component::Core
    }
}

/// Every translation unit the runtime is made of, each with the flags it
/// takes at this level.
///
/// What `runtime_objects` compiles, and what the gate reads for a build that
/// is not this compiler's own: the C tests under `runtime/tests/` and the
/// container compile the same units with the same flags rather than a copy
/// of the list.
pub fn runtime_units(
    cflags: &[String],
    opt_level: &str,
    sanitize: bool,
    sanitize_flags: &[&str],
    fips_module: bool,
    canvas: bool,
    tc: &Toolchain,
) -> Vec<Unit> {
    let sources = locate_runtime();
    let vendored = locate_vendor();
    let vendored_cxx = locate_vendor_cxx();
    let boringssl = locate_boringssl();
    let boringssl_asm = locate_boringssl_asm();
    let icu = locate_icu();

    // The vendored ones are compiled from the same flags with this project's
    // warnings taken back out, which is the only difference between them.
    let mut vendor_flags: Vec<String> =
        cflags.iter().filter(|f| !C_WARNINGS.contains(&f.as_str())).cloned().collect();
    // nghttp2 reads a `config.h` for the four things it asks the platform, and
    // the one beside its sources is written down rather than generated. Its
    // own build defines this the same way; without it the library compiles
    // with no `<arpa/inet.h>` and calls `htonl` undeclared.
    vendor_flags.push("-DHAVE_CONFIG_H".into());
    // The C++ ones take the same set again with the standard swapped and the
    // feature macros dropped. Those narrow what libc's headers declare, which
    // is what the C half wants and what the C++ standard library's own headers
    // are not written against; `ada` asks nothing of POSIX either way.
    let cxx_flags: Vec<String> = vendor_flags
        .iter()
        .filter(|f| f.as_str() != "-std=c23" && !C_FEATURE_MACROS.contains(&f.as_str()))
        .cloned()
        .chain(["-std=c++20".to_string()])
        .collect();
    // The same again for the units that cannot throw, which is every C++ one.
    //
    // This is worth a flag of its own because of what one reference costs.
    // Compiled as C++, `dtoa.cpp` names a personality routine even though
    // Dragonbox neither allocates nor throws, and `text.c` calls it for every
    // number a program prints. That reference reaches libstdc++'s
    // `eh_personality.o`, which reaches `terminate`, `__cxa_throw` and
    // `eh_alloc.o` behind it: 24,792 bytes and 21.6 microseconds of startup in
    // a hello world, for a handler nothing can reach. Measured with
    // `-Wl,-y,__gxx_personality_v0`, which names `dtoa.cpp.o` as the only
    // thing asking.
    let cxx_nothrow_flags: Vec<String> =
        cxx_flags.iter().cloned().chain(["-fno-exceptions".to_string()]).collect();

    // BoringSSL, which takes a set of its own because almost none of the
    // above applies to it.
    //
    // Every flag here was measured against a working TLS client, from the
    // 2,608,784 bytes a stock cmake `Release` build produces down to
    // 1,408,104, and `NEXT-TLS.md` carries the ladder:
    //
    // - `-ffunction-sections -fdata-sections` is the whole story and worth
    //   1,551,120 bytes to 30,944 on a program that only hashes. Without it
    //   `bcm.cc.o`, the module holding every primitive, is one 740 KB
    //   translation unit the linker must take whole for a single `SHA256`.
    // - `-fno-exceptions -fno-rtti` leaves two compiler-emitted references to
    //   the C++ standard library, which `cxxshim.cc` answers, so no program
    //   here links libstdc++ for crypto any more than for a `throw`.
    // - `-DOPENSSL_SMALL` drops the P-256 and curve25519 precomputed tables,
    //   204,800 bytes, and costs nothing symmetric: AES-GCM measured 27,027
    //   MB/s against 26,771 without it, and SHA-256 2,605 against 2,579.
    // - `-fvisibility=hidden` and `-DNDEBUG` are what BoringSSL's own build
    //   passes, and leaving them out cost 24,584 bytes on the same program.
    //
    // `-flto` is deliberately not here even when the rest of the build has it.
    // It is worth 4,112 bytes on a hashing program and costs 176,152 on one
    // that opens a connection, because inlining across the protocol code grows
    // it faster than dead stripping shrinks it.
    let mut bssl_flags: Vec<String> = vec![
        "-std=gnu++17".into(),
        opt_level.into(),
        "-DNDEBUG".into(),
        "-DOPENSSL_SMALL".into(),
        "-DBORINGSSL_IMPLEMENTATION".into(),
        "-fno-exceptions".into(),
        "-fno-rtti".into(),
        "-fvisibility=hidden".into(),
        "-fno-common".into(),
        "-fno-strict-aliasing".into(),
        "-fno-asynchronous-unwind-tables".into(),
        "-Wa,--noexecstack".into(),
    ];
    // A WebAssembly build takes the generic C paths, said outright rather
    // than left to the arch detection finding nothing, and draws its entropy
    // through `getentropy`, which is BoringSSL's default for a platform it
    // does not name and which wasi-libc has over `random_get`. Where the
    // WASI has no `connect` the socket BIO is left out as well, since
    // wasi-libc declares neither the call nor `SO_KEEPALIVE` there.
    if let Some(w) = &tc.wasm {
        bssl_flags.push("-DOPENSSL_NO_ASM".into());
        if !w.sockets() {
            bssl_flags.push("-DOPENSSL_NO_SOCK".into());
        }
    }
    // Not instrumented, even under `--sanitize`.
    //
    // What that gate is for is this project's own memory operations, and
    // BoringSSL is somebody else's code with its own. Instrumenting it puts an
    // ASan module constructor and destructor in each of 405 translation units,
    // and under `-flto` the combined object references them from
    // `.init_array` while their sections are discarded, so every program that
    // reaches C++ fails to link. Sanitised code calling uninstrumented code is
    // ordinary; what is lost is coverage of a library this gate never claimed.
    // The assembly takes none of the C++ half of that, and is where the speed
    // is: SHA on the SHA extensions, AES-GCM on VAES, the bignum cores.
    let mut bssl_asm_flags: Vec<String> = vec![
        opt_level.into(),
        "-DNDEBUG".into(),
        "-fno-asynchronous-unwind-tables".into(),
        "-Wa,--noexecstack".into(),
    ];

    // ICU4C, which takes a set of its own for the reason BoringSSL does:
    // almost none of the C set applies to it.
    //
    // `-frtti` is not optional and is why this is not `bssl_flags` with the
    // standard swapped. `unifiedcache.h` compares `typeid(*this)` and
    // `uniset_props.cpp` reaches for a `dynamic_cast`, so the library does not
    // compile without it. Exceptions it genuinely does not need: ICU carries
    // every failure in a `UErrorCode`, and `-fno-exceptions` compiles all 456
    // units without one `try` in the way.
    //
    // `-ffunction-sections -fdata-sections` is worth here what it is there.
    // ICU is one library whose members reach each other, so a program that
    // formats a number takes 1,420,896 bytes of it with them and 5,614,576
    // without, measured on the same program against the same data.
    //
    // `-flto` is deliberately absent, as it is for BoringSSL: 456 C++
    // translation units through the link would be paid on every cold build
    // for inlining across a library this project calls at seven entry points.
    //
    // Nor instrumented under `--sanitize`, which is what building this set
    // from nothing rather than from `cflags` says: the sanitiser flags never
    // reach it. The mechanism is BoringSSL's, one ASan module constructor per
    // translation unit referenced from `.init_array` while its section is
    // discarded, and so is the argument. What that gate is for is this
    // project's own memory operations, and ICU is somebody else's code with
    // its own; what is lost is coverage it never claimed.
    let mut icu_flags: Vec<String> = vec![
        // ICU 78 is a C++17 library. The rest of the C++ here is `-std=c++20`,
        // which it also compiles under; the standard it documents is the one
        // it gets, so an upgrade is not also a language change.
        "-std=c++17".into(),
        opt_level.into(),
        "-DNDEBUG".into(),
        // What tells the headers there is no shared library on the other side
        // of them, so nothing is declared `__declspec(dllimport)` and the
        // symbols resolve inside this link.
        "-DU_STATIC_IMPLEMENTATION=1".into(),
        "-fno-exceptions".into(),
        "-fvisibility=hidden".into(),
        // Somebody else's code, and this project's warning set is C's. ICU
        // builds clean under its own and reports things nobody here can act on
        // under ours.
        "-w".into(),
    ];
    // A program that draws on a canvas publishes ICU's own API, because
    // `libtsllvm_skia.so` carries no ICU and names twenty-five of these
    // symbols. `U_STATIC_IMPLEMENTATION` empties `U_EXPORT`, which under
    // `-fvisibility=hidden` leaves nothing for `--export-dynamic-symbol` to
    // take, and `platform.h` takes a predefined `U_EXPORT` in preference to
    // deriving one. So the public surface keeps default visibility and
    // everything else stays hidden, rather than the whole library being
    // opened up.
    if canvas {
        icu_flags.push("-DU_EXPORT=__attribute__((visibility(\"default\")))".into());
    }
    // ICU knows Linux, Darwin, Windows and Emscripten and reaches for what
    // each has; WASI is none of them, so it is told what wasi-libc has not.
    // No `mmap`, which is how the data package would be opened from a file
    // and never is here, the package being linked in; no `tzset`,
    // `timezone` or `tzname`, `localtime` answering UTC whatever `TZ` says,
    // so `putil.cpp` computes the offset itself and reads the zone from
    // `TZ`; and `signal.h` behind the emulation macro, the same one every
    // unit of the runtime takes.
    if tc.wasm.is_some() {
        icu_flags.extend(
            ["-D_WASI_EMULATED_SIGNAL", "-DU_HAVE_MMAP=0", "-DU_HAVE_TZSET=0", "-DU_HAVE_TIMEZONE=0", "-DU_HAVE_TZNAME=0"]
                .into_iter()
                .map(String::from),
        );
    }

    // Per-function sections are what make a hashing program 30,944 bytes
    // rather than 1,551,120, and they are also what a FIPS build cannot have:
    // the module is validated as one contiguous image, so the linker must not
    // be able to take it apart. `--fips-module` keeps it whole and pays the
    // size, for a build that wants to go on to BoringSSL's own delocate step.
    // It is not a validated build on its own and does not claim to be.
    //
    // And not under the sanitisers either. ASan puts its module constructor in
    // a `.text.asan.module_ctor` section and references it from `.init_array`;
    // with per-function sections the linker discards the one and keeps the
    // reference, and every program that reaches C++ fails to link with
    // "defined in discarded section". Size is not what `--sanitize` is for.
    if !fips_module && !sanitize {
        bssl_flags.push("-ffunction-sections".into());
        bssl_flags.push("-fdata-sections".into());
        bssl_asm_flags.push("-ffunction-sections".into());
        bssl_asm_flags.push("-fdata-sections".into());
        icu_flags.push("-ffunction-sections".into());
        icu_flags.push("-fdata-sections".into());
    }

    // Every unit, with the flags it takes and the name its object gets.
    let mut units: Vec<Unit> = Vec::new();
    // `runtime/sqlite.c` takes the same defines the amalgamation does, because
    // half of them decide what `sqlite3.h` declares rather than what
    // `sqlite3.c` compiles: without `SQLITE_ENABLE_SESSION` there is no
    // `sqlite3_session` type at all, and the file that uses one does not
    // build. Anything that includes a vendored header has to see the flags
    // that header was configured with.
    let runtime_sqlite: Vec<String> =
        cflags.iter().cloned().chain(SQLITE_DEFINES.iter().map(|d| (*d).into())).collect();
    for (i, p) in sources.iter().enumerate() {
        let name = RUNTIME_UNITS[i];
        let flags = if name == "sqlite.c" { &runtime_sqlite } else { cflags };
        units.push(Unit::new(p, name, flags));
    }
    // `-fno-strict-aliasing` is raylib's own Makefile's and stays: its image
    // and mesh code reads the same buffer through more than one element type.
    // The native SDL adapter shares window ownership with the platform layer;
    // only its GL context and rendering state belong to raylib.
    // Under the browser the platform is `PLATFORM_WEB`, whose file the
    // vendored tree does not carry: `rcore.c` includes it by a relative
    // name, finds nothing beside itself, and takes `runtime/browser/`'s,
    // which is this project's platform over the page. The GL profile is ES
    // 3.0, which is WebGL 2, and its headers are the import declarations
    // under the same directory. miniaudio is built with its custom backend
    // alone, which is the page's device in `raudio_web.c`: every other one
    // is a sound server's or Emscripten's, and its null backend would want
    // a thread.
    let browser = tc.wasm.as_ref().is_some_and(|w| w.browser);
    let platform: Vec<String> = if browser {
        vec![
            "-DPLATFORM_WEB".to_string(),
            "-DGRAPHICS_API_OPENGL_ES3".to_string(),
            format!("-I{}", super::pack::runtime_dir().join("browser").display()),
            "-DMA_ENABLE_ONLY_SPECIFIC_BACKENDS".to_string(),
            "-DMA_ENABLE_CUSTOM".to_string(),
        ]
    } else {
        vec!["-DPLATFORM_DESKTOP_SDL".to_string(), "-DUSING_SDL3_PROJECT".to_string(), "-DGRAPHICS_API_OPENGL_33".to_string()]
    };
    let raylib_flags: Vec<String> = vendor_flags
        .iter()
        .cloned()
        .chain(platform)
        .chain([
            "-D_GNU_SOURCE".to_string(),
            "-fno-strict-aliasing".to_string(),
            // Somebody else's code, and clang warns about it by default even
            // with this project's own set filtered out: a tautological pointer
            // comparison in stb_vorbis, which nobody here can act on and which
            // would otherwise print on every build a program ever does.
            "-w".to_string(),
        ])
        .collect();
    let sqlite_flags: Vec<String> =
        vendor_flags.iter().cloned().chain(SQLITE_DEFINES.iter().map(|d| (*d).into())).collect();
    // stb_vorbis for `decodeAudioData`, which carries the same tautological
    // pointer comparison raylib's copy does and is quieted for the same reason.
    let stb_flags: Vec<String> = vendor_flags.iter().cloned().chain(["-w".to_string()]).collect();
    // libopus as Chromium builds it, less the x86 dispatch: float, `alloca`
    // for its scratch, and the hardening checks on. Its own directories come
    // first on the search path, because its headers have names as plain as
    // `arch.h` and `main.h`, and its configuration is these defines rather
    // than a `config.h`, which would find nghttp2's.
    let opus_dir = super::pack::runtime_dir().join("vendor/opus");
    // On x86 the build is Chromium's: its kernels chosen by the CPU at run
    // time, as a page's are on the same machine, which is what makes an Opus
    // packet this encodes the bytes a page's encoder writes, and a decode
    // the page's samples to the bit.
    let x86 = tc.wasm.is_none()
        && tc.target.as_deref().map_or(cfg!(any(target_arch = "x86_64", target_arch = "x86")), |t| {
            t.starts_with("x86_64") || t.starts_with("i686") || t.starts_with("i386")
        });
    let arch = |a: &str| {
        tc.wasm.is_none() && tc.target.as_deref().map_or(std::env::consts::ARCH == a, |t| t.starts_with(a))
    };
    let (x86_64, aarch64) = (arch("x86_64"), arch("aarch64"));
    let linux = tc.target.as_deref().map_or(cfg!(target_os = "linux"), |t| t.contains("linux"));
    // And on arm64 it is Chromium's too: the NEON kernels, which every arm64
    // CPU has, so they are presumed rather than asked for.
    let opus_x86: &[&str] = if x86 {
        &[
            "-DOPUS_HAVE_RTCD", "-DCPU_INFO_BY_ASM", "-DOPUS_X86_MAY_HAVE_SSE", "-DOPUS_X86_MAY_HAVE_SSE2",
            "-DOPUS_X86_PRESUME_SSE", "-DOPUS_X86_PRESUME_SSE2", "-DOPUS_X86_MAY_HAVE_SSE4_1",
            "-DOPUS_X86_MAY_HAVE_AVX2",
        ]
    } else if aarch64 {
        &[
            "-DOPUS_ARM_MAY_HAVE_NEON", "-DOPUS_ARM_MAY_HAVE_NEON_INTR", "-DOPUS_ARM_PRESUME_NEON",
            "-DOPUS_ARM_PRESUME_NEON_INTR", "-DOPUS_ARM_PRESUME_AARCH64_NEON_INTR",
        ]
    } else {
        &[]
    };
    let opus_flags: Vec<String> = ["include", "celt", "silk", "silk/float", "src", "."]
        .iter()
        .map(|d| format!("-I{}", opus_dir.join(d).display()))
        .chain(vendor_flags.iter().filter(|f| f.as_str() != "-DHAVE_CONFIG_H").cloned())
        .chain(
            ["-DOPUS_BUILD", "-DUSE_ALLOCA", "-DHAVE_ALLOCA_H", "-DHAVE_LRINT", "-DHAVE_LRINTF", "-DENABLE_HARDENING", "-DOPUS_EXPORT=", "-w",
             // Chromium's own, for every file: no multiply-add is fused where
             // an FMA is there to fuse it, which the AVX2 kernels' files are.
             "-ffp-contract=off", "-fno-math-errno"]
                .into_iter()
                .chain(opus_x86.iter().copied())
                .map(String::from),
        )
        .collect();
    // The kernels that need more than SSE2, each built for what it uses and
    // called only where the CPU has it.
    let kernel = |features: &[&str]| -> Vec<String> {
        let enable = if x86 { kernel_features(tc, features) } else { Vec::new() };
        native(&opus_flags).chain(enable).collect()
    };
    let opus_sse41 = kernel(&["sse4.1"]);
    let opus_avx2 = kernel(&["avx", "fma", "avx2"]);
    // zlib-ng as its own build makes it on x86-64: every file told which
    // kernels exist, each kernel built for its instruction set and chosen by
    // CPUID on first use. Inflating is 1.8x the portable C, and it is a fifth
    // of a cold package install.
    let zng_flags: Vec<String> = vendor_flags
        .iter()
        .cloned()
        .chain(x86_64.then_some(ZLIB_NG_X86_DEFINES).into_iter().flatten().map(|d| (*d).to_string()))
        .chain(aarch64.then_some(ZLIB_NG_ARM_DEFINES).into_iter().flatten().map(|d| (*d).to_string()))
        .collect();
    // libvpx as Chromium builds it for each platform: its `x64`
    // configuration on x86-64 and its `arm64-highbd` one on arm64, Linux and
    // macOS alike, each of which picks among its kernels by what the CPU has
    // when the program starts, and the generic one, C alone, for WebAssembly,
    // which Chromium builds no kernels for either. Two defines Chromium's
    // `libvpx_config` adds, and the configuration directory ahead of
    // everything else's `config.h`.
    let vpx_config = if x86_64 { "x64" } else if aarch64 { "arm64" } else { "generic" };
    let vpx_dir = super::pack::runtime_dir().join("vendor/libvpx");
    let vpx_flags: Vec<String> = [
        format!("-I{}", vpx_dir.display()),
        format!("-I{}", vpx_dir.join("config").join(vpx_config).display()),
        format!("-I{}", vpx_dir.join("config").display()),
    ]
    .into_iter()
    .chain(vendor_flags.iter().filter(|f| f.as_str() != "-DHAVE_CONFIG_H").cloned())
    .chain(["-DCHROMIUM", "-DVPX_MAX_ALLOCABLE_MEMORY=((1ULL << 31) - (1 << 21))", "-w"].map(String::from))
    .collect();
    // libaom's encoder as Chromium's `BUILD.gn` builds it: real time only,
    // eight bits and no decoder, which is dav1d's. Its `x64` configuration
    // with the SSE2 to AVX2 kernels and the assembly on x86-64, and
    // `arm64-cpu-detect` with NEON to SVE2 on arm64, Linux and macOS alike,
    // each picked by the CPU at startup; C alone elsewhere. Chromium's
    // `-ffp-contract=off` is load-bearing here as it is not for libvpx: the
    // rate control is in doubles, and arm64 would otherwise fuse its
    // multiplies and adds and choose other quantizers than the page does.
    let aom_config = if x86_64 { "x64" } else if aarch64 { "arm64" } else { "generic" };
    let aom_dir = super::pack::runtime_dir().join("vendor/libaom");
    let aom_flags: Vec<String> = [
        format!("-I{}", aom_dir.display()),
        format!("-I{}", aom_dir.join("config").join(aom_config).display()),
        format!("-I{}", aom_dir.join("config").display()),
    ]
    .into_iter()
    .chain(vendor_flags.iter().filter(|f| f.as_str() != "-DHAVE_CONFIG_H").cloned())
    .chain(["-ffp-contract=off", "-w"].map(String::from))
    .collect();
    // OpenH264's encoder as Chromium's `BUILD.gn` builds it: its C++ with the
    // x86 assembly through nasm on x86-64, and C++ alone on arm64, where
    // Chromium builds none of the assembly either.
    let openh264_dir = super::pack::runtime_dir().join("vendor/openh264");
    let openh264_flags: Vec<String> = OPENH264_INCLUDES
        .iter()
        .map(|d| format!("-I{}", openh264_dir.join(d).display()))
        .chain(cxx_nothrow_flags.iter().cloned())
        .chain(["-ffp-contract=off", "-w"].map(String::from))
        .chain(x86_64.then(|| "-DX86_ASM".to_string()))
        .collect();
    // dav1d as Chromium's `BUILD.gn` builds it on each platform: its
    // configuration for the target, the assembly for x86-64 through nasm and
    // for arm64 through clang, each picked by the CPU at run time, and its
    // no-assembly configuration elsewhere.
    let apple = tc.target.as_deref().map_or(cfg!(target_os = "macos"), |t| t.contains("apple") || t.contains("macos"));
    let dav1d_config = match (x86_64, aarch64) {
        (true, _) => "x64",
        (_, true) if apple => "arm64-apple",
        (_, true) => "arm64-linux",
        _ => "generic",
    };
    let dav1d_dir = super::pack::runtime_dir().join("vendor/dav1d");
    let dav1d_flags: Vec<String> = [
        format!("-I{}", dav1d_dir.display()),
        format!("-I{}", dav1d_dir.join("include").display()),
        format!("-I{}", dav1d_dir.join("include/dav1d").display()),
        format!("-I{}", dav1d_dir.join("config").join(dav1d_config).display()),
    ]
    .into_iter()
    .chain(vendor_flags.iter().filter(|f| f.as_str() != "-DHAVE_CONFIG_H").cloned())
    .chain(["-DCONFIG_LOG=0", "-DDAV1D_API=", "-D_FILE_OFFSET_BITS=64", "-w"].map(String::from))
    .chain(linux.then(|| ["-DHAVE_PTHREAD_GETAFFINITY_NP=1", "-DHAVE_PTHREAD_SETAFFINITY_NP=1"].map(String::from)).into_iter().flatten())
    .chain(apple.then(|| ["-D_DARWIN_C_SOURCE".to_string(), "-DPREFIX".to_string()]).into_iter().flatten())
    .chain(aarch64.then(|| "-fno-align-functions".to_string()))
    .collect();
    for (i, p) in vendored.iter().enumerate() {
        let name = VENDOR_UNITS[i];
        let flags = match name {
            n if n.starts_with("vendor/opus/") => &opus_flags,
            n if n.starts_with("vendor/raylib/") || n.starts_with("vendor/raygui/") => {
                &raylib_flags
            }
            "vendor/sqlite/sqlite3.c" => &sqlite_flags,
            n if n.starts_with("vendor/zlib-ng/") => &zng_flags,
            n if n.starts_with("vendor/stb/") => &stb_flags,
            _ => &vendor_flags,
        };
        units.push(Unit::new(p, name, flags));
    }
    let vendor_dir = super::pack::runtime_dir();
    if x86 {
        for name in OPUS_X86 {
            let flags = if name.ends_with("_sse4_1.c") {
                &opus_sse41
            } else if name.ends_with("_avx2.c") || name.ends_with("pitch_avx.c") {
                &opus_avx2
            } else {
                &opus_flags
            };
            units.push(Unit::new(&vendor_dir.join(name), name, flags));
        }
    }
    if x86_64 {
        for (name, features) in ZLIB_NG_X86 {
            let flags: Vec<String> = native(&zng_flags).chain(kernel_features(tc, features)).collect();
            units.push(Unit::new(&vendor_dir.join(name), name, &flags));
        }
    }
    if aarch64 {
        for name in OPUS_ARM64 {
            units.push(Unit::new(&vendor_dir.join(name), name, &opus_flags));
        }
        for (name, features) in ZLIB_NG_ARM {
            let flags: Vec<String> = native(&zng_flags)
                .chain((!features.is_empty()).then(|| kernel_features(tc, features)).into_iter().flatten())
                .collect();
            units.push(Unit::new(&vendor_dir.join(name), name, &flags));
        }
    }
    for name in DAV1D_UNITS {
        units.push(Unit::new(&vendor_dir.join(name), name, &dav1d_flags));
    }
    if x86_64 {
        for name in DAV1D_X86 {
            units.push(Unit::new(&vendor_dir.join(name), name, &dav1d_flags));
        }
        // nasm's include paths end in a separator; `-P` is the configuration
        // every file assumes, which Chromium passes the same way.
        let config = dav1d_dir.join("config").join(dav1d_config);
        let asm: Vec<String> = ["-DPIC".to_string(), "-felf64".into(), "-P".into(), config.join("config.asm").display().to_string()]
            .into_iter()
            .chain([dav1d_dir.join("src"), config].iter().map(|d| format!("-I{}/", d.display())))
            .collect();
        for name in DAV1D_X86_ASM {
            units.push(Unit::new(&vendor_dir.join(name), name, &asm));
        }
    }
    if aarch64 {
        let native: Vec<String> = native(&dav1d_flags).collect();
        for name in DAV1D_ARM64 {
            units.push(Unit::new(&vendor_dir.join(name), name, &native));
        }
    }
    let mut vpx = |list: &[&str], flags: &[String]| {
        for name in list {
            units.push(Unit::new(&vendor_dir.join(name), name, flags));
        }
    };
    vpx(&VPX_UNITS, &vpx_flags);
    let vpx_config_unit = format!("vendor/libvpx/config/{vpx_config}/vpx_config.c");
    vpx(&[vpx_config_unit.as_str()], &vpx_flags);
    // Each kernel built for the instruction set it uses and called only where
    // the CPU has it, which `vpx_dsp_rtcd.h` decides at startup.
    let features = |set: &[&str]| -> Vec<String> { native(&vpx_flags).chain(kernel_features(tc, set)).collect() };
    if aarch64 {
        vpx(&VPX_ARM64, &vpx_flags);
        vpx(&VPX_ARM64_NEON, &vpx_flags);
        vpx(&VPX_ARM64_NEON_DOTPROD, &features(&["dotprod"]));
        vpx(&VPX_ARM64_NEON_I8MM, &features(&["i8mm"]));
        vpx(&VPX_ARM64_SVE, &features(&["dotprod", "i8mm", "sve"]));
        vpx(&VPX_ARM64_SVE2, &features(&["sve", "sve2"]));
    }
    if x86_64 {
        vpx(&VPX_X86_64, &vpx_flags);
        vpx(&VPX_X86_64_MMX, &features(&["mmx"]));
        vpx(&VPX_X86_64_SSE2, &features(&["sse2"]));
        vpx(&VPX_X86_64_SSSE3, &features(&["ssse3"]));
        vpx(&VPX_X86_64_SSE4_1, &features(&["sse4.1"]));
        vpx(&VPX_X86_64_AVX, &features(&["avx"]));
        vpx(&VPX_X86_64_AVX2, &features(&["avx", "avx2"]));
        // Linux's object format, the only x86-64 system this compiler
        // builds for. nasm's include paths end in a separator, which it joins
        // as text.
        let asm_flags: Vec<String> = ["-DPIC", "-felf64", "-DCHROMIUM"]
            .map(String::from)
            .into_iter()
            .chain([vpx_dir.clone(), vpx_dir.join("config").join(vpx_config)].iter().map(|d| format!("-I{}/", d.display())))
            .collect();
        vpx(&VPX_X86_64_ASM, &asm_flags);
    }
    let aom_kernel = |set: &[&str]| -> Vec<String> { native(&aom_flags).chain(kernel_features(tc, set)).collect() };
    let mut aom = |list: &[&str], flags: &[String]| {
        for name in list {
            units.push(Unit::new(&vendor_dir.join(name), name, flags));
        }
    };
    aom(&AOM_UNITS, &aom_flags);
    if aarch64 {
        aom(&AOM_ARM64, &aom_flags);
        aom(&AOM_ARM64_NEON, &aom_flags);
        aom(&AOM_ARM64_CRC32, &aom_kernel(&["crc"]));
        aom(&AOM_ARM64_NEON_DOTPROD, &aom_kernel(&["dotprod"]));
        aom(&AOM_ARM64_NEON_I8MM, &aom_kernel(&["dotprod", "i8mm"]));
        aom(&AOM_ARM64_SVE, &aom_kernel(&["dotprod", "i8mm", "sve"]));
        aom(&AOM_ARM64_SVE2, &aom_kernel(&["dotprod", "i8mm", "sve", "sve2"]));
    }
    if x86_64 {
        aom(&AOM_X86_64_SSE2, &aom_kernel(&["sse2"]));
        aom(&AOM_X86_64_SSE3, &aom_kernel(&["sse3"]));
        aom(&AOM_X86_64_SSSE3, &aom_kernel(&["ssse3"]));
        aom(&AOM_X86_64_SSE4_1, &aom_kernel(&["sse4.1"]));
        aom(&AOM_X86_64_SSE4_2, &aom_kernel(&["sse4.2"]));
        aom(&AOM_X86_64_AVX, &aom_kernel(&["avx"]));
        aom(&AOM_X86_64_AVX2, &aom_kernel(&["avx", "avx2"]));
        let asm_flags: Vec<String> = ["-DPIC", "-felf64", "-DCHROMIUM"]
            .map(String::from)
            .into_iter()
            .chain([aom_dir.clone(), aom_dir.join("config").join(aom_config)].iter().map(|d| format!("-I{}/", d.display())))
            .collect();
        aom(&AOM_X86_64_ASM, &asm_flags);
    }
    for name in OPENH264_UNITS {
        units.push(Unit::new(&vendor_dir.join(name), name, &openh264_flags));
    }
    if x86_64 {
        // Chromium's defines for Linux: the ABI, and every label hidden.
        let asm_flags: Vec<String> =
            ["-DPIC", "-felf64", "-DUNIX64", "-DWELS_PRIVATE_EXTERN=hidden", "-Wno-number-deprecated-hex"]
                .map(String::from)
                .into_iter()
                .chain(OPENH264_INCLUDES.iter().map(|d| format!("-I{}/", openh264_dir.join(d).display())))
                .collect();
        for name in OPENH264_X86_64_ASM {
            units.push(Unit::new(&vendor_dir.join(name), name, &asm_flags));
        }
    }
    // libjpeg-turbo as Chromium's `BUILD.gn` builds it for Blink's JPEG
    // decoder: every exported name mangled to `chromium_jpeg_*`, so a system
    // library a program also links is never the one called; the sources that
    // depend on the sample precision compiled again at 12 and 16 bits, which
    // the 8-bit core dispatches to by the file's precision; and the SIMD
    // kernels, nasm's on x86-64 and Neon intrinsics on arm64, picked by the
    // CPU at run time. The two wider builds carry no kernels, as Chromium's
    // do not. The decompressor alone: Blink never compresses.
    let jpeg_dir = super::pack::runtime_dir().join("vendor/libjpeg-turbo");
    let jpeg_simd = x86_64 || aarch64;
    let jpeg_flags = |bits: Option<&str>| -> Vec<String> {
        [format!("-I{}", jpeg_dir.display()), format!("-I{}", jpeg_dir.join("src").display())]
            .into_iter()
            .chain(vendor_flags.iter().filter(|f| f.as_str() != "-DHAVE_CONFIG_H").cloned())
            .chain(["-DMANGLE_JPEG_NAMES", "-DNO_GETENV", "-DNO_PUTENV", "-w"].map(String::from))
            .chain(bits.map(|b| format!("-DBITS_IN_JSAMPLE={b}")))
            .chain((bits.is_none() && jpeg_simd).then(|| "-DWITH_SIMD".to_string()))
            .chain((bits.is_none() && aarch64).then(|| "-DNEON_INTRINSICS".to_string()))
            .chain((bits.is_none() && x86_64).then(|| "-DUSE_CLZ_INTRINSIC".to_string()))
            .collect()
    };
    let jpeg8 = jpeg_flags(None);
    for name in JPEG_UNITS {
        units.push(Unit::new(&vendor_dir.join(name), name, &jpeg8));
    }
    for (bits, list) in [("12", &JPEG_UNITS_12[..]), ("16", &JPEG_UNITS_16[..])] {
        let flags = jpeg_flags(Some(bits));
        for name in list {
            units.push(Unit::variant(&vendor_dir.join(name), name, bits, &flags));
        }
    }
    if x86_64 {
        units.push(Unit::new(&vendor_dir.join(JPEG_X86_64_SIMD), JPEG_X86_64_SIMD, &jpeg8));
        let asm_flags: Vec<String> = ["-DPIC", "-felf64", "-D__x86_64__", "-DELF"]
            .map(String::from)
            .into_iter()
            .chain(["simd/nasm", "simd/x86_64"].iter().map(|d| format!("-I{}/", jpeg_dir.join(d).display())))
            .collect();
        for name in JPEG_X86_64_ASM {
            units.push(Unit::new(&vendor_dir.join(name), name, &asm_flags));
        }
    }
    if aarch64 {
        let neon: Vec<String> = jpeg8.iter().cloned().chain([format!("-I{}", jpeg_dir.join("simd/arm").display())]).collect();
        for name in JPEG_ARM64 {
            units.push(Unit::new(&vendor_dir.join(name), name, &neon));
        }
    }
    // `cxxshim.cc` is the one unit that must not be bitcode. Its
    // `__throw_out_of_range_fmt` is weak so that libstdc++'s real one wins
    // wherever `ada` puts that library on the line, and weak resolution
    // against an archive is something the linker does and the LTO plugin does
    // not: as bitcode the symbol is claimed before libstdc++ is consulted and
    // the link fails with a duplicate definition, which is what every URL
    // program did.
    // Nor instrumented, for a reason that follows from not being bitcode. An
    // ASan-instrumented object that is not bitcode puts its module constructor
    // in a comdat the LTO object also defines, and the linker keeps the
    // reference while discarding the definition: "defined in discarded
    // section", on every program that reaches C++. There is nothing here for a
    // sanitiser to find anyway, the whole file being `free` and `abort`.
    // ada as the rest of the C++ here is built: it reports a URL that does
    // not parse as a value rather than by throwing, so `-fno-exceptions` takes
    // nothing from it, and nothing in it asks a type its name at run time.
    // Built the way its own release does, it reached `__cxa_throw` and the
    // type-info vtables in libstdc++, and those reached the rest: a hello world
    // that never names a URL was 600 KB, nearly all of it locale facets.
    // URLPattern is left out because nothing here offers one.
    //
    // `_GLIBCXX_ASSERTIONS` is the one switch libstdc++ offers that stops
    // `std::string` being declared as instantiated inside the library, where
    // it is built with exceptions and reaches the unwinder; with it ada
    // instantiates its own, as it does every other container, and pays a
    // bounds check on each indexed read.

    let ada_flags: Vec<String> = cxx_nothrow_flags
        .iter()
        .cloned()
        .chain(["-fno-rtti", "-DADA_INCLUDE_URL_PATTERN=0", "-D_GLIBCXX_ASSERTIONS"].map(String::from))
        .collect();
    let shim_flags: Vec<String> = cxx_nothrow_flags
        .iter()
        .filter(|f| f.as_str() != "-flto" && !sanitize_flags.contains(&f.as_str()))
        .cloned()
        .collect();
    // libyuv as Chromium's `libyuv.gni` configures it for each target: NEON
    // and SVE on arm64, SME on arm64 Linux, which is where Chromium turns it
    // on, and none of the three anywhere else.
    let libyuv_flags: Vec<String> = cxx_nothrow_flags
        .iter()
        .cloned()
        .chain(["-DCHROMIUM", "-ffp-contract=fast"].map(String::from))
        .chain((!aarch64).then(|| ["-DLIBYUV_DISABLE_NEON", "-DLIBYUV_DISABLE_SVE"].map(String::from)).into_iter().flatten())
        .chain((!(aarch64 && linux)).then(|| "-DLIBYUV_DISABLE_SME".to_string()))
        .collect();
    // skcms with the transform kernels this runtime never calls left out,
    // and nothing fused, as Chromium compiles every file.
    let skcms_flags: Vec<String> = cxx_nothrow_flags
        .iter()
        .cloned()
        .chain(["-DSKCMS_DISABLE_HSW", "-DSKCMS_DISABLE_SKX", "-ffp-contract=off"].map(String::from))
        .collect();
    // fdlibm with multiplies and adds fused wherever the compiler sees one,
    // which is clang's default and so how V8 is built: on AArch64 every one
    // becomes an FMA and node answers `Math.tan(7.25)` one ulp from the
    // unfused 1.4492795301268255. x86-64's baseline has no FMA, so there the
    // two agree and the project's `off` stays.
    //
    // WebAssembly answers as AArch64 does. Its backend has no FMA and lowers
    // every multiply-add clang contracts as a multiply and an add, so the unit
    // is contracted where clang would contract it and each of those is then
    // made an exact `fma`, which wasi-libc computes in software:
    // `objects::compile_fused`. The define is what says so, and keys the
    // object apart from an unfused one.
    let wasm = tc.wasm.is_some();
    let fdlibm_flags: Vec<String> = cxx_nothrow_flags
        .iter()
        .cloned()
        .chain((aarch64 || wasm).then(|| "-ffp-contract=on".to_string()))
        .chain(wasm.then(|| FUSED.to_string()))
        .collect();
    for (i, p) in vendored_cxx.iter().enumerate() {
        let name = VENDOR_CXX_UNITS[i];
        let flags = match name {
            "cxxshim.cc" => &shim_flags,
            "vendor/fdlibm/ieee754.cc" => &fdlibm_flags,
            "vendor/ada/ada.cpp" => &ada_flags,
            n if n.starts_with("vendor/libyuv/") => &libyuv_flags,
            n if n.starts_with("vendor/skcms/") => &skcms_flags,
            _ => &cxx_nothrow_flags,
        };
        units.push(Unit::new(p, name, flags));
    }
    if aarch64 {
        // Each set with the `-march` Chromium gives it: dotprod and i8mm for
        // the NEON rows, SVE2 and SME for theirs, each row reached only
        // through the pointer libyuv chose for this CPU.
        let libyuv_kernel = |features: &[&str]| -> Vec<String> { native(&libyuv_flags).chain(kernel_features(tc, features)).collect() };
        let dir = super::pack::runtime_dir();
        let neon = libyuv_kernel(&["dotprod", "i8mm"]);
        for name in LIBYUV_NEON {
            units.push(Unit::new(&dir.join(name), name, &neon));
        }
        let sve = libyuv_kernel(&["i8mm", "sve2"]);
        for name in LIBYUV_SVE {
            units.push(Unit::new(&dir.join(name), name, &sve));
        }
        if linux {
            let sme = libyuv_kernel(&["i8mm", "sve2", "sme"]);
            for name in LIBYUV_SME {
                units.push(Unit::new(&dir.join(name), name, &sme));
            }
            // The SME support routines those rows call, compiler-rt's own,
            // hidden as compiler-rt builds them and reading `sme.c`'s word
            // for the one they were written against.
            units.push(Unit::new(&dir.join("sme.c"), "sme.c", cflags));
            let abi: Vec<String> = native(cflags)
                .chain(["-DVISIBILITY_HIDDEN", "-D__aarch64_cpu_features=tsi_aarch64_cpu_features"].map(String::from))
                .collect();
            units.push(Unit::new(&dir.join(SME_ABI), SME_ABI, &abi));
        }
    }
    for (i, p) in boringssl.iter().enumerate() {
        units.push(Unit::new(p, BORINGSSL_UNITS[i], &bssl_flags));
    }
    let target_x86_64 = match tc.target.as_deref() {
        Some(t) => t.starts_with("x86_64"),
        None => cfg!(target_arch = "x86_64"),
    };
    let target_apple = match tc.target.as_deref() {
        Some(t) => t.contains("apple") || t.contains("darwin") || t.contains("macos"),
        None => cfg!(target_os = "macos"),
    };
    for (i, p) in boringssl_asm.iter().enumerate() {
        let name = BORINGSSL_ASM[i];
        // Skip foreign-OS and foreign-architecture BoringSSL assembly files
        // rather than assembling ~100 empty translation units per build.
        if wasm {
            continue;
        }
        if name.ends_with("-win.S")
            || (name.ends_with("-apple.S") && !target_apple)
            || (name.ends_with("-linux.S") && !linux)
            || name.contains("-586-")
            || name.contains("-x86-")
            || name.contains("armv7")
            || name.contains("armv4")
            || name.contains("asm-arm.S")
            || name.contains("_arm_asm.S")
            || ((name.contains("x86_64") || name.contains("poly_rq_mul")) && !target_x86_64)
            || (name.contains("armv8") && !aarch64)
        {
            continue;
        }
        units.push(Unit::new(p, name, &bssl_asm_flags));
    }
    // One define per library, which is the whole of what ICU's own build
    // system contributes here. Each says which of the two a unit is compiling
    // into, and the headers read it to decide what is exported; a `common`
    // unit built as `i18n` links and then resolves the wrong visibility.
    let icu_common: Vec<String> =
        icu_flags.iter().cloned().chain(["-DU_COMMON_IMPLEMENTATION=1".to_string()]).collect();
    let icu_i18n: Vec<String> =
        icu_flags.iter().cloned().chain(["-DU_I18N_IMPLEMENTATION=1".to_string()]).collect();
    for (i, p) in icu.iter().enumerate() {
        let name = ICU_UNITS[i];
        // The stub is the common library's symbol, so it takes that define.
        let flags = if name.starts_with("vendor/icu/i18n/") { &icu_i18n } else { &icu_common };
        units.push(Unit::new(p, name, flags));
    }
    // The data is not here. It is sliced to the program that asked for it, so
    // it is compiled beside that program's own object rather than shared: the
    // archive is one per machine and the package is one per program.
    // Native cross builds still need a target SDL/GL SDK. Browser graphics use
    // the page's platform adapter and do not link the native window system.
    if tc.cross() && !browser {
        units.retain(|u| {
            let n = u.obj.as_str();
            !u.name.starts_with("window_") && !n.starts_with("vendor_raylib_") && !n.starts_with("vendor_raygui_")
        });
    }
    // The page's own units, which every build that is not a page leaves out.
    if !browser {
        units.retain(|u| !BROWSER_ONLY.contains(&u.name.as_str()));
    }
    // And a WebAssembly build leaves out every unit that needs what its
    // WASI has not got, which `WASM_ABSENT` and `WASIP1_ABSENT` list by
    // unit with the reason; `driver::link` refuses a program that reaches
    // one by the name of the surface, before anything is compiled.
    // BoringSSL's assembly is every one of its files guarding itself on an
    // architecture that is not this one, so it would be 123 empty objects.
    if let Some(w) = &tc.wasm {
        units.retain(|u| !wasm_absent(&u.name, w) && u.kind() != "boringssl-asm");
    }

    // Source-location macros and debug paths must agree when an unchanged
    // partition is reused from a different extraction of the runtime pack.
    // nasm reads no such flag; it is run from the runtime's root instead.
    let mapping = source_prefix_map(&super::pack::runtime_dir());
    for unit in units.iter_mut().filter(|u| !u.asm) {
        unit.flags.push(mapping.clone());
    }
    units
}

/// A kernel's flags without `-flto`. A kernel is reached only through the
/// pointer its library's dispatch chose at startup, so the link has nothing
/// to inline it into, and as bitcode its features were the link's to lose:
/// the code generator there assembles inline assembly under the module's
/// features rather than the function's, which an i8mm kernel's does not
/// survive.
fn native(flags: &[String]) -> impl Iterator<Item = String> + '_ {
    flags.iter().filter(|f| f.as_str() != "-flto").cloned()
}

/// What lets one file use instruction set `features` beyond the rest of the
/// program, which a kernel called only where the CPU has them needs.
///
/// For clang, named to cc1 rather than as `-mavx2`: a program's
/// `--target-features=-avx2` reaches cc1 the same way, after anything the
/// driver made of an `-m` flag, and would win, where these are the features
/// the file is for whatever the program runs on. zig's driver appends the
/// target CPU's whole feature list after whatever cc1 was given, which takes
/// them back off, and an SVE kernel then fails to compile or, as bitcode,
/// fails in the link's code generator; the spelling it honours is its own
/// `-mcpu`, the base the rest of the program is built for with the features
/// added, which is `-march=armv8.2-a+sve` in Chromium's build.
fn kernel_features(tc: &Toolchain, features: &[&str]) -> Vec<String> {
    let Some(target) = tc.target.as_deref().filter(|_| tc.wasm.is_none()) else {
        return features
            .iter()
            .flat_map(|f| ["-Xclang".to_string(), "-target-feature".into(), "-Xclang".into(), format!("+{f}")])
            .collect();
    };
    let base = if target.starts_with("x86_64") { "x86_64_v2" } else { "generic" };
    let added: String = features.iter().map(|f| format!("+{}", f.replace('.', "_"))).collect();
    vec![format!("-mcpu={base}{added}")]
}

/// Whether a unit is left out of a WebAssembly build for `w`.
pub fn wasm_absent(name: &str, w: &Wasm) -> bool {
    wasm_absent_units(w).any(|(u, _)| u == name)
        || wasm_absent_vendor(w).any(|dir| name.starts_with(dir))
}

/// The runtime units a WebAssembly build for `w` leaves out, each with why.
///
/// What no WASI has, and what preview 1 has not.
pub fn wasm_absent_units(w: &Wasm) -> impl Iterator<Item = (&'static str, &'static str)> {
    let gfx: &[(&str, &str)] = if w.browser { &[] } else { WASI_ABSENT_GFX };
    let sockets: &[(&str, &str)] = if w.sockets() {
        &[]
    } else if w.browser {
        BROWSER_ABSENT
    } else {
        WASIP1_ABSENT
    };
    let threads: &[(&str, &str)] = if w.threads { &[] } else { WASM_ABSENT_UNTHREADED };
    WASM_ABSENT.iter().chain(gfx).chain(sockets).chain(threads).copied()
}

/// The vendored directories that go with them.
pub fn wasm_absent_vendor(w: &Wasm) -> impl Iterator<Item = &'static str> {
    let terminal: &[&str] = if w.browser { BROWSER_ABSENT_VENDOR } else { WASM_ABSENT_VENDOR };
    let sockets: &[&str] = if w.sockets() { &[] } else { WASIP1_ABSENT_VENDOR };
    terminal.iter().chain(sockets).copied()
}

/// The runtime units every WebAssembly build leaves out, each with why.
///
/// `driver::link` reads the reason back to a program: an `import` of one
/// of these under `--target wasm32-wasip1` is refused by name rather than
/// left to the linker, which would say it as a page of undefined symbols.
///
/// WASI has files, clocks, random bytes, arguments, the environment and
/// standard streams, and from preview 2 sockets. It has no `fork`, no
/// signals, no terminal, and no threads outside the threaded triple. So
/// everything below is one of those, or a library that is.
pub const WASM_ABSENT: &[(&str, &str)] = &[
    ("window_sdl.c", "native SDL windows are not available in WebAssembly"),
    ("child.c", "`node:child_process`: WASI has no `fork` and no `posix_spawn`"),
    ("fswatch.c", "`fs.watch`: WASI has no file notification interface"),
    ("pty.c", "a pseudo-terminal: WASI has no terminal"),
    ("tui.c", "`tsllvm:tui`: WASI has no terminal to put in raw mode"),
    ("ffi.c", "`node:ffi`: a WebAssembly module opens no shared library"),
    ("napi.c", "a Node-API addon: it is native code, and this build is not"),
    ("napi_todo.c", "a Node-API addon: it is native code, and this build is not"),
    ("napi_async.c", "a Node-API addon: it is native code, and this build is not"),
    ("wasm.c", "a WebAssembly module inside a WebAssembly build: not built yet"),
    ("wasi.c", "`node:wasi` inside a WebAssembly build: not built yet"),
    ("wasi1.c", "`node:wasi` inside a WebAssembly build: not built yet"),
    ("wasi2.c", "`node:wasi` inside a WebAssembly build: not built yet"),
    ("wasi3.c", "`node:wasi` inside a WebAssembly build: not built yet"),
    ("wasi3_http.c", "`node:wasi` inside a WebAssembly build: not built yet"),
    ("wasi3_send.c", "`node:wasi` inside a WebAssembly build: not built yet"),
    // A page has Web Audio of its own, which is what a page build will bind
    // to, and a WASI host has no device; until the first is built both are
    // refused by name rather than half there.
    ("audio.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_data.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_param.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_nodes.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_wave.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_reverb.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_decode.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_aac.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_hrtf.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_device.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("audio_worklet.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("media.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("hardware.c", "Web hardware APIs in a WebAssembly build: not built yet; in a page they will use the browser's own"),
    ("codec_audio.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("codec_audio_encode.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("sinc.c", "Web Audio in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("video_frame.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("video_color.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("codec_video.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("codec_video_encode.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("h264_parse.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("h264_decode.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("vaapi.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("image_decode.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("image_jpeg.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("image_color.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("image_png.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
    ("video_convert.c", "WebCodecs in a WebAssembly build: not built yet; in a page it will be the page's own"),
];

/// The units a WASI build leaves out and a browser build carries: raylib
/// wants a driver and a window system, which a WASI runtime has neither of
/// and a page has both of, WebGL and the canvas.
pub const WASI_ABSENT_GFX: &[(&str, &str)] = &[
    ("window_api.c", "`tsllvm:window`: WASI has no window host"),
    ("window_gamepad.c", "`navigator.getGamepads`: WASI has no window host to read a pad through"),
    ("webgpu.c", "`tsllvm:webgpu`: WASI has no GPU host"),
    ("webgpu_surface.c", "`tsllvm:webgpu`: WASI has no GPU host"),
    ("canvas.c", "`tsllvm:canvas`: WASI has no GPU host to draw through"),
    ("webgpu_web.c", "`tsllvm:webgpu`: WASI has no GPU host"),
    ("gfx.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_core.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_shapes.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_textures.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_text.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_models.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_audio.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_gl.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
    ("gfx_gui.c", "`tsllvm:raylib`: raylib's web platform is Emscripten's, a browser supplying WebGL and the frame loop, and this build is WASI"),
];

/// The units a preview 1 build leaves out on top of those: everything over
/// a socket.
///
/// Preview 1 has a socket only where the host handed one in already
/// accepted, and no `connect`, no `listen` and no resolver; preview 2 has
/// `wasi:sockets` with all three, so `wasm32-wasip2` carries every one of
/// these.
pub const WASIP1_ABSENT: &[(&str, &str)] = &[
    ("net.c", "`node:net`: WASI preview 1 has no `connect` and no `listen`; `wasm32-wasip2` has both"),
    ("stream_wrap.c", "`node:net`'s socket handle: WASI preview 1 has no `connect` and no `listen`; `wasm32-wasip2` has both"),
    ("http_parser.c", "`node:http`'s parser: WASI preview 1 has no socket for a message to arrive on; `wasm32-wasip2` has one"),
    ("dgram.c", "`node:dgram`: WASI preview 1 has no UDP socket; `wasm32-wasip2` has one"),
    ("dns.c", "`node:dns`: WASI preview 1 has no resolver and no socket to ask one; `wasm32-wasip2` has both"),
    ("tls.c", "`node:tls`: WASI preview 1 has no socket for it to be a transform on; `wasm32-wasip2` has one"),
    ("http.c", "`node:http`: WASI preview 1 has no `listen`; `wasm32-wasip2` has it"),
    ("httpc.c", "`fetch`: WASI preview 1 has no `connect`; `wasm32-wasip2` has it"),
    ("http2.c", "`node:http2`: WASI preview 1 has no socket; `wasm32-wasip2` has one"),
    ("quic.c", "`node:quic`: WASI preview 1 has no UDP socket; `wasm32-wasip2` has one"),
    ("ws.c", "`WebSocket`: WASI preview 1 has no socket; `wasm32-wasip2` has one"),
    ("pg.c", "`tsllvm:sql`: WASI preview 1 has no socket; `wasm32-wasip2` has one"),
];

/// The same units a page leaves out, with what a page has instead.
///
/// A page opens no socket at all, so the sentence a WASI build gets would be
/// the wrong reason there; and two of these a page answers another way, which
/// is what the second half of each line says. `fetch` is built over the
/// page's own (`BROWSER_ONLY`), so `httpc.c` is here as the native client it
/// stands in for.
pub const BROWSER_ABSENT: &[(&str, &str)] = &[
    ("net.c", "`node:net`: a page opens no socket, and nothing in a browser lets it"),
    ("stream_wrap.c", "`node:net`'s socket handle: a page opens no socket, and nothing in a browser lets it"),
    ("http_parser.c", "`node:http`'s parser: a page opens no socket for a message to arrive on"),
    ("dgram.c", "`node:dgram`: a page opens no socket, and there is no UDP in a browser at all"),
    ("dns.c", "`node:dns`: a page resolves no names; a URL handed to `fetch` is the browser's to resolve"),
    ("tls.c", "`node:tls`: a page opens no socket for it to be a transform on; `https` in a URL is the browser's own"),
    ("http.c", "`serve`: a page listens for nothing"),
    ("httpc.c", "`fetch`'s native client: a page opens no socket, and `fetch` there is the page's own"),
    ("http2.c", "`node:http2`: a page opens no socket; the browser speaks HTTP/2 for `fetch` itself"),
    ("quic.c", "`node:quic`: a page opens no UDP socket; the browser speaks HTTP/3 for `fetch` itself"),
    ("ws.c", "`WebSocketServer`: a page listens for nothing; `WebSocket` there is the page's own"),
    ("pg.c", "`tsllvm:sql`: a page opens no socket, so there is no server to reach"),
];

/// The units only a page carries.
///
/// `fetch` in a page is the page's own, which is a different implementation
/// and not a missing one: `httpc.c` is absent under the target and this
/// answers the two entry points it would have. `driver::wasm_refusal` reads
/// what a unit here defines and takes those names back off the absent list,
/// so a program that fetches is refused under preview 1 and built here.
pub const BROWSER_ONLY: &[&str] = &["fetch_web.c", "ws_web.c", "dom.c", "dom_api.c", "webgpu_web.c"];

/// The vendored directories no WASI build carries.
pub const WASM_ABSENT_VENDOR: &[&str] = &[
    "vendor/raylib/", "vendor/raygui/", "vendor/termbox2/", "vendor/pffft/", "vendor/dr_libs/", "vendor/stb/", "vendor/opus/",
    "vendor/libyuv/", "vendor/skcms/", "vendor/libvpx/", "vendor/dav1d/", "vendor/libaom/", "vendor/openh264/",
    "vendor/libjpeg-turbo/",
];

/// The ones a browser build leaves out too: a page has no terminal, and Web
/// Audio's transforms and decoders go with the engine, which a page build
/// does not carry.
pub const BROWSER_ABSENT_VENDOR: &[&str] = &[
    "vendor/termbox2/", "vendor/pffft/", "vendor/dr_libs/", "vendor/stb/", "vendor/opus/", "vendor/libyuv/", "vendor/skcms/",
    "vendor/libvpx/", "vendor/dav1d/", "vendor/libaom/", "vendor/openh264/", "vendor/libjpeg-turbo/",
];

/// The ones only the socket units read.
pub const WASIP1_ABSENT_VENDOR: &[&str] = &["vendor/nghttp2/", "vendor/ngtcp2/", "vendor/nghttp3/", "vendor/picohttpparser/"];

/// The units a build without threads leaves out: the two that start one.
/// `wasm32-wasip1-threads` has `pthread_create` over `wasi:thread-spawn`
/// and a shared memory, and carries both.
pub const WASM_ABSENT_UNTHREADED: &[(&str, &str)] = &[
    ("worker.c", "`node:worker_threads`: this build carries no threads; `wasm32-wasip1-threads` does"),
    ("parallel.c", "`tsllvm:parallel`: this build carries no threads; `wasm32-wasip1-threads` does"),
];

pub(super) fn source_prefix_map(root: &Path) -> String {
    format!("-ffile-prefix-map={}=/tsllvm/runtime", root.display())
}

/// The runtime's translation units, in the order a reader should meet them.
///
/// `core` holds the counts and the allocator every other one calls into, so it
/// is compiled with the program rather than prebuilt: `-flto` is what lets a
/// dup and a drop inline into the code the emitter wrote, and that only works
/// while the runtime is bitcode at link time.
pub const RUNTIME_UNITS: [&str; 130] = [
    "webgpu.c", "webgpu_surface.c", "webgpu_web.c", "canvas.c",
    // Web Audio. `audio.c` is the engine and owns the loop; the samples, the
    // timeline, the processors and the periodic waves are units of their own
    // so a program that only makes an `AudioBuffer` links none of the engine,
    // and the device is one so an offline render links no SDL.
    "audio.c", "audio_data.c", "audio_param.c", "audio_nodes.c", "audio_wave.c", "audio_reverb.c",
    "audio_decode.c", "audio_aac.c", "audio_hrtf.c", "audio_device.c", "audio_worklet.c",
    // The media surfaces. `media.c` is the counted handle they share and each
    // codec is a unit of its own, so a program decoding audio links no video.
    "media.c", "codec_audio.c", "codec_audio_encode.c",
    // A `VideoFrame`'s copies, and Skia's draw of one into RGB, which the
    // 2D context's `drawImage` of a frame is too.
    "video_frame.c", "video_color.c", "codec_video.c",
    // Chrome's `VpxVideoEncoder`, `Av1VideoEncoder` and
    // `OpenH264VideoEncoder`, the converter from Annex B the last writes
    // through, and the `VideoFrameConverter` in front of all three.
    "codec_video_encode.c", "h264_avc.c", "video_convert.c",
    // H.264 decoded on the machine's own decoder: Chrome's `H264Parser`,
    // its `H264Decoder` and the VA-API delegate that drives the hardware.
    "h264_parse.c", "h264_decode.c", "vaapi.c",
    // `ImageDecoder`: Blink's `ImageDecoderCore` and each format's decoder.
    "image_decode.c", "image_color.c", "image_jpeg.c", "image_png.c",
    // `process.on` for a signal and for `exit`.
    "procsig.c",
    // `media::SincResampler`, which `decodeAudioData` and the Opus encoder
    // both resample through.
    "sinc.c",
    "core.c", "fallback.c", "cycle.c", "atomics.c", "text.c", "symbol.c", "encoding.c", "collections.c", "bytes.c", "arraybuffer.c",
    "bigint.c", "buffer.c", "blob.c", "formdata.c", "except.c", "personality.c", "crypto.c", "subtle.c", "tls.c", "zlib.c", "http2.c",
    "poll.c", "pool.c", "sys.c", "os.c", "path.c", "fs.c", "fswatch.c", "addr.c", "emitter.c", "event.c", "net.c", "dgram.c", "dns.c", "stream.c", "message.c", "http.c", "httpc.c", "fetch_web.c", "dom.c", "dom_api.c", "ws.c", "ws_web.c",
    "url.c", "json.c", "order.c", "async.c", "frame.c", "math.c", "date.c", "inspect.c", "hardware.c", "table.c", "fds.c",
    "regex.c", "regexp.c", "readline.c", "wasm.c", "wasi.c", "wasi1.c", "wasi2.c", "wasi3.c", "wasi3_http.c", "wasi3_send.c", "tui.c", "pty.c", "assert.c",
    // `fs.glob`, its two siblings and `path.matchesGlob`: minimatch and node's
    // walk over it. Its own unit because a segment that is not a plain string
    // is a regular expression, so this names the `RegExp` engine, and `fs.c`
    // naming it would link that into every program that opens a file.
    "glob.c",
    // The structured clone's runtime half: the memo, and the three array
    // shapes. Its own unit because `structuredClone` is a global a program
    // with no threads in it calls, so it cannot live beside `postMessage`,
    // and because a program that calls neither should link neither.
    "clone.c",
    // `node:worker_threads`. A worker is a `pthread` running an entry point
    // this binary already has, with a loop of its own and the completion queue
    // that already existed between two loops as the port between them.
    "worker.c",
    // `tsllvm:parallel`. Its own unit because nothing in it may carry
    // `Flag::LOOP`: a `parMap` returns with every slice finished, so a program
    // that writes one must not gain an event loop it would otherwise not have.
    "parallel.c",
    // `tsllvm:sql`, which is postgres over protocol version 3 on the socket
    // this project already has. `NEXT-POSTGRES.md` measures why it is not
    // libpq, and it is not that libpq is slow.
    "pg.c",
    // `Intl`, which is ICU4C bound directly: `vendor/icu/` is the library and
    // this is the binding over it. Its own unit because a program that never
    // writes `Intl` should take neither the wrappers nor, through them, the
    // 31.6 MB data package the archive holds beside them.
    "intl.c",
    // `node:sqlite`, over the amalgamation in `vendor/sqlite/`. What is here is
    // opening a connection, stepping a statement and reading one cell; a result
    // row never crosses this boundary as a row, because the column list is
    // known before the program runs and the reads are emitted.
    "sqlite.c",
    // `node:ffi`. Three calls and no marshalling: what a foreign call costs is
    // the instruction the emitter wrote through the address this resolved.
    "ffi.c",
    // Node-API. Its own unit because it is two things nothing else here wants:
    // an object model on the addon's side of the boundary, and the `napi_*`
    // symbols a published addon resolves against this program. A program that
    // imports no `.node` file reaches none of it.
    //
    // `napi_todo.c` is the rest of that surface, generated from the headers by
    // `benchmarks/napi/gen-todo.py` and refusing by name. It is not padding: an
    // addon that imports a symbol rather than resolving it with `dlsym` does
    // not link without one, and `swc` imports 45 while calling 6.
    "napi.c", "napi_todo.c",
    // Node-API's asynchronous half, which is a unit of its own for one reason:
    // `LOOP` is a property of the unit rather than of the helper, so a promise
    // helper in `napi.c` would mark every conversion beside it and any program
    // calling an addon would drain the loop. That is 105 KB against 409 on
    // `benchmarks/napi/addon.ts`.
    "napi_async.c",
    // Public C/C++ Native Package SDK (`<tsllvm.h>`): synchronous core in
    // `sdk.c` and event-loop/threadpool helpers in `sdk_async.c` so programs
    // linking synchronous native packages pull zero event-loop code.
    "sdk.c", "sdk_async.c",
    // `node:child_process`'s synchronous half. Its own unit because it is on
    // no other program's path: nothing else here spawns, and `posix_spawn`,
    // `waitpid` and a poll over three descriptors belong nowhere near the
    // file layer that would otherwise have carried them.
    "child.c",
    // node's `stream_wrap`, `tcp_wrap` and `pipe_wrap`: a descriptor read and
    // written by callbacks, which `net.Socket` and a child's standard streams
    // are a `Duplex` over. Its own unit because it is the handle and nothing
    // else, the stream being TypeScript under `lib/`.
    "stream_wrap.c",
    // node's `HTTPParser` over picohttpparser, which `node:http` reads every
    // request and response with. A handle and nothing else, the messages
    // being TypeScript under `lib/`.
    "http_parser.c",
    // node's QUIC binding over ngtcp2 and nghttp3, which `node:quic` and its
    // HTTP/3 are TypeScript over: an endpoint's UDP socket, the sessions on
    // it and their timers.
    "quic.c",
    // `perf_hooks.monitorEventLoopDelay`'s histogram: HdrHistogram's buckets
    // and the timer that fills them. Its own unit because it leaves that timer
    // on the loop, and `LOOP` is a property of the unit: beside the clocks in
    // `sys.c` it would have every program that reads one drain a loop.
    "histogram.c",
    // `tsllvm:raylib`. One unit per capability, all six generated from `raylib.h`
    // by `runtime/vendor/raylib/genshim.py`, with the hand-written half in
    // front of them: 568 wrappers nobody should read and 23 that had to be
    // written.
    "window_sdl.c", "window_api.c", "window_gamepad.c", "gfx.c", "gfx_core.c", "gfx_shapes.c", "gfx_textures.c", "gfx_text.c",
    "gfx_models.c", "gfx_audio.c",
    // rlgl, raylib's own OpenGL abstraction, and raygui, its immediate-mode
    // UI. Both are libraries raylib ships beside itself and both are bound by
    // the same generator from the same parse.
    "gfx_gl.c", "gfx_gui.c",
];

/// The vendored ones, which are somebody else's code and are compiled without
/// this project's warning set.
///
/// `-Werror` over generated C reports things nobody here can act on, and
/// turning a single warning off for everyone to accommodate it would be worse.
/// The standard, the optimisation level and `-flto` are still the same, so the
/// object is the same kind of object every other unit produces.
/// libyuv's NEON rows, and the SVE and SME ones Chromium builds beside them
/// on arm64.
pub const LIBYUV_NEON: [&str; 3] = [
    "vendor/libyuv/source/rotate_neon64.cc",
    "vendor/libyuv/source/row_neon64.cc",
    "vendor/libyuv/source/scale_neon64.cc",
];
/// compiler-rt's SME support routines, which libyuv's SME rows call.
pub const SME_ABI: &str = "vendor/compiler-rt/lib/builtins/aarch64/sme-abi.S";
pub const LIBYUV_SVE: [&str; 1] = ["vendor/libyuv/source/row_sve.cc"];
pub const LIBYUV_SME: [&str; 3] = [
    "vendor/libyuv/source/rotate_sme.cc",
    "vendor/libyuv/source/row_sme.cc",
    "vendor/libyuv/source/scale_sme.cc",
];

/// What every zlib-ng file is told on x86-64, upstream's CMake answers for a
/// compiler that has every one of these.
pub const ZLIB_NG_X86_DEFINES: &[&str] = &[
    "-DWITH_OPTIM", "-DX86_FEATURES", "-DHAVE_CPUID_GNU", "-DX86_HAVE_XSAVE_INTRIN", "-DX86_SSE2",
    "-DX86_SSSE3", "-DX86_SSE41", "-DX86_SSE42", "-DX86_PCLMULQDQ_CRC", "-DX86_AVX2", "-DX86_AVX2VNNI",
    "-DX86_AVX512", "-DX86_AVX512VNNI", "-DX86_VPCLMULQDQ_AVX2", "-DX86_VPCLMULQDQ_AVX512",
];

/// What every zlib-ng file is told on arm64.
///
/// The kernels below exist and are chosen by what the CPU reports on first
/// use, and the portable ones are built beside them, because the match finder
/// stays portable.
pub const ZLIB_NG_ARM_DEFINES: &[&str] = &[
    "-DWITH_OPTIM", "-DARM_FEATURES", "-DARM_NEON", "-DARM_NEON_HASLD4", "-DARM_CRC32",
    "-DARM_PMULL_EOR3", "-DARM_NEON_DOTPROD", "-DCOMPARE256_FALLBACK", "-DSLIDE_HASH_FALLBACK",
    "-DCRC32_BRAID_FALLBACK",
];

/// zlib-ng's arm64 kernels with the features each is built for.
///
/// Upstream's CMake flags. Not `compare256_neon.c`: its match finder is slower
/// than the portable one on Apple's cores, measured in `runtime/vendor/NOTICE`.
pub const ZLIB_NG_ARM: [(&str, &[&str]); 7] = [
    ("vendor/zlib-ng/arch/arm/arm_features.c", &[]),
    ("vendor/zlib-ng/arch/arm/adler32_neon.c", &[]),
    ("vendor/zlib-ng/arch/arm/adler32_neon_dotprod.c", &["dotprod"]),
    ("vendor/zlib-ng/arch/arm/chunkset_neon.c", &[]),
    ("vendor/zlib-ng/arch/arm/crc32_armv8.c", &["crc"]),
    ("vendor/zlib-ng/arch/arm/crc32_armv8_pmull_eor3.c", &["crc", "aes", "sha3"]),
    ("vendor/zlib-ng/arch/arm/slide_hash_neon.c", &[]),
];

const AVX512: &[&str] = &["avx512f", "avx512dq", "avx512bw", "avx512vl", "bmi", "bmi2"];

/// zlib-ng's x86 kernels, each with the instruction set its file is built for,
/// as upstream's CMake lists them.
pub const ZLIB_NG_X86: [(&str, &[&str]); 21] = [
    ("vendor/zlib-ng/arch/x86/x86_features.c", &["xsave"]),
    ("vendor/zlib-ng/arch/x86/chunkset_sse2.c", &["sse2"]),
    ("vendor/zlib-ng/arch/x86/compare256_sse2.c", &["sse2"]),
    ("vendor/zlib-ng/arch/x86/crc32_chorba_sse2.c", &["sse2"]),
    ("vendor/zlib-ng/arch/x86/slide_hash_sse2.c", &["sse2"]),
    ("vendor/zlib-ng/arch/x86/adler32_ssse3.c", &["ssse3"]),
    ("vendor/zlib-ng/arch/x86/chunkset_ssse3.c", &["ssse3"]),
    ("vendor/zlib-ng/arch/x86/crc32_chorba_sse41.c", &["sse4.1"]),
    ("vendor/zlib-ng/arch/x86/adler32_sse42.c", &["sse4.2"]),
    ("vendor/zlib-ng/arch/x86/crc32_pclmulqdq.c", &["sse4.2", "pclmul"]),
    ("vendor/zlib-ng/arch/x86/slide_hash_avx2.c", &["avx2", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/chunkset_avx2.c", &["avx2", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/compare256_avx2.c", &["avx2", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/adler32_avx2.c", &["avx2", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/adler32_avx2_vnni.c", &["avx2", "avxvnni", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/adler32_avx512.c", AVX512),
    ("vendor/zlib-ng/arch/x86/chunkset_avx512.c", AVX512),
    ("vendor/zlib-ng/arch/x86/compare256_avx512.c", AVX512),
    ("vendor/zlib-ng/arch/x86/adler32_avx512_vnni.c", &["avx512f", "avx512dq", "avx512bw", "avx512vl", "avx512vnni", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/crc32_vpclmulqdq_avx2.c", &["pclmul", "vpclmulqdq", "avx2", "bmi", "bmi2"]),
    ("vendor/zlib-ng/arch/x86/crc32_vpclmulqdq_avx512.c", &["pclmul", "vpclmulqdq", "avx512f", "avx512dq", "avx512bw", "avx512vl", "bmi", "bmi2"]),
];

/// libopus's x86 kernels and the dispatch that picks among them, which an
/// x86 build compiles and nothing else can.
pub const OPUS_X86: [&str; 15] = [
    "vendor/opus/celt/x86/celt_lpc_sse4_1.c",
    "vendor/opus/celt/x86/pitch_avx.c",
    "vendor/opus/celt/x86/pitch_sse.c",
    "vendor/opus/celt/x86/pitch_sse2.c",
    "vendor/opus/celt/x86/pitch_sse4_1.c",
    "vendor/opus/celt/x86/vq_sse2.c",
    "vendor/opus/celt/x86/x86_celt_map.c",
    "vendor/opus/celt/x86/x86cpu.c",
    "vendor/opus/silk/x86/x86_silk_map.c",
    "vendor/opus/silk/x86/NSQ_del_dec_sse4_1.c",
    "vendor/opus/silk/x86/NSQ_sse4_1.c",
    "vendor/opus/silk/x86/VAD_sse4_1.c",
    "vendor/opus/silk/x86/VQ_WMat_EC_sse4_1.c",
    "vendor/opus/silk/x86/NSQ_del_dec_avx2.c",
    "vendor/opus/silk/float/x86/inner_product_FLP_avx2.c",
];

/// Its NEON ones, which Chromium presumes an arm64 CPU has rather than asks.
pub const OPUS_ARM64: [&str; 6] = [
    "vendor/opus/celt/arm/celt_neon_intr.c",
    "vendor/opus/celt/arm/pitch_neon_intr.c",
    "vendor/opus/silk/arm/LPC_inv_pred_gain_neon_intr.c",
    "vendor/opus/silk/arm/NSQ_del_dec_neon_intr.c",
    "vendor/opus/silk/arm/NSQ_neon.c",
    "vendor/opus/silk/arm/biquad_alt_neon_intr.c",
];

/// libaom's encoder, which every target compiles.
pub const AOM_UNITS: [&str; 129] = [
    "vendor/libaom/aom/src/aom_codec.c",
    "vendor/libaom/aom/src/aom_encoder.c",
    "vendor/libaom/aom/src/aom_image.c",
    "vendor/libaom/aom/src/aom_integer.c",
    "vendor/libaom/aom_dsp/aom_convolve.c",
    "vendor/libaom/aom_dsp/aom_dsp_rtcd.c",
    "vendor/libaom/aom_dsp/avg.c",
    "vendor/libaom/aom_dsp/bitreader_buffer.c",
    "vendor/libaom/aom_dsp/bitwriter.c",
    "vendor/libaom/aom_dsp/bitwriter_buffer.c",
    "vendor/libaom/aom_dsp/blend_a64_hmask.c",
    "vendor/libaom/aom_dsp/blend_a64_mask.c",
    "vendor/libaom/aom_dsp/blend_a64_vmask.c",
    "vendor/libaom/aom_dsp/blk_sse_sum.c",
    "vendor/libaom/aom_dsp/entcode.c",
    "vendor/libaom/aom_dsp/entenc.c",
    "vendor/libaom/aom_dsp/fft.c",
    "vendor/libaom/aom_dsp/fwd_txfm.c",
    "vendor/libaom/aom_dsp/intrapred.c",
    "vendor/libaom/aom_dsp/loopfilter.c",
    "vendor/libaom/aom_dsp/odintrin.c",
    "vendor/libaom/aom_dsp/psnr.c",
    "vendor/libaom/aom_dsp/quantize.c",
    "vendor/libaom/aom_dsp/sad.c",
    "vendor/libaom/aom_dsp/sad_av1.c",
    "vendor/libaom/aom_dsp/sse.c",
    "vendor/libaom/aom_dsp/ssim.c",
    "vendor/libaom/aom_dsp/subtract.c",
    "vendor/libaom/aom_dsp/sum_squares.c",
    "vendor/libaom/aom_dsp/variance.c",
    "vendor/libaom/aom_mem/aom_mem.c",
    "vendor/libaom/aom_scale/aom_scale_rtcd.c",
    "vendor/libaom/aom_scale/generic/yv12config.c",
    "vendor/libaom/aom_scale/generic/yv12extend.c",
    "vendor/libaom/aom_util/aom_thread.c",
    "vendor/libaom/av1/arg_defs.c",
    "vendor/libaom/av1/av1_cx_iface.c",
    "vendor/libaom/av1/common/alloccommon.c",
    "vendor/libaom/av1/common/av1_inv_txfm1d.c",
    "vendor/libaom/av1/common/av1_inv_txfm2d.c",
    "vendor/libaom/av1/common/av1_loopfilter.c",
    "vendor/libaom/av1/common/av1_rtcd.c",
    "vendor/libaom/av1/common/av1_txfm.c",
    "vendor/libaom/av1/common/blockd.c",
    "vendor/libaom/av1/common/cdef.c",
    "vendor/libaom/av1/common/cdef_block.c",
    "vendor/libaom/av1/common/common_data.c",
    "vendor/libaom/av1/common/convolve.c",
    "vendor/libaom/av1/common/debugmodes.c",
    "vendor/libaom/av1/common/entropy.c",
    "vendor/libaom/av1/common/entropymode.c",
    "vendor/libaom/av1/common/entropymv.c",
    "vendor/libaom/av1/common/frame_buffers.c",
    "vendor/libaom/av1/common/idct.c",
    "vendor/libaom/av1/common/mvref_common.c",
    "vendor/libaom/av1/common/obu_util.c",
    "vendor/libaom/av1/common/pred_common.c",
    "vendor/libaom/av1/common/quant_common.c",
    "vendor/libaom/av1/common/reconinter.c",
    "vendor/libaom/av1/common/reconintra.c",
    "vendor/libaom/av1/common/resize.c",
    "vendor/libaom/av1/common/scale.c",
    "vendor/libaom/av1/common/scan.c",
    "vendor/libaom/av1/common/seg_common.c",
    "vendor/libaom/av1/common/thread_common.c",
    "vendor/libaom/av1/common/tile_common.c",
    "vendor/libaom/av1/common/timing.c",
    "vendor/libaom/av1/common/txb_common.c",
    "vendor/libaom/av1/encoder/allintra_vis.c",
    "vendor/libaom/av1/encoder/aq_complexity.c",
    "vendor/libaom/av1/encoder/aq_cyclicrefresh.c",
    "vendor/libaom/av1/encoder/aq_variance.c",
    "vendor/libaom/av1/encoder/av1_ext_ratectrl.c",
    "vendor/libaom/av1/encoder/av1_fwd_txfm1d.c",
    "vendor/libaom/av1/encoder/av1_fwd_txfm2d.c",
    "vendor/libaom/av1/encoder/av1_noise_estimate.c",
    "vendor/libaom/av1/encoder/av1_quantize.c",
    "vendor/libaom/av1/encoder/bitstream.c",
    "vendor/libaom/av1/encoder/compound_type.c",
    "vendor/libaom/av1/encoder/context_tree.c",
    "vendor/libaom/av1/encoder/cost.c",
    "vendor/libaom/av1/encoder/dwt.c",
    "vendor/libaom/av1/encoder/encode_strategy.c",
    "vendor/libaom/av1/encoder/encodeframe.c",
    "vendor/libaom/av1/encoder/encodeframe_utils.c",
    "vendor/libaom/av1/encoder/encodemb.c",
    "vendor/libaom/av1/encoder/encodemv.c",
    "vendor/libaom/av1/encoder/encoder.c",
    "vendor/libaom/av1/encoder/encoder_utils.c",
    "vendor/libaom/av1/encoder/encodetxb.c",
    "vendor/libaom/av1/encoder/ethread.c",
    "vendor/libaom/av1/encoder/extend.c",
    "vendor/libaom/av1/encoder/external_partition.c",
    "vendor/libaom/av1/encoder/hash.c",
    "vendor/libaom/av1/encoder/hash_motion.c",
    "vendor/libaom/av1/encoder/hybrid_fwd_txfm.c",
    "vendor/libaom/av1/encoder/interp_search.c",
    "vendor/libaom/av1/encoder/intra_mode_search.c",
    "vendor/libaom/av1/encoder/level.c",
    "vendor/libaom/av1/encoder/lookahead.c",
    "vendor/libaom/av1/encoder/mcomp.c",
    "vendor/libaom/av1/encoder/ml.c",
    "vendor/libaom/av1/encoder/motion_search_facade.c",
    "vendor/libaom/av1/encoder/mv_prec.c",
    "vendor/libaom/av1/encoder/nonrd_opt.c",
    "vendor/libaom/av1/encoder/nonrd_pickmode.c",
    "vendor/libaom/av1/encoder/palette.c",
    "vendor/libaom/av1/encoder/partition_search.c",
    "vendor/libaom/av1/encoder/partition_strategy.c",
    "vendor/libaom/av1/encoder/pickcdef.c",
    "vendor/libaom/av1/encoder/picklpf.c",
    "vendor/libaom/av1/encoder/ratectrl.c",
    "vendor/libaom/av1/encoder/rd.c",
    "vendor/libaom/av1/encoder/rdopt.c",
    "vendor/libaom/av1/encoder/reconinter_enc.c",
    "vendor/libaom/av1/encoder/segmentation.c",
    "vendor/libaom/av1/encoder/speed_features.c",
    "vendor/libaom/av1/encoder/superres_scale.c",
    "vendor/libaom/av1/encoder/svc_layercontext.c",
    "vendor/libaom/av1/encoder/tokenize.c",
    "vendor/libaom/av1/encoder/tx_search.c",
    "vendor/libaom/av1/encoder/txb_rdopt.c",
    "vendor/libaom/av1/encoder/var_based_part.c",
    "vendor/libaom/av1/encoder/wedge_utils.c",
    "vendor/libaom/common/args_helper.c",
    "vendor/libaom/third_party/fastfeat/fast.c",
    "vendor/libaom/third_party/fastfeat/fast_9.c",
    "vendor/libaom/third_party/fastfeat/nonmax.c",
    "vendor/libaom/third_party/vector/vector.c",
];

/// The sse2 kernels.
pub const AOM_X86_64_SSE2: [&str; 22] = [
    "vendor/libaom/aom_dsp/x86/aom_convolve_copy_sse2.c",
    "vendor/libaom/aom_dsp/x86/avg_intrin_sse2.c",
    "vendor/libaom/aom_dsp/x86/blk_sse_sum_sse2.c",
    "vendor/libaom/aom_dsp/x86/fft_sse2.c",
    "vendor/libaom/aom_dsp/x86/fwd_txfm_sse2.c",
    "vendor/libaom/aom_dsp/x86/intrapred_sse2.c",
    "vendor/libaom/aom_dsp/x86/loopfilter_sse2.c",
    "vendor/libaom/aom_dsp/x86/quantize_sse2.c",
    "vendor/libaom/aom_dsp/x86/sum_squares_sse2.c",
    "vendor/libaom/aom_dsp/x86/variance_sse2.c",
    "vendor/libaom/av1/common/x86/convolve_2d_sse2.c",
    "vendor/libaom/av1/common/x86/convolve_sse2.c",
    "vendor/libaom/av1/common/x86/jnt_convolve_sse2.c",
    "vendor/libaom/av1/common/x86/resize_sse2.c",
    "vendor/libaom/av1/encoder/x86/av1_fwd_txfm_sse2.c",
    "vendor/libaom/av1/encoder/x86/av1_k_means_sse2.c",
    "vendor/libaom/av1/encoder/x86/av1_quantize_sse2.c",
    "vendor/libaom/av1/encoder/x86/encodetxb_sse2.c",
    "vendor/libaom/av1/encoder/x86/error_intrin_sse2.c",
    "vendor/libaom/av1/encoder/x86/model_rd_sse2.c",
    "vendor/libaom/av1/encoder/x86/reconinter_enc_sse2.c",
    "vendor/libaom/av1/encoder/x86/wedge_utils_sse2.c",
];

/// The sse3 kernels.
pub const AOM_X86_64_SSE3: [&str; 1] = [
    "vendor/libaom/av1/encoder/x86/ml_sse3.c",
];

/// The ssse3 kernels.
pub const AOM_X86_64_SSSE3: [&str; 10] = [
    "vendor/libaom/aom_dsp/x86/aom_subpixel_8t_intrin_ssse3.c",
    "vendor/libaom/aom_dsp/x86/intrapred_ssse3.c",
    "vendor/libaom/aom_dsp/x86/masked_sad_intrin_ssse3.c",
    "vendor/libaom/aom_dsp/x86/masked_variance_intrin_ssse3.c",
    "vendor/libaom/aom_dsp/x86/quantize_ssse3.c",
    "vendor/libaom/aom_dsp/x86/variance_impl_ssse3.c",
    "vendor/libaom/aom_dsp/x86/variance_ssse3.c",
    "vendor/libaom/av1/common/x86/av1_inv_txfm_ssse3.c",
    "vendor/libaom/av1/common/x86/jnt_convolve_ssse3.c",
    "vendor/libaom/av1/common/x86/resize_ssse3.c",
];

/// The sse4.1 kernels.
pub const AOM_X86_64_SSE4_1: [&str; 19] = [
    "vendor/libaom/aom_dsp/x86/avg_intrin_sse4.c",
    "vendor/libaom/aom_dsp/x86/blend_a64_hmask_sse4.c",
    "vendor/libaom/aom_dsp/x86/blend_a64_mask_sse4.c",
    "vendor/libaom/aom_dsp/x86/blend_a64_vmask_sse4.c",
    "vendor/libaom/aom_dsp/x86/intrapred_sse4.c",
    "vendor/libaom/aom_dsp/x86/sse_sse4.c",
    "vendor/libaom/av1/common/x86/av1_convolve_horiz_rs_sse4.c",
    "vendor/libaom/av1/common/x86/av1_convolve_scale_sse4.c",
    "vendor/libaom/av1/common/x86/av1_txfm_sse4.c",
    "vendor/libaom/av1/common/x86/cdef_block_sse4.c",
    "vendor/libaom/av1/common/x86/filterintra_sse4.c",
    "vendor/libaom/av1/common/x86/highbd_inv_txfm_sse4.c",
    "vendor/libaom/av1/common/x86/intra_edge_sse4.c",
    "vendor/libaom/av1/common/x86/reconinter_sse4.c",
    "vendor/libaom/av1/encoder/x86/av1_fwd_txfm1d_sse4.c",
    "vendor/libaom/av1/encoder/x86/av1_fwd_txfm2d_sse4.c",
    "vendor/libaom/av1/encoder/x86/encodetxb_sse4.c",
    "vendor/libaom/av1/encoder/x86/highbd_fwd_txfm_sse4.c",
    "vendor/libaom/av1/encoder/x86/rdopt_sse4.c",
];

/// The sse4.2 kernels.
pub const AOM_X86_64_SSE4_2: [&str; 1] = [
    "vendor/libaom/av1/encoder/x86/hash_sse42.c",
];

/// The avx kernels.
pub const AOM_X86_64_AVX: [&str; 1] = [
    "vendor/libaom/aom_dsp/x86/aom_quantize_avx.c",
];

/// The avx2 kernels.
pub const AOM_X86_64_AVX2: [&str; 35] = [
    "vendor/libaom/aom_dsp/x86/aom_convolve_copy_avx2.c",
    "vendor/libaom/aom_dsp/x86/aom_subpixel_8t_intrin_avx2.c",
    "vendor/libaom/aom_dsp/x86/avg_intrin_avx2.c",
    "vendor/libaom/aom_dsp/x86/blend_a64_mask_avx2.c",
    "vendor/libaom/aom_dsp/x86/blk_sse_sum_avx2.c",
    "vendor/libaom/aom_dsp/x86/fft_avx2.c",
    "vendor/libaom/aom_dsp/x86/intrapred_avx2.c",
    "vendor/libaom/aom_dsp/x86/loopfilter_avx2.c",
    "vendor/libaom/aom_dsp/x86/masked_sad_intrin_avx2.c",
    "vendor/libaom/aom_dsp/x86/quantize_avx2.c",
    "vendor/libaom/aom_dsp/x86/sad4d_avx2.c",
    "vendor/libaom/aom_dsp/x86/sad_avx2.c",
    "vendor/libaom/aom_dsp/x86/sad_impl_avx2.c",
    "vendor/libaom/aom_dsp/x86/sse_avx2.c",
    "vendor/libaom/aom_dsp/x86/subtract_avx2.c",
    "vendor/libaom/aom_dsp/x86/sum_squares_avx2.c",
    "vendor/libaom/aom_dsp/x86/variance_avx2.c",
    "vendor/libaom/aom_dsp/x86/variance_impl_avx2.c",
    "vendor/libaom/av1/common/x86/av1_inv_txfm_avx2.c",
    "vendor/libaom/av1/common/x86/cdef_block_avx2.c",
    "vendor/libaom/av1/common/x86/convolve_2d_avx2.c",
    "vendor/libaom/av1/common/x86/convolve_avx2.c",
    "vendor/libaom/av1/common/x86/highbd_inv_txfm_avx2.c",
    "vendor/libaom/av1/common/x86/jnt_convolve_avx2.c",
    "vendor/libaom/av1/common/x86/reconinter_avx2.c",
    "vendor/libaom/av1/common/x86/resize_avx2.c",
    "vendor/libaom/av1/encoder/x86/av1_fwd_txfm2d_avx2.c",
    "vendor/libaom/av1/encoder/x86/av1_k_means_avx2.c",
    "vendor/libaom/av1/encoder/x86/av1_quantize_avx2.c",
    "vendor/libaom/av1/encoder/x86/encodetxb_avx2.c",
    "vendor/libaom/av1/encoder/x86/error_intrin_avx2.c",
    "vendor/libaom/av1/encoder/x86/highbd_fwd_txfm_avx2.c",
    "vendor/libaom/av1/encoder/x86/ml_avx2.c",
    "vendor/libaom/av1/encoder/x86/rdopt_avx2.c",
    "vendor/libaom/av1/encoder/x86/wedge_utils_avx2.c",
];

/// The assembly, nasm's syntax.
pub const AOM_X86_64_ASM: [&str; 14] = [
    "vendor/libaom/aom_dsp/x86/aom_subpixel_8t_ssse3.asm",
    "vendor/libaom/aom_dsp/x86/aom_subpixel_bilinear_ssse3.asm",
    "vendor/libaom/aom_dsp/x86/fwd_txfm_ssse3_x86_64.asm",
    "vendor/libaom/aom_dsp/x86/intrapred_asm_sse2.asm",
    "vendor/libaom/aom_dsp/x86/quantize_ssse3_x86_64.asm",
    "vendor/libaom/aom_dsp/x86/sad4d_sse2.asm",
    "vendor/libaom/aom_dsp/x86/sad_sse2.asm",
    "vendor/libaom/aom_dsp/x86/ssim_sse2_x86_64.asm",
    "vendor/libaom/aom_dsp/x86/subpel_variance_ssse3.asm",
    "vendor/libaom/aom_dsp/x86/subtract_sse2.asm",
    "vendor/libaom/aom_ports/float.asm",
    "vendor/libaom/av1/encoder/x86/av1_quantize_ssse3_x86_64.asm",
    "vendor/libaom/av1/encoder/x86/dct_sse2.asm",
    "vendor/libaom/av1/encoder/x86/error_sse2.asm",
];

/// What an arm64 build asks the machine.
pub const AOM_ARM64: [&str; 1] = [
    "vendor/libaom/aom_ports/aarch64_cpudetect.c",
];

/// The neon kernels.
pub const AOM_ARM64_NEON: [&str; 43] = [
    "vendor/libaom/aom_dsp/arm/aom_convolve8_neon.c",
    "vendor/libaom/aom_dsp/arm/aom_convolve_copy_neon.c",
    "vendor/libaom/aom_dsp/arm/aom_scaled_convolve8_neon.c",
    "vendor/libaom/aom_dsp/arm/avg_neon.c",
    "vendor/libaom/aom_dsp/arm/avg_pred_neon.c",
    "vendor/libaom/aom_dsp/arm/blend_a64_mask_neon.c",
    "vendor/libaom/aom_dsp/arm/blk_sse_sum_neon.c",
    "vendor/libaom/aom_dsp/arm/fwd_txfm_neon.c",
    "vendor/libaom/aom_dsp/arm/hadamard_neon.c",
    "vendor/libaom/aom_dsp/arm/intrapred_neon.c",
    "vendor/libaom/aom_dsp/arm/loopfilter_neon.c",
    "vendor/libaom/aom_dsp/arm/masked_sad_neon.c",
    "vendor/libaom/aom_dsp/arm/sad_neon.c",
    "vendor/libaom/aom_dsp/arm/sadxd_neon.c",
    "vendor/libaom/aom_dsp/arm/sse_neon.c",
    "vendor/libaom/aom_dsp/arm/subpel_variance_neon.c",
    "vendor/libaom/aom_dsp/arm/subtract_neon.c",
    "vendor/libaom/aom_dsp/arm/sum_squares_neon.c",
    "vendor/libaom/aom_dsp/arm/variance_neon.c",
    "vendor/libaom/av1/common/arm/av1_convolve_horiz_rs_neon.c",
    "vendor/libaom/av1/common/arm/av1_convolve_scale_neon.c",
    "vendor/libaom/av1/common/arm/av1_inv_txfm_neon.c",
    "vendor/libaom/av1/common/arm/av1_txfm_neon.c",
    "vendor/libaom/av1/common/arm/blend_a64_hmask_neon.c",
    "vendor/libaom/av1/common/arm/blend_a64_vmask_neon.c",
    "vendor/libaom/av1/common/arm/cdef_block_neon.c",
    "vendor/libaom/av1/common/arm/compound_convolve_neon.c",
    "vendor/libaom/av1/common/arm/convolve_neon.c",
    "vendor/libaom/av1/common/arm/highbd_inv_txfm_neon.c",
    "vendor/libaom/av1/common/arm/reconinter_neon.c",
    "vendor/libaom/av1/common/arm/reconintra_neon.c",
    "vendor/libaom/av1/common/arm/resize_neon.c",
    "vendor/libaom/av1/encoder/arm/av1_error_neon.c",
    "vendor/libaom/av1/encoder/arm/av1_fwd_txfm2d_neon.c",
    "vendor/libaom/av1/encoder/arm/av1_k_means_neon.c",
    "vendor/libaom/av1/encoder/arm/encodetxb_neon.c",
    "vendor/libaom/av1/encoder/arm/highbd_fwd_txfm_neon.c",
    "vendor/libaom/av1/encoder/arm/hybrid_fwd_txfm_neon.c",
    "vendor/libaom/av1/encoder/arm/ml_neon.c",
    "vendor/libaom/av1/encoder/arm/quantize_neon.c",
    "vendor/libaom/av1/encoder/arm/rdopt_neon.c",
    "vendor/libaom/av1/encoder/arm/reconinter_enc_neon.c",
    "vendor/libaom/av1/encoder/arm/wedge_utils_neon.c",
];

/// The crc32 kernels.
pub const AOM_ARM64_CRC32: [&str; 1] = [
    "vendor/libaom/av1/encoder/arm/hash_arm_crc32.c",
];

/// The neon dotprod kernels.
pub const AOM_ARM64_NEON_DOTPROD: [&str; 12] = [
    "vendor/libaom/aom_dsp/arm/aom_convolve8_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/aom_scaled_convolve8_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/sad_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/sadxd_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/sse_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/subpel_variance_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/sum_squares_neon_dotprod.c",
    "vendor/libaom/aom_dsp/arm/variance_neon_dotprod.c",
    "vendor/libaom/av1/common/arm/av1_convolve_scale_neon_dotprod.c",
    "vendor/libaom/av1/common/arm/compound_convolve_neon_dotprod.c",
    "vendor/libaom/av1/common/arm/convolve_neon_dotprod.c",
    "vendor/libaom/av1/common/arm/resize_neon_dotprod.c",
];

/// The neon i8mm kernels.
pub const AOM_ARM64_NEON_I8MM: [&str; 7] = [
    "vendor/libaom/aom_dsp/arm/aom_convolve8_neon_i8mm.c",
    "vendor/libaom/aom_dsp/arm/aom_scaled_convolve8_neon_i8mm.c",
    "vendor/libaom/av1/common/arm/av1_convolve_scale_neon_i8mm.c",
    "vendor/libaom/av1/common/arm/compound_convolve_neon_i8mm.c",
    "vendor/libaom/av1/common/arm/convolve_neon_i8mm.c",
    "vendor/libaom/av1/common/arm/reconintra_neon_i8mm.c",
    "vendor/libaom/av1/common/arm/resize_neon_i8mm.c",
];

/// The sve kernels.
pub const AOM_ARM64_SVE: [&str; 5] = [
    "vendor/libaom/aom_dsp/arm/avg_sve.c",
    "vendor/libaom/aom_dsp/arm/blk_sse_sum_sve.c",
    "vendor/libaom/aom_dsp/arm/sum_squares_sve.c",
    "vendor/libaom/av1/encoder/arm/av1_error_sve.c",
    "vendor/libaom/av1/encoder/arm/wedge_utils_sve.c",
];

/// The sve2 kernels.
pub const AOM_ARM64_SVE2: [&str; 1] = [
    "vendor/libaom/av1/common/arm/convolve_sve2.c",
];

/// libjpeg-turbo's decompressor at eight bits a sample, which is Blink's.
pub const JPEG_UNITS: [&str; 31] = [
    "vendor/libjpeg-turbo/src/jcomapi.c",
    "vendor/libjpeg-turbo/src/jdapimin.c",
    "vendor/libjpeg-turbo/src/jdapistd.c",
    "vendor/libjpeg-turbo/src/jdatasrc.c",
    "vendor/libjpeg-turbo/src/jdcoefct.c",
    "vendor/libjpeg-turbo/src/jdcolor.c",
    "vendor/libjpeg-turbo/src/jddctmgr.c",
    "vendor/libjpeg-turbo/src/jddiffct.c",
    "vendor/libjpeg-turbo/src/jdhuff.c",
    "vendor/libjpeg-turbo/src/jdicc.c",
    "vendor/libjpeg-turbo/src/jdinput.c",
    "vendor/libjpeg-turbo/src/jdlhuff.c",
    "vendor/libjpeg-turbo/src/jdlossls.c",
    "vendor/libjpeg-turbo/src/jdmainct.c",
    "vendor/libjpeg-turbo/src/jdmarker.c",
    "vendor/libjpeg-turbo/src/jdmaster.c",
    "vendor/libjpeg-turbo/src/jdmerge.c",
    "vendor/libjpeg-turbo/src/jdphuff.c",
    "vendor/libjpeg-turbo/src/jdpostct.c",
    "vendor/libjpeg-turbo/src/jdsample.c",
    "vendor/libjpeg-turbo/src/jdtrans.c",
    "vendor/libjpeg-turbo/src/jerror.c",
    "vendor/libjpeg-turbo/src/jidctflt.c",
    "vendor/libjpeg-turbo/src/jidctfst.c",
    "vendor/libjpeg-turbo/src/jidctint.c",
    "vendor/libjpeg-turbo/src/jidctred.c",
    "vendor/libjpeg-turbo/src/jmemmgr.c",
    "vendor/libjpeg-turbo/src/jmemnobs.c",
    "vendor/libjpeg-turbo/src/jquant1.c",
    "vendor/libjpeg-turbo/src/jquant2.c",
    "vendor/libjpeg-turbo/src/jutils.c",
];

/// The sources compiled again at twelve bits a sample.
pub const JPEG_UNITS_12: [&str; 17] = [
    "vendor/libjpeg-turbo/src/jdapistd.c",
    "vendor/libjpeg-turbo/src/jdcoefct.c",
    "vendor/libjpeg-turbo/src/jdcolor.c",
    "vendor/libjpeg-turbo/src/jddctmgr.c",
    "vendor/libjpeg-turbo/src/jddiffct.c",
    "vendor/libjpeg-turbo/src/jdlossls.c",
    "vendor/libjpeg-turbo/src/jdmainct.c",
    "vendor/libjpeg-turbo/src/jdmerge.c",
    "vendor/libjpeg-turbo/src/jdpostct.c",
    "vendor/libjpeg-turbo/src/jdsample.c",
    "vendor/libjpeg-turbo/src/jidctflt.c",
    "vendor/libjpeg-turbo/src/jidctfst.c",
    "vendor/libjpeg-turbo/src/jidctint.c",
    "vendor/libjpeg-turbo/src/jidctred.c",
    "vendor/libjpeg-turbo/src/jquant1.c",
    "vendor/libjpeg-turbo/src/jquant2.c",
    "vendor/libjpeg-turbo/src/jutils.c",
];

/// And at sixteen.
pub const JPEG_UNITS_16: [&str; 8] = [
    "vendor/libjpeg-turbo/src/jdapistd.c",
    "vendor/libjpeg-turbo/src/jdcolor.c",
    "vendor/libjpeg-turbo/src/jddiffct.c",
    "vendor/libjpeg-turbo/src/jdlossls.c",
    "vendor/libjpeg-turbo/src/jdmainct.c",
    "vendor/libjpeg-turbo/src/jdpostct.c",
    "vendor/libjpeg-turbo/src/jdsample.c",
    "vendor/libjpeg-turbo/src/jutils.c",
];

/// The x86-64 kernels, nasm's syntax.
pub const JPEG_X86_64_ASM: [&str; 27] = [
    "vendor/libjpeg-turbo/simd/x86_64/jccolor-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jccolor-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jcgray-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jcgray-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jchuff-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jcphuff-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jcsample-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jcsample-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jdcolor-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jdcolor-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jdmerge-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jdmerge-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jdsample-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jdsample-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jfdctflt-sse.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jfdctfst-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jfdctint-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jfdctint-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jidctflt-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jidctfst-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jidctint-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jidctint-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jidctred-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jquantf-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jquanti-avx2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jquanti-sse2.asm",
    "vendor/libjpeg-turbo/simd/x86_64/jsimdcpu.asm",
];

/// The arm64 kernels, Neon intrinsics.
pub const JPEG_ARM64: [&str; 15] = [
    "vendor/libjpeg-turbo/simd/arm/aarch64/jchuff-neon.c",
    "vendor/libjpeg-turbo/simd/arm/aarch64/jsimd.c",
    "vendor/libjpeg-turbo/simd/arm/jccolor-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jcgray-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jcphuff-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jcsample-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jdcolor-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jdmerge-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jdsample-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jfdctfst-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jfdctint-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jidctfst-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jidctint-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jidctred-neon.c",
    "vendor/libjpeg-turbo/simd/arm/jquanti-neon.c",
];

/// The dispatch between the x86-64 kernels, which is C.
pub const JPEG_X86_64_SIMD: &str = "vendor/libjpeg-turbo/simd/x86_64/jsimd.c";

/// OpenH264's encoder, its preprocessing and what they share.
pub const OPENH264_UNITS: [&str; 65] = [
    "vendor/openh264/codec/common/src/WelsTaskThread.cpp",
    "vendor/openh264/codec/common/src/WelsThread.cpp",
    "vendor/openh264/codec/common/src/WelsThreadLib.cpp",
    "vendor/openh264/codec/common/src/WelsThreadPool.cpp",
    "vendor/openh264/codec/common/src/common_tables.cpp",
    "vendor/openh264/codec/common/src/copy_mb.cpp",
    "vendor/openh264/codec/common/src/cpu.cpp",
    "vendor/openh264/codec/common/src/crt_util_safe_x.cpp",
    "vendor/openh264/codec/common/src/deblocking_common.cpp",
    "vendor/openh264/codec/common/src/expand_pic.cpp",
    "vendor/openh264/codec/common/src/intra_pred_common.cpp",
    "vendor/openh264/codec/common/src/mc.cpp",
    "vendor/openh264/codec/common/src/memory_align.cpp",
    "vendor/openh264/codec/common/src/sad_common.cpp",
    "vendor/openh264/codec/common/src/utils.cpp",
    "vendor/openh264/codec/common/src/welsCodecTrace.cpp",
    "vendor/openh264/codec/encoder/core/src/au_set.cpp",
    "vendor/openh264/codec/encoder/core/src/deblocking.cpp",
    "vendor/openh264/codec/encoder/core/src/decode_mb_aux.cpp",
    "vendor/openh264/codec/encoder/core/src/encode_mb_aux.cpp",
    "vendor/openh264/codec/encoder/core/src/encoder.cpp",
    "vendor/openh264/codec/encoder/core/src/encoder_data_tables.cpp",
    "vendor/openh264/codec/encoder/core/src/encoder_ext.cpp",
    "vendor/openh264/codec/encoder/core/src/get_intra_predictor.cpp",
    "vendor/openh264/codec/encoder/core/src/md.cpp",
    "vendor/openh264/codec/encoder/core/src/mv_pred.cpp",
    "vendor/openh264/codec/encoder/core/src/nal_encap.cpp",
    "vendor/openh264/codec/encoder/core/src/paraset_strategy.cpp",
    "vendor/openh264/codec/encoder/core/src/picture_handle.cpp",
    "vendor/openh264/codec/encoder/core/src/ratectl.cpp",
    "vendor/openh264/codec/encoder/core/src/ref_list_mgr_svc.cpp",
    "vendor/openh264/codec/encoder/core/src/sample.cpp",
    "vendor/openh264/codec/encoder/core/src/set_mb_syn_cabac.cpp",
    "vendor/openh264/codec/encoder/core/src/set_mb_syn_cavlc.cpp",
    "vendor/openh264/codec/encoder/core/src/slice_multi_threading.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_base_layer_md.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_enc_slice_segment.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_encode_mb.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_encode_slice.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_mode_decision.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_motion_estimate.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_set_mb_syn_cabac.cpp",
    "vendor/openh264/codec/encoder/core/src/svc_set_mb_syn_cavlc.cpp",
    "vendor/openh264/codec/encoder/core/src/wels_preprocess.cpp",
    "vendor/openh264/codec/encoder/core/src/wels_task_base.cpp",
    "vendor/openh264/codec/encoder/core/src/wels_task_encoder.cpp",
    "vendor/openh264/codec/encoder/core/src/wels_task_management.cpp",
    "vendor/openh264/codec/encoder/plus/src/welsEncoderExt.cpp",
    "vendor/openh264/codec/processing/src/adaptivequantization/AdaptiveQuantization.cpp",
    "vendor/openh264/codec/processing/src/backgrounddetection/BackgroundDetection.cpp",
    "vendor/openh264/codec/processing/src/common/WelsFrameWork.cpp",
    "vendor/openh264/codec/processing/src/common/WelsFrameWorkEx.cpp",
    "vendor/openh264/codec/processing/src/common/memory.cpp",
    "vendor/openh264/codec/processing/src/complexityanalysis/ComplexityAnalysis.cpp",
    "vendor/openh264/codec/processing/src/denoise/denoise.cpp",
    "vendor/openh264/codec/processing/src/denoise/denoise_filter.cpp",
    "vendor/openh264/codec/processing/src/downsample/downsample.cpp",
    "vendor/openh264/codec/processing/src/downsample/downsamplefuncs.cpp",
    "vendor/openh264/codec/processing/src/imagerotate/imagerotate.cpp",
    "vendor/openh264/codec/processing/src/imagerotate/imagerotatefuncs.cpp",
    "vendor/openh264/codec/processing/src/scenechangedetection/SceneChangeDetection.cpp",
    "vendor/openh264/codec/processing/src/scrolldetection/ScrollDetection.cpp",
    "vendor/openh264/codec/processing/src/scrolldetection/ScrollDetectionFuncs.cpp",
    "vendor/openh264/codec/processing/src/vaacalc/vaacalcfuncs.cpp",
    "vendor/openh264/codec/processing/src/vaacalc/vaacalculation.cpp",
];

/// The x86 assembly, nasm's syntax.
pub const OPENH264_X86_64_ASM: [&str; 21] = [
    "vendor/openh264/codec/common/x86/cpuid.asm",
    "vendor/openh264/codec/common/x86/dct.asm",
    "vendor/openh264/codec/common/x86/deblock.asm",
    "vendor/openh264/codec/common/x86/expand_picture.asm",
    "vendor/openh264/codec/common/x86/intra_pred_com.asm",
    "vendor/openh264/codec/common/x86/mb_copy.asm",
    "vendor/openh264/codec/common/x86/mc_chroma.asm",
    "vendor/openh264/codec/common/x86/mc_luma.asm",
    "vendor/openh264/codec/common/x86/satd_sad.asm",
    "vendor/openh264/codec/common/x86/vaa.asm",
    "vendor/openh264/codec/encoder/core/x86/coeff.asm",
    "vendor/openh264/codec/encoder/core/x86/dct.asm",
    "vendor/openh264/codec/encoder/core/x86/intra_pred.asm",
    "vendor/openh264/codec/encoder/core/x86/matrix_transpose.asm",
    "vendor/openh264/codec/encoder/core/x86/memzero.asm",
    "vendor/openh264/codec/encoder/core/x86/quant.asm",
    "vendor/openh264/codec/encoder/core/x86/sample_sc.asm",
    "vendor/openh264/codec/encoder/core/x86/score.asm",
    "vendor/openh264/codec/processing/src/x86/denoisefilter.asm",
    "vendor/openh264/codec/processing/src/x86/downsample_bilinear.asm",
    "vendor/openh264/codec/processing/src/x86/vaa.asm",
];
/// The directories OpenH264 names its headers from, Chromium's three lists joined.
pub const OPENH264_INCLUDES: [&str; 20] = [
    "codec/api/wels",
    "codec/common/arm",
    "codec/common/inc",
    "codec/common/src",
    "codec/common/x86",
    "codec/encoder/core/inc",
    "codec/encoder/core/src",
    "codec/encoder/plus/inc",
    "codec/encoder/plus/src",
    "codec/processing/interface",
    "codec/processing/src/adaptivequantization",
    "codec/processing/src/backgrounddetection",
    "codec/processing/src/common",
    "codec/processing/src/complexityanalysis",
    "codec/processing/src/denoise",
    "codec/processing/src/downsample",
    "codec/processing/src/imagerotate",
    "codec/processing/src/scenechangedetection",
    "codec/processing/src/scrolldetection",
    "codec/processing/src/vaacalc",
];

/// libvpx's C, Chromium's `libvpx_srcs_generic`, which every target compiles.
pub const VPX_UNITS: [&str; 155] = [
    "vendor/libvpx/vp8/common/alloccommon.c",
    "vendor/libvpx/vp8/common/blockd.c",
    "vendor/libvpx/vp8/common/dequantize.c",
    "vendor/libvpx/vp8/common/entropy.c",
    "vendor/libvpx/vp8/common/entropymode.c",
    "vendor/libvpx/vp8/common/entropymv.c",
    "vendor/libvpx/vp8/common/extend.c",
    "vendor/libvpx/vp8/common/filter.c",
    "vendor/libvpx/vp8/common/findnearmv.c",
    "vendor/libvpx/vp8/common/generic/systemdependent.c",
    "vendor/libvpx/vp8/common/idct_blk.c",
    "vendor/libvpx/vp8/common/idctllm.c",
    "vendor/libvpx/vp8/common/loopfilter_filters.c",
    "vendor/libvpx/vp8/common/mbpitch.c",
    "vendor/libvpx/vp8/common/mfqe.c",
    "vendor/libvpx/vp8/common/modecont.c",
    "vendor/libvpx/vp8/common/postproc.c",
    "vendor/libvpx/vp8/common/quant_common.c",
    "vendor/libvpx/vp8/common/reconinter.c",
    "vendor/libvpx/vp8/common/reconintra.c",
    "vendor/libvpx/vp8/common/reconintra4x4.c",
    "vendor/libvpx/vp8/common/rtcd.c",
    "vendor/libvpx/vp8/common/setupintrarecon.c",
    "vendor/libvpx/vp8/common/swapyv12buffer.c",
    "vendor/libvpx/vp8/common/treecoder.c",
    "vendor/libvpx/vp8/common/vp8_loopfilter.c",
    "vendor/libvpx/vp8/common/vp8_skin_detection.c",
    "vendor/libvpx/vp8/decoder/dboolhuff.c",
    "vendor/libvpx/vp8/decoder/decodeframe.c",
    "vendor/libvpx/vp8/decoder/decodemv.c",
    "vendor/libvpx/vp8/decoder/detokenize.c",
    "vendor/libvpx/vp8/decoder/onyxd_if.c",
    "vendor/libvpx/vp8/decoder/threading.c",
    "vendor/libvpx/vp8/encoder/bitstream.c",
    "vendor/libvpx/vp8/encoder/boolhuff.c",
    "vendor/libvpx/vp8/encoder/copy_c.c",
    "vendor/libvpx/vp8/encoder/dct.c",
    "vendor/libvpx/vp8/encoder/denoising.c",
    "vendor/libvpx/vp8/encoder/encodeframe.c",
    "vendor/libvpx/vp8/encoder/encodeintra.c",
    "vendor/libvpx/vp8/encoder/encodemb.c",
    "vendor/libvpx/vp8/encoder/encodemv.c",
    "vendor/libvpx/vp8/encoder/ethreading.c",
    "vendor/libvpx/vp8/encoder/lookahead.c",
    "vendor/libvpx/vp8/encoder/mcomp.c",
    "vendor/libvpx/vp8/encoder/modecosts.c",
    "vendor/libvpx/vp8/encoder/mr_dissim.c",
    "vendor/libvpx/vp8/encoder/onyx_if.c",
    "vendor/libvpx/vp8/encoder/pickinter.c",
    "vendor/libvpx/vp8/encoder/picklpf.c",
    "vendor/libvpx/vp8/encoder/ratectrl.c",
    "vendor/libvpx/vp8/encoder/rdopt.c",
    "vendor/libvpx/vp8/encoder/segmentation.c",
    "vendor/libvpx/vp8/encoder/tokenize.c",
    "vendor/libvpx/vp8/encoder/treewriter.c",
    "vendor/libvpx/vp8/encoder/vp8_quantize.c",
    "vendor/libvpx/vp8/vp8_cx_iface.c",
    "vendor/libvpx/vp8/vp8_dx_iface.c",
    "vendor/libvpx/vp9/common/vp9_alloccommon.c",
    "vendor/libvpx/vp9/common/vp9_blockd.c",
    "vendor/libvpx/vp9/common/vp9_common_data.c",
    "vendor/libvpx/vp9/common/vp9_entropy.c",
    "vendor/libvpx/vp9/common/vp9_entropymode.c",
    "vendor/libvpx/vp9/common/vp9_entropymv.c",
    "vendor/libvpx/vp9/common/vp9_filter.c",
    "vendor/libvpx/vp9/common/vp9_frame_buffers.c",
    "vendor/libvpx/vp9/common/vp9_idct.c",
    "vendor/libvpx/vp9/common/vp9_loopfilter.c",
    "vendor/libvpx/vp9/common/vp9_mvref_common.c",
    "vendor/libvpx/vp9/common/vp9_pred_common.c",
    "vendor/libvpx/vp9/common/vp9_quant_common.c",
    "vendor/libvpx/vp9/common/vp9_reconinter.c",
    "vendor/libvpx/vp9/common/vp9_reconintra.c",
    "vendor/libvpx/vp9/common/vp9_rtcd.c",
    "vendor/libvpx/vp9/common/vp9_scale.c",
    "vendor/libvpx/vp9/common/vp9_scan.c",
    "vendor/libvpx/vp9/common/vp9_seg_common.c",
    "vendor/libvpx/vp9/common/vp9_thread_common.c",
    "vendor/libvpx/vp9/common/vp9_tile_common.c",
    "vendor/libvpx/vp9/decoder/vp9_decodeframe.c",
    "vendor/libvpx/vp9/decoder/vp9_decodemv.c",
    "vendor/libvpx/vp9/decoder/vp9_decoder.c",
    "vendor/libvpx/vp9/decoder/vp9_detokenize.c",
    "vendor/libvpx/vp9/decoder/vp9_dsubexp.c",
    "vendor/libvpx/vp9/decoder/vp9_job_queue.c",
    "vendor/libvpx/vp9/encoder/vp9_aq_cyclicrefresh.c",
    "vendor/libvpx/vp9/encoder/vp9_bitstream.c",
    "vendor/libvpx/vp9/encoder/vp9_context_tree.c",
    "vendor/libvpx/vp9/encoder/vp9_cost.c",
    "vendor/libvpx/vp9/encoder/vp9_dct.c",
    "vendor/libvpx/vp9/encoder/vp9_denoiser.c",
    "vendor/libvpx/vp9/encoder/vp9_encodeframe.c",
    "vendor/libvpx/vp9/encoder/vp9_encodemb.c",
    "vendor/libvpx/vp9/encoder/vp9_encodemv.c",
    "vendor/libvpx/vp9/encoder/vp9_encoder.c",
    "vendor/libvpx/vp9/encoder/vp9_ethread.c",
    "vendor/libvpx/vp9/encoder/vp9_ext_ratectrl.c",
    "vendor/libvpx/vp9/encoder/vp9_extend.c",
    "vendor/libvpx/vp9/encoder/vp9_frame_scale.c",
    "vendor/libvpx/vp9/encoder/vp9_lookahead.c",
    "vendor/libvpx/vp9/encoder/vp9_mcomp.c",
    "vendor/libvpx/vp9/encoder/vp9_multi_thread.c",
    "vendor/libvpx/vp9/encoder/vp9_noise_estimate.c",
    "vendor/libvpx/vp9/encoder/vp9_picklpf.c",
    "vendor/libvpx/vp9/encoder/vp9_pickmode.c",
    "vendor/libvpx/vp9/encoder/vp9_quantize.c",
    "vendor/libvpx/vp9/encoder/vp9_ratectrl.c",
    "vendor/libvpx/vp9/encoder/vp9_rd.c",
    "vendor/libvpx/vp9/encoder/vp9_rdopt.c",
    "vendor/libvpx/vp9/encoder/vp9_resize.c",
    "vendor/libvpx/vp9/encoder/vp9_segmentation.c",
    "vendor/libvpx/vp9/encoder/vp9_skin_detection.c",
    "vendor/libvpx/vp9/encoder/vp9_speed_features.c",
    "vendor/libvpx/vp9/encoder/vp9_subexp.c",
    "vendor/libvpx/vp9/encoder/vp9_svc_layercontext.c",
    "vendor/libvpx/vp9/encoder/vp9_tokenize.c",
    "vendor/libvpx/vp9/encoder/vp9_tpl_model.c",
    "vendor/libvpx/vp9/encoder/vp9_treewriter.c",
    "vendor/libvpx/vp9/vp9_cx_iface.c",
    "vendor/libvpx/vp9/vp9_dx_iface.c",
    "vendor/libvpx/vp9/vp9_iface_common.c",
    "vendor/libvpx/vpx/src/vpx_codec.c",
    "vendor/libvpx/vpx/src/vpx_decoder.c",
    "vendor/libvpx/vpx/src/vpx_encoder.c",
    "vendor/libvpx/vpx/src/vpx_image.c",
    "vendor/libvpx/vpx_dsp/add_noise.c",
    "vendor/libvpx/vpx_dsp/avg.c",
    "vendor/libvpx/vpx_dsp/bitreader.c",
    "vendor/libvpx/vpx_dsp/bitreader_buffer.c",
    "vendor/libvpx/vpx_dsp/bitwriter.c",
    "vendor/libvpx/vpx_dsp/bitwriter_buffer.c",
    "vendor/libvpx/vpx_dsp/deblock.c",
    "vendor/libvpx/vpx_dsp/fwd_txfm.c",
    "vendor/libvpx/vpx_dsp/intrapred.c",
    "vendor/libvpx/vpx_dsp/inv_txfm.c",
    "vendor/libvpx/vpx_dsp/loopfilter.c",
    "vendor/libvpx/vpx_dsp/prob.c",
    "vendor/libvpx/vpx_dsp/psnr.c",
    "vendor/libvpx/vpx_dsp/quantize.c",
    "vendor/libvpx/vpx_dsp/sad.c",
    "vendor/libvpx/vpx_dsp/skin_detection.c",
    "vendor/libvpx/vpx_dsp/sse.c",
    "vendor/libvpx/vpx_dsp/subtract.c",
    "vendor/libvpx/vpx_dsp/sum_squares.c",
    "vendor/libvpx/vpx_dsp/variance.c",
    "vendor/libvpx/vpx_dsp/vpx_convolve.c",
    "vendor/libvpx/vpx_dsp/vpx_dsp_rtcd.c",
    "vendor/libvpx/vpx_mem/vpx_mem.c",
    "vendor/libvpx/vpx_scale/generic/gen_scalers.c",
    "vendor/libvpx/vpx_scale/generic/vpx_scale.c",
    "vendor/libvpx/vpx_scale/generic/yv12config.c",
    "vendor/libvpx/vpx_scale/generic/yv12extend.c",
    "vendor/libvpx/vpx_scale/vpx_scale_rtcd.c",
    "vendor/libvpx/vpx_util/vpx_thread.c",
    "vendor/libvpx/vpx_util/vpx_write_yuv_frame.c",
];

/// The C an x86-64 build adds to it.
pub const VPX_X86_64: [&str; 2] = [
    "vendor/libvpx/vp8/common/x86/loopfilter_x86.c",
    "vendor/libvpx/vp8/common/x86/vp8_asm_stubs.c",
];

/// The mmx kernels.
pub const VPX_X86_64_MMX: [&str; 1] = [
    "vendor/libvpx/vp8/common/x86/idct_blk_mmx.c",
];

/// The sse2 kernels.
pub const VPX_X86_64_SSE2: [&str; 28] = [
    "vendor/libvpx/vp8/common/x86/bilinear_filter_sse2.c",
    "vendor/libvpx/vp8/common/x86/idct_blk_sse2.c",
    "vendor/libvpx/vp8/encoder/x86/denoising_sse2.c",
    "vendor/libvpx/vp8/encoder/x86/vp8_enc_stubs_sse2.c",
    "vendor/libvpx/vp8/encoder/x86/vp8_quantize_sse2.c",
    "vendor/libvpx/vp9/common/x86/vp9_idct_intrin_sse2.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_dct_intrin_sse2.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_denoiser_sse2.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_highbd_block_error_intrin_sse2.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_quantize_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/avg_intrin_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/avg_pred_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/deblock_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/fwd_txfm_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct16x16_add_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct32x32_add_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct4x4_add_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct8x8_add_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_intrapred_intrin_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_loopfilter_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_quantize_intrin_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_variance_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/inv_txfm_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/loopfilter_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/quantize_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/sum_squares_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/variance_sse2.c",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_4t_intrin_sse2.c",
];

/// The ssse3 kernels.
pub const VPX_X86_64_SSSE3: [&str; 7] = [
    "vendor/libvpx/vp8/encoder/x86/vp8_quantize_ssse3.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_frame_scale_ssse3.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_quantize_ssse3.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_intrapred_intrin_ssse3.c",
    "vendor/libvpx/vpx_dsp/x86/inv_txfm_ssse3.c",
    "vendor/libvpx/vpx_dsp/x86/quantize_ssse3.c",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_8t_intrin_ssse3.c",
];

/// The sse4_1 kernels.
pub const VPX_X86_64_SSE4_1: [&str; 9] = [
    "vendor/libvpx/vp8/encoder/x86/quantize_sse4.c",
    "vendor/libvpx/vp9/common/x86/vp9_highbd_iht16x16_add_sse4.c",
    "vendor/libvpx/vp9/common/x86/vp9_highbd_iht4x4_add_sse4.c",
    "vendor/libvpx/vp9/common/x86/vp9_highbd_iht8x8_add_sse4.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct16x16_add_sse4.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct32x32_add_sse4.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct4x4_add_sse4.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_idct8x8_add_sse4.c",
    "vendor/libvpx/vpx_dsp/x86/sse_sse4.c",
];

/// The avx kernels.
pub const VPX_X86_64_AVX: [&str; 1] = [
    "vendor/libvpx/vpx_dsp/x86/quantize_avx.c",
];

/// The avx2 kernels.
pub const VPX_X86_64_AVX2: [&str; 18] = [
    "vendor/libvpx/vp9/encoder/x86/vp9_error_avx2.c",
    "vendor/libvpx/vp9/encoder/x86/vp9_quantize_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/avg_intrin_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/avg_pred_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_convolve_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_intrapred_intrin_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_quantize_intrin_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_sad4d_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/highbd_sad_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/inv_txfm_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/loopfilter_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/quantize_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/sad4d_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/sad_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/sse_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/subtract_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/variance_avx2.c",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_8t_intrin_avx2.c",
];

/// The assembly, nasm's syntax.
pub const VPX_X86_64_ASM: [&str; 44] = [
    "vendor/libvpx/vp8/common/x86/dequantize_mmx.asm",
    "vendor/libvpx/vp8/common/x86/idctllm_mmx.asm",
    "vendor/libvpx/vp8/common/x86/idctllm_sse2.asm",
    "vendor/libvpx/vp8/common/x86/iwalsh_sse2.asm",
    "vendor/libvpx/vp8/common/x86/loopfilter_block_sse2_x86_64.asm",
    "vendor/libvpx/vp8/common/x86/loopfilter_sse2.asm",
    "vendor/libvpx/vp8/common/x86/mfqe_sse2.asm",
    "vendor/libvpx/vp8/common/x86/recon_mmx.asm",
    "vendor/libvpx/vp8/common/x86/recon_sse2.asm",
    "vendor/libvpx/vp8/common/x86/subpixel_mmx.asm",
    "vendor/libvpx/vp8/common/x86/subpixel_sse2.asm",
    "vendor/libvpx/vp8/common/x86/subpixel_ssse3.asm",
    "vendor/libvpx/vp8/encoder/x86/block_error_sse2.asm",
    "vendor/libvpx/vp8/encoder/x86/copy_sse2.asm",
    "vendor/libvpx/vp8/encoder/x86/copy_sse3.asm",
    "vendor/libvpx/vp8/encoder/x86/dct_sse2.asm",
    "vendor/libvpx/vp8/encoder/x86/fwalsh_sse2.asm",
    "vendor/libvpx/vp9/encoder/x86/vp9_dct_sse2.asm",
    "vendor/libvpx/vp9/encoder/x86/vp9_error_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/add_noise_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/avg_ssse3_x86_64.asm",
    "vendor/libvpx/vpx_dsp/x86/fwd_txfm_ssse3_x86_64.asm",
    "vendor/libvpx/vpx_dsp/x86/highbd_intrapred_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/highbd_sad4d_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/highbd_sad_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/highbd_subpel_variance_impl_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/highbd_variance_impl_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/intrapred_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/intrapred_ssse3.asm",
    "vendor/libvpx/vpx_dsp/x86/inv_wht_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/sad4d_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/sad_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/ssim_opt_x86_64.asm",
    "vendor/libvpx/vpx_dsp/x86/subpel_variance_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/subtract_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_convolve_copy_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_high_subpixel_8t_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_high_subpixel_bilinear_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_8t_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_8t_ssse3.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_bilinear_sse2.asm",
    "vendor/libvpx/vpx_dsp/x86/vpx_subpixel_bilinear_ssse3.asm",
    "vendor/libvpx/vpx_ports/emms_mmx.asm",
    "vendor/libvpx/vpx_ports/float_control_word.asm",
];

/// The C an arm64 build adds to it.
pub const VPX_ARM64: [&str; 2] = [
    "vendor/libvpx/vp8/common/arm/loopfilter_arm.c",
    "vendor/libvpx/vpx_ports/aarch64_cpudetect.c",
];

/// The neon kernels.
pub const VPX_ARM64_NEON: [&str; 85] = [
    "vendor/libvpx/vp8/common/arm/neon/bilinearpredict_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/copymem_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/dc_only_idct_add_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/dequant_idct_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/dequantizeb_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/idct_blk_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/iwalsh_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/loopfiltersimplehorizontaledge_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/loopfiltersimpleverticaledge_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/mbloopfilter_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/shortidct4x4llm_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/sixtappredict_neon.c",
    "vendor/libvpx/vp8/common/arm/neon/vp8_loopfilter_neon.c",
    "vendor/libvpx/vp8/encoder/arm/neon/denoising_neon.c",
    "vendor/libvpx/vp8/encoder/arm/neon/fastquantizeb_neon.c",
    "vendor/libvpx/vp8/encoder/arm/neon/shortfdct_neon.c",
    "vendor/libvpx/vp8/encoder/arm/neon/vp8_shortwalsh4x4_neon.c",
    "vendor/libvpx/vp9/common/arm/neon/vp9_highbd_iht16x16_add_neon.c",
    "vendor/libvpx/vp9/common/arm/neon/vp9_highbd_iht4x4_add_neon.c",
    "vendor/libvpx/vp9/common/arm/neon/vp9_highbd_iht8x8_add_neon.c",
    "vendor/libvpx/vp9/common/arm/neon/vp9_iht16x16_add_neon.c",
    "vendor/libvpx/vp9/common/arm/neon/vp9_iht4x4_add_neon.c",
    "vendor/libvpx/vp9/common/arm/neon/vp9_iht8x8_add_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_dct_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_denoiser_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_diamond_search_sad_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_error_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_frame_scale_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_highbd_error_neon.c",
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_quantize_neon.c",
    "vendor/libvpx/vpx_dsp/arm/avg_neon.c",
    "vendor/libvpx/vpx_dsp/arm/avg_pred_neon.c",
    "vendor/libvpx/vpx_dsp/arm/deblock_neon.c",
    "vendor/libvpx/vpx_dsp/arm/fdct16x16_neon.c",
    "vendor/libvpx/vpx_dsp/arm/fdct32x32_neon.c",
    "vendor/libvpx/vpx_dsp/arm/fdct4x4_neon.c",
    "vendor/libvpx/vpx_dsp/arm/fdct8x8_neon.c",
    "vendor/libvpx/vpx_dsp/arm/fdct_partial_neon.c",
    "vendor/libvpx/vpx_dsp/arm/hadamard_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_avg_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_avg_pred_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_hadamard_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct16x16_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct32x32_1024_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct32x32_135_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct32x32_34_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct32x32_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct4x4_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_idct8x8_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_intrapred_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_loopfilter_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_quantize_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_sad4d_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_sad_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_sse_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_subpel_variance_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_variance_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_vpx_convolve8_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_vpx_convolve_avg_neon.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_vpx_convolve_copy_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct16x16_1_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct16x16_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct32x32_135_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct32x32_1_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct32x32_34_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct32x32_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct4x4_1_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct4x4_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct8x8_1_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/idct8x8_add_neon.c",
    "vendor/libvpx/vpx_dsp/arm/intrapred_neon.c",
    "vendor/libvpx/vpx_dsp/arm/loopfilter_neon.c",
    "vendor/libvpx/vpx_dsp/arm/quantize_neon.c",
    "vendor/libvpx/vpx_dsp/arm/sad4d_neon.c",
    "vendor/libvpx/vpx_dsp/arm/sad_neon.c",
    "vendor/libvpx/vpx_dsp/arm/sse_neon.c",
    "vendor/libvpx/vpx_dsp/arm/subpel_variance_neon.c",
    "vendor/libvpx/vpx_dsp/arm/subtract_neon.c",
    "vendor/libvpx/vpx_dsp/arm/sum_squares_neon.c",
    "vendor/libvpx/vpx_dsp/arm/variance_neon.c",
    "vendor/libvpx/vpx_dsp/arm/vpx_convolve8_neon.c",
    "vendor/libvpx/vpx_dsp/arm/vpx_convolve_avg_neon.c",
    "vendor/libvpx/vpx_dsp/arm/vpx_convolve_copy_neon.c",
    "vendor/libvpx/vpx_dsp/arm/vpx_convolve_neon.c",
    "vendor/libvpx/vpx_dsp/arm/vpx_scaled_convolve8_neon.c",
];

/// The neon dotprod kernels.
pub const VPX_ARM64_NEON_DOTPROD: [&str; 7] = [
    "vendor/libvpx/vpx_dsp/arm/highbd_variance_neon_dotprod.c",
    "vendor/libvpx/vpx_dsp/arm/sad4d_neon_dotprod.c",
    "vendor/libvpx/vpx_dsp/arm/sad_neon_dotprod.c",
    "vendor/libvpx/vpx_dsp/arm/sse_neon_dotprod.c",
    "vendor/libvpx/vpx_dsp/arm/subpel_variance_neon_dotprod.c",
    "vendor/libvpx/vpx_dsp/arm/variance_neon_dotprod.c",
    "vendor/libvpx/vpx_dsp/arm/vpx_convolve8_neon_dotprod.c",
];

/// The neon i8mm kernels.
pub const VPX_ARM64_NEON_I8MM: [&str; 1] = [
    "vendor/libvpx/vpx_dsp/arm/vpx_convolve8_neon_i8mm.c",
];

/// The sve kernels.
pub const VPX_ARM64_SVE: [&str; 4] = [
    "vendor/libvpx/vp9/encoder/arm/neon/vp9_error_sve.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_variance_sve.c",
    "vendor/libvpx/vpx_dsp/arm/highbd_vpx_convolve8_sve.c",
    "vendor/libvpx/vpx_dsp/arm/sum_squares_sve.c",
];

/// The sve2 kernels.
pub const VPX_ARM64_SVE2: [&str; 1] = [
    "vendor/libvpx/vpx_dsp/arm/highbd_vpx_convolve8_sve2.c",
];

/// dav1d, Chromium's `c_sources`, and its templates once at each bit depth.
pub const DAV1D_UNITS: [&str; 51] = [
    "vendor/dav1d/src/cdf.c",
    "vendor/dav1d/src/cpu.c",
    "vendor/dav1d/src/ctx.c",
    "vendor/dav1d/src/data.c",
    "vendor/dav1d/src/decode.c",
    "vendor/dav1d/src/dequant_tables.c",
    "vendor/dav1d/src/getbits.c",
    "vendor/dav1d/src/intra_edge.c",
    "vendor/dav1d/src/itx_1d.c",
    "vendor/dav1d/src/lf_mask.c",
    "vendor/dav1d/src/lib.c",
    "vendor/dav1d/src/log.c",
    "vendor/dav1d/src/mem.c",
    "vendor/dav1d/src/msac.c",
    "vendor/dav1d/src/obu.c",
    "vendor/dav1d/src/pal.c",
    "vendor/dav1d/src/picture.c",
    "vendor/dav1d/src/qm.c",
    "vendor/dav1d/src/ref.c",
    "vendor/dav1d/src/refmvs.c",
    "vendor/dav1d/src/scan.c",
    "vendor/dav1d/src/tables.c",
    "vendor/dav1d/src/thread_task.c",
    "vendor/dav1d/src/warpmv.c",
    "vendor/dav1d/src/wedge.c",
    "vendor/dav1d/bitdepth8/cdef_apply.c",
    "vendor/dav1d/bitdepth8/cdef.c",
    "vendor/dav1d/bitdepth8/fg_apply.c",
    "vendor/dav1d/bitdepth8/filmgrain.c",
    "vendor/dav1d/bitdepth8/ipred_prepare.c",
    "vendor/dav1d/bitdepth8/ipred.c",
    "vendor/dav1d/bitdepth8/itx.c",
    "vendor/dav1d/bitdepth8/lf_apply.c",
    "vendor/dav1d/bitdepth8/loopfilter.c",
    "vendor/dav1d/bitdepth8/looprestoration.c",
    "vendor/dav1d/bitdepth8/lr_apply.c",
    "vendor/dav1d/bitdepth8/mc.c",
    "vendor/dav1d/bitdepth8/recon.c",
    "vendor/dav1d/bitdepth16/cdef_apply.c",
    "vendor/dav1d/bitdepth16/cdef.c",
    "vendor/dav1d/bitdepth16/fg_apply.c",
    "vendor/dav1d/bitdepth16/filmgrain.c",
    "vendor/dav1d/bitdepth16/ipred_prepare.c",
    "vendor/dav1d/bitdepth16/ipred.c",
    "vendor/dav1d/bitdepth16/itx.c",
    "vendor/dav1d/bitdepth16/lf_apply.c",
    "vendor/dav1d/bitdepth16/loopfilter.c",
    "vendor/dav1d/bitdepth16/looprestoration.c",
    "vendor/dav1d/bitdepth16/lr_apply.c",
    "vendor/dav1d/bitdepth16/mc.c",
    "vendor/dav1d/bitdepth16/recon.c",
];

/// What an x86-64 build adds: the CPU check its dispatch asks.
pub const DAV1D_X86: [&str; 1] = [
    "vendor/dav1d/src/x86/cpu.c",
];

/// The assembly, nasm's syntax.
pub const DAV1D_X86_ASM: [&str; 46] = [
    "vendor/dav1d/src/x86/cdef16_avx2.asm",
    "vendor/dav1d/src/x86/cdef16_avx512.asm",
    "vendor/dav1d/src/x86/cdef16_sse.asm",
    "vendor/dav1d/src/x86/cdef_avx2.asm",
    "vendor/dav1d/src/x86/cdef_avx512.asm",
    "vendor/dav1d/src/x86/cdef_sse.asm",
    "vendor/dav1d/src/x86/cpuid.asm",
    "vendor/dav1d/src/x86/filmgrain16_avx2.asm",
    "vendor/dav1d/src/x86/filmgrain16_avx512.asm",
    "vendor/dav1d/src/x86/filmgrain16_sse.asm",
    "vendor/dav1d/src/x86/filmgrain_avx2.asm",
    "vendor/dav1d/src/x86/filmgrain_avx512.asm",
    "vendor/dav1d/src/x86/filmgrain_sse.asm",
    "vendor/dav1d/src/x86/ipred16_avx2.asm",
    "vendor/dav1d/src/x86/ipred16_avx512.asm",
    "vendor/dav1d/src/x86/ipred16_sse.asm",
    "vendor/dav1d/src/x86/ipred_avx2.asm",
    "vendor/dav1d/src/x86/ipred_avx512.asm",
    "vendor/dav1d/src/x86/ipred_sse.asm",
    "vendor/dav1d/src/x86/itx16_avx2.asm",
    "vendor/dav1d/src/x86/itx16_avx512.asm",
    "vendor/dav1d/src/x86/itx16_sse.asm",
    "vendor/dav1d/src/x86/itx_avx2.asm",
    "vendor/dav1d/src/x86/itx_avx512.asm",
    "vendor/dav1d/src/x86/itx_sse.asm",
    "vendor/dav1d/src/x86/loopfilter16_avx2.asm",
    "vendor/dav1d/src/x86/loopfilter16_avx512.asm",
    "vendor/dav1d/src/x86/loopfilter16_sse.asm",
    "vendor/dav1d/src/x86/loopfilter_avx2.asm",
    "vendor/dav1d/src/x86/loopfilter_avx512.asm",
    "vendor/dav1d/src/x86/loopfilter_sse.asm",
    "vendor/dav1d/src/x86/looprestoration16_avx2.asm",
    "vendor/dav1d/src/x86/looprestoration16_avx512.asm",
    "vendor/dav1d/src/x86/looprestoration16_sse.asm",
    "vendor/dav1d/src/x86/looprestoration_avx2.asm",
    "vendor/dav1d/src/x86/looprestoration_avx512.asm",
    "vendor/dav1d/src/x86/looprestoration_sse.asm",
    "vendor/dav1d/src/x86/mc16_avx2.asm",
    "vendor/dav1d/src/x86/mc16_avx512.asm",
    "vendor/dav1d/src/x86/mc16_sse.asm",
    "vendor/dav1d/src/x86/mc_avx2.asm",
    "vendor/dav1d/src/x86/mc_avx512.asm",
    "vendor/dav1d/src/x86/mc_sse.asm",
    "vendor/dav1d/src/x86/msac.asm",
    "vendor/dav1d/src/x86/pal.asm",
    "vendor/dav1d/src/x86/refmvs.asm",
];

/// What an arm64 build adds: the CPU check and the assembly, which clang reads.
pub const DAV1D_ARM64: [&str; 20] = [
    "vendor/dav1d/src/arm/cpu.c",
    "vendor/dav1d/src/arm/64/cdef.S",
    "vendor/dav1d/src/arm/64/cdef16.S",
    "vendor/dav1d/src/arm/64/filmgrain.S",
    "vendor/dav1d/src/arm/64/filmgrain16.S",
    "vendor/dav1d/src/arm/64/ipred.S",
    "vendor/dav1d/src/arm/64/ipred16.S",
    "vendor/dav1d/src/arm/64/itx.S",
    "vendor/dav1d/src/arm/64/itx16.S",
    "vendor/dav1d/src/arm/64/loopfilter.S",
    "vendor/dav1d/src/arm/64/loopfilter16.S",
    "vendor/dav1d/src/arm/64/looprestoration.S",
    "vendor/dav1d/src/arm/64/looprestoration16.S",
    "vendor/dav1d/src/arm/64/looprestoration_common.S",
    "vendor/dav1d/src/arm/64/mc.S",
    "vendor/dav1d/src/arm/64/mc16.S",
    "vendor/dav1d/src/arm/64/mc16_sve.S",
    "vendor/dav1d/src/arm/64/mc_dotprod.S",
    "vendor/dav1d/src/arm/64/msac.S",
    "vendor/dav1d/src/arm/64/refmvs.S",
];

/// nasm's sources, Chromium's `nasm_sources.gni` whole, which `nasm::binary`
/// builds into the assembler the codecs' x86 kernels are written for. Not
/// runtime units: nothing a program links is made of them.
pub const NASM_UNITS: [&str; 84] = [
    "asm/assemble.c",
    "asm/directbl.c",
    "asm/directiv.c",
    "asm/error.c",
    "asm/eval.c",
    "asm/exprdump.c",
    "asm/exprlib.c",
    "asm/floats.c",
    "asm/getbool.c",
    "asm/labels.c",
    "asm/listing.c",
    "asm/nasm.c",
    "asm/parser.c",
    "asm/pptok.c",
    "asm/pragma.c",
    "asm/preproc.c",
    "asm/quote.c",
    "asm/rdstrnum.c",
    "asm/segalloc.c",
    "asm/srcfile.c",
    "asm/stdscan.c",
    "asm/strfunc.c",
    "asm/tokhash.c",
    "asm/uncompress.c",
    "asm/warnings.c",
    "common/common.c",
    "macros/macros.c",
    "nasmlib/alloc.c",
    "nasmlib/asprintf.c",
    "nasmlib/badenum.c",
    "nasmlib/bsi.c",
    "nasmlib/crc32b.c",
    "nasmlib/crc64.c",
    "nasmlib/file.c",
    "nasmlib/hashtbl.c",
    "nasmlib/ilog2.c",
    "nasmlib/md5c.c",
    "nasmlib/mmap.c",
    "nasmlib/nctype.c",
    "nasmlib/numstr.c",
    "nasmlib/path.c",
    "nasmlib/perfhash.c",
    "nasmlib/raa.c",
    "nasmlib/rbtree.c",
    "nasmlib/readnum.c",
    "nasmlib/realpath.c",
    "nasmlib/rlimit.c",
    "nasmlib/saa.c",
    "nasmlib/string.c",
    "nasmlib/strlist.c",
    "nasmlib/ver.c",
    "nasmlib/zerobuf.c",
    "output/codeview.c",
    "output/nulldbg.c",
    "output/nullout.c",
    "output/outaout.c",
    "output/outas86.c",
    "output/outbin.c",
    "output/outcoff.c",
    "output/outdbg.c",
    "output/outelf.c",
    "output/outform.c",
    "output/outieee.c",
    "output/outlib.c",
    "output/outmacho.c",
    "output/outobj.c",
    "stdlib/snprintf.c",
    "stdlib/strlcpy.c",
    "stdlib/strnlen.c",
    "stdlib/vsnprintf.c",
    "x86/iflag.c",
    "x86/insnsa.c",
    "x86/insnsb.c",
    "x86/insnsn.c",
    "x86/regflags.c",
    "x86/regs.c",
    "x86/regvals.c",
    "zlib/adler32.c",
    "zlib/crc32.c",
    "zlib/infback.c",
    "zlib/inffast.c",
    "zlib/inflate.c",
    "zlib/inftrees.c",
    "zlib/zutil.c",
];

pub const VENDOR_UNITS: [&str; 282] = [
    "vendor/picohttpparser/picohttpparser.c",
    // QuickJS-ng's libregexp, which matches what the compiled matcher cannot.
    "vendor/libregexp/libregexp.c",
    "vendor/libregexp/libunicode.c",
    // PFFFT, Chromium's copy: Web Audio's periodic waves, and the analyser's
    // and convolver's transforms.
    "vendor/pffft/pffft.c",
    // dr_flac, dr_mp3 and stb_vorbis, which are `decodeAudioData` over FLAC,
    // native and in Ogg, over MP3 and over Ogg Vorbis.
    "vendor/dr_libs/dr_flac.c",
    "vendor/dr_libs/dr_mp3.c",
    "vendor/stb/vorbis.c",
    // libopus, which is `decodeAudioData` over Opus and the library Chrome
    // decodes it with, at the commit Chromium pins. These seventy files link
    // a decoder with nothing undefined.
    "vendor/opus/src/opus.c", "vendor/opus/src/opus_decoder.c", "vendor/opus/src/extensions.c",
    "vendor/opus/src/opus_multistream.c", "vendor/opus/src/opus_multistream_decoder.c",
    "vendor/opus/src/opus_projection_decoder.c", "vendor/opus/src/mapping_matrix.c",
    "vendor/opus/celt/bands.c", "vendor/opus/celt/celt.c", "vendor/opus/celt/celt_decoder.c",
    "vendor/opus/celt/cwrs.c", "vendor/opus/celt/entcode.c", "vendor/opus/celt/entdec.c",
    "vendor/opus/celt/entenc.c", "vendor/opus/celt/kiss_fft.c", "vendor/opus/celt/laplace.c",
    "vendor/opus/celt/mathops.c", "vendor/opus/celt/mdct.c", "vendor/opus/celt/modes.c",
    "vendor/opus/celt/pitch.c", "vendor/opus/celt/celt_lpc.c", "vendor/opus/celt/quant_bands.c",
    "vendor/opus/celt/rate.c", "vendor/opus/celt/vq.c", "vendor/opus/silk/CNG.c",
    "vendor/opus/silk/code_signs.c", "vendor/opus/silk/init_decoder.c",
    "vendor/opus/silk/decode_core.c", "vendor/opus/silk/decode_frame.c",
    "vendor/opus/silk/decode_parameters.c", "vendor/opus/silk/decode_indices.c",
    "vendor/opus/silk/decode_pulses.c", "vendor/opus/silk/decoder_set_fs.c",
    "vendor/opus/silk/dec_API.c", "vendor/opus/silk/gain_quant.c", "vendor/opus/silk/NLSF_decode.c",
    "vendor/opus/silk/PLC.c", "vendor/opus/silk/shell_coder.c", "vendor/opus/silk/tables_gain.c",
    "vendor/opus/silk/tables_LTP.c", "vendor/opus/silk/tables_NLSF_CB_NB_MB.c",
    "vendor/opus/silk/tables_NLSF_CB_WB.c", "vendor/opus/silk/tables_other.c",
    "vendor/opus/silk/tables_pitch_lag.c", "vendor/opus/silk/tables_pulses_per_block.c",
    "vendor/opus/silk/NLSF_unpack.c", "vendor/opus/silk/stereo_MS_to_LR.c",
    "vendor/opus/silk/bwexpander_32.c", "vendor/opus/silk/bwexpander.c",
    "vendor/opus/silk/decode_pitch.c", "vendor/opus/silk/lin2log.c", "vendor/opus/silk/log2lin.c",
    "vendor/opus/silk/LPC_analysis_filter.c", "vendor/opus/silk/LPC_inv_pred_gain.c",
    "vendor/opus/silk/table_LSF_cos.c", "vendor/opus/silk/NLSF2A.c",
    "vendor/opus/silk/NLSF_stabilize.c", "vendor/opus/silk/pitch_est_tables.c",
    "vendor/opus/silk/resampler.c", "vendor/opus/silk/resampler_down2_3.c",
    "vendor/opus/silk/resampler_down2.c", "vendor/opus/silk/resampler_private_AR2.c",
    "vendor/opus/silk/resampler_private_down_FIR.c", "vendor/opus/silk/resampler_private_IIR_FIR.c",
    "vendor/opus/silk/resampler_private_up2_HQ.c", "vendor/opus/silk/resampler_rom.c",
    "vendor/opus/silk/sort.c", "vendor/opus/silk/sum_sqr_shift.c",
    "vendor/opus/silk/stereo_decode_pred.c", "vendor/opus/silk/LPC_fit.c",
    // Chromium's x86 kernels, which compile to nothing on another machine.
    // And the encoder, which is WebCodecs' `AudioEncoder`: the float build of
    // the single-stream encoder and the repacketizer, which Chrome encodes
    // with, found the same way.
    "vendor/opus/celt/celt_encoder.c", "vendor/opus/silk/A2NLSF.c",
    "vendor/opus/silk/ana_filt_bank_1.c", "vendor/opus/silk/biquad_alt.c",
    "vendor/opus/silk/check_control_input.c", "vendor/opus/silk/control_audio_bandwidth.c",
    "vendor/opus/silk/control_codec.c", "vendor/opus/silk/control_SNR.c",
    "vendor/opus/silk/enc_API.c", "vendor/opus/silk/encode_indices.c",
    "vendor/opus/silk/encode_pulses.c", "vendor/opus/silk/HP_variable_cutoff.c",
    "vendor/opus/silk/init_encoder.c", "vendor/opus/silk/inner_prod_aligned.c",
    "vendor/opus/silk/interpolate.c", "vendor/opus/silk/LP_variable_cutoff.c",
    "vendor/opus/silk/NLSF_del_dec_quant.c", "vendor/opus/silk/NLSF_encode.c",
    "vendor/opus/silk/NLSF_VQ.c", "vendor/opus/silk/NLSF_VQ_weights_laroia.c",
    "vendor/opus/silk/NSQ.c", "vendor/opus/silk/NSQ_del_dec.c", "vendor/opus/silk/process_NLSFs.c",
    "vendor/opus/silk/quant_LTP_gains.c", "vendor/opus/silk/sigm_Q15.c",
    "vendor/opus/silk/stereo_encode_pred.c", "vendor/opus/silk/stereo_find_predictor.c",
    "vendor/opus/silk/stereo_LR_to_MS.c", "vendor/opus/silk/stereo_quant_pred.c",
    "vendor/opus/silk/VAD.c", "vendor/opus/silk/VQ_WMat_EC.c", "vendor/opus/src/analysis.c",
    "vendor/opus/src/mlp.c", "vendor/opus/src/mlp_data.c", "vendor/opus/src/opus_encoder.c",
    "vendor/opus/src/repacketizer.c", "vendor/opus/silk/float/apply_sine_window_FLP.c",
    "vendor/opus/silk/float/autocorrelation_FLP.c", "vendor/opus/silk/float/burg_modified_FLP.c",
    "vendor/opus/silk/float/bwexpander_FLP.c", "vendor/opus/silk/float/corrMatrix_FLP.c",
    "vendor/opus/silk/float/encode_frame_FLP.c", "vendor/opus/silk/float/energy_FLP.c",
    "vendor/opus/silk/float/find_LPC_FLP.c", "vendor/opus/silk/float/find_LTP_FLP.c",
    "vendor/opus/silk/float/find_pitch_lags_FLP.c", "vendor/opus/silk/float/find_pred_coefs_FLP.c",
    "vendor/opus/silk/float/inner_product_FLP.c", "vendor/opus/silk/float/k2a_FLP.c",
    "vendor/opus/silk/float/LPC_analysis_filter_FLP.c",
    "vendor/opus/silk/float/LPC_inv_pred_gain_FLP.c",
    "vendor/opus/silk/float/LTP_analysis_filter_FLP.c",
    "vendor/opus/silk/float/LTP_scale_ctrl_FLP.c",
    "vendor/opus/silk/float/noise_shape_analysis_FLP.c",
    "vendor/opus/silk/float/pitch_analysis_core_FLP.c",
    "vendor/opus/silk/float/process_gains_FLP.c",
    "vendor/opus/silk/float/regularize_correlations_FLP.c",
    "vendor/opus/silk/float/residual_energy_FLP.c",
    "vendor/opus/silk/float/scale_copy_vector_FLP.c", "vendor/opus/silk/float/scale_vector_FLP.c",
    "vendor/opus/silk/float/schur_FLP.c", "vendor/opus/silk/float/sort_FLP.c",
    "vendor/opus/silk/float/warped_autocorrelation_FLP.c", "vendor/opus/silk/float/wrappers_FLP.c",
    // zlib-ng, which is `node:zlib` and HTTP content encoding: the portable
    // C every target builds, with the x86-64 kernels in `ZLIB_NG_X86` beside
    // it. `runtime/vendor/NOTICE` carries the measurements.
    "vendor/zlib-ng/adler32.c", "vendor/zlib-ng/arch/generic/adler32_c.c",
    "vendor/zlib-ng/arch/generic/chunkset_c.c",
    "vendor/zlib-ng/arch/generic/compare256_c.c",
    "vendor/zlib-ng/arch/generic/crc32_braid_c.c",
    "vendor/zlib-ng/arch/generic/crc32_chorba_c.c",
    "vendor/zlib-ng/arch/generic/slide_hash_c.c", "vendor/zlib-ng/compress.c",
    "vendor/zlib-ng/cpu_features.c", "vendor/zlib-ng/crc32_braid_comb.c",
    "vendor/zlib-ng/crc32.c", "vendor/zlib-ng/deflate.c", "vendor/zlib-ng/deflate_fast.c",
    "vendor/zlib-ng/deflate_huff.c", "vendor/zlib-ng/deflate_medium.c",
    "vendor/zlib-ng/deflate_quick.c", "vendor/zlib-ng/deflate_rle.c",
    "vendor/zlib-ng/deflate_slow.c", "vendor/zlib-ng/deflate_stored.c",
    "vendor/zlib-ng/functable.c", "vendor/zlib-ng/infback.c", "vendor/zlib-ng/inflate.c",
    "vendor/zlib-ng/inftrees.c", "vendor/zlib-ng/insert_string.c", "vendor/zlib-ng/trees.c",
    "vendor/zlib-ng/uncompr.c", "vendor/zlib-ng/zutil.c",
    // nghttp2, which is `node:http2`. MIT, twenty-six plain C files, one
    // hand-written `config.h` of four defines and one generated version
    // header: no cmake, and 151,976 bytes linked into a program that opens a
    // session. `runtime/vendor/NOTICE` carries the comparison.
    "vendor/nghttp2/nghttp2_alpn.c", "vendor/nghttp2/nghttp2_buf.c",
    "vendor/nghttp2/nghttp2_callbacks.c", "vendor/nghttp2/nghttp2_debug.c",
    "vendor/nghttp2/nghttp2_extpri.c", "vendor/nghttp2/nghttp2_frame.c",
    "vendor/nghttp2/nghttp2_hd.c", "vendor/nghttp2/nghttp2_hd_huffman.c",
    "vendor/nghttp2/nghttp2_hd_huffman_data.c", "vendor/nghttp2/nghttp2_helper.c",
    "vendor/nghttp2/nghttp2_http.c", "vendor/nghttp2/nghttp2_map.c",
    "vendor/nghttp2/nghttp2_mem.c", "vendor/nghttp2/nghttp2_option.c",
    "vendor/nghttp2/nghttp2_outbound_item.c", "vendor/nghttp2/nghttp2_pq.c",
    "vendor/nghttp2/nghttp2_priority_spec.c", "vendor/nghttp2/nghttp2_queue.c",
    "vendor/nghttp2/nghttp2_ratelim.c", "vendor/nghttp2/nghttp2_rcbuf.c",
    "vendor/nghttp2/nghttp2_session.c", "vendor/nghttp2/nghttp2_stream.c",
    "vendor/nghttp2/nghttp2_submit.c", "vendor/nghttp2/nghttp2_time.c",
    "vendor/nghttp2/nghttp2_version.c", "vendor/nghttp2/sfparse.c",
    // ngtcp2 and nghttp3, which are `node:quic` and HTTP/3: QUIC's transport
    // and its HTTP mapping, MIT both, plain C with the BoringSSL crypto
    // backend this tree already links. Version headers written from their
    // `.in` files, nghttp2's `config.h` read for the platform, and nghttp3's
    // copy of sfparse taken from nghttp2's: `runtime/vendor/NOTICE` has both.
    "vendor/ngtcp2/ngtcp2_acktr.c", "vendor/ngtcp2/ngtcp2_addr.c", "vendor/ngtcp2/ngtcp2_balloc.c",
    "vendor/ngtcp2/ngtcp2_bbr.c", "vendor/ngtcp2/ngtcp2_buf.c", "vendor/ngtcp2/ngtcp2_callbacks.c",
    "vendor/ngtcp2/ngtcp2_cc.c", "vendor/ngtcp2/ngtcp2_cid.c", "vendor/ngtcp2/ngtcp2_conn.c",
    "vendor/ngtcp2/ngtcp2_conn_info.c", "vendor/ngtcp2/ngtcp2_conv.c",
    "vendor/ngtcp2/ngtcp2_crypto.c", "vendor/ngtcp2/ngtcp2_crypto_boringssl.c",
    "vendor/ngtcp2/ngtcp2_crypto_shared.c", "vendor/ngtcp2/ngtcp2_dcidtr.c",
    "vendor/ngtcp2/ngtcp2_err.c", "vendor/ngtcp2/ngtcp2_fmt.c",
    "vendor/ngtcp2/ngtcp2_frame_chain.c", "vendor/ngtcp2/ngtcp2_gaptr.c",
    "vendor/ngtcp2/ngtcp2_idtr.c", "vendor/ngtcp2/ngtcp2_ksl.c", "vendor/ngtcp2/ngtcp2_log.c",
    "vendor/ngtcp2/ngtcp2_map.c", "vendor/ngtcp2/ngtcp2_mem.c", "vendor/ngtcp2/ngtcp2_objalloc.c",
    "vendor/ngtcp2/ngtcp2_opl.c", "vendor/ngtcp2/ngtcp2_path.c", "vendor/ngtcp2/ngtcp2_pcg.c",
    "vendor/ngtcp2/ngtcp2_pkt.c", "vendor/ngtcp2/ngtcp2_pmtud.c", "vendor/ngtcp2/ngtcp2_ppe.c",
    "vendor/ngtcp2/ngtcp2_pq.c", "vendor/ngtcp2/ngtcp2_pv.c", "vendor/ngtcp2/ngtcp2_qlog.c",
    "vendor/ngtcp2/ngtcp2_range.c", "vendor/ngtcp2/ngtcp2_ratelim.c",
    "vendor/ngtcp2/ngtcp2_ringbuf.c", "vendor/ngtcp2/ngtcp2_rob.c", "vendor/ngtcp2/ngtcp2_rst.c",
    "vendor/ngtcp2/ngtcp2_rtb.c", "vendor/ngtcp2/ngtcp2_settings.c", "vendor/ngtcp2/ngtcp2_str.c",
    "vendor/ngtcp2/ngtcp2_strm.c", "vendor/ngtcp2/ngtcp2_transport_params.c",
    "vendor/ngtcp2/ngtcp2_unreachable.c", "vendor/ngtcp2/ngtcp2_vec.c",
    "vendor/ngtcp2/ngtcp2_version.c", "vendor/ngtcp2/ngtcp2_wf.c",
    "vendor/nghttp3/nghttp3_balloc.c", "vendor/nghttp3/nghttp3_buf.c",
    "vendor/nghttp3/nghttp3_callbacks.c", "vendor/nghttp3/nghttp3_conn.c",
    "vendor/nghttp3/nghttp3_conv.c", "vendor/nghttp3/nghttp3_debug.c",
    "vendor/nghttp3/nghttp3_err.c", "vendor/nghttp3/nghttp3_frame.c",
    "vendor/nghttp3/nghttp3_gaptr.c", "vendor/nghttp3/nghttp3_http.c",
    "vendor/nghttp3/nghttp3_idtr.c", "vendor/nghttp3/nghttp3_ksl.c",
    "vendor/nghttp3/nghttp3_map.c", "vendor/nghttp3/nghttp3_mem.c",
    "vendor/nghttp3/nghttp3_objalloc.c", "vendor/nghttp3/nghttp3_opl.c",
    "vendor/nghttp3/nghttp3_pq.c", "vendor/nghttp3/nghttp3_qpack.c",
    "vendor/nghttp3/nghttp3_qpack_huffman.c", "vendor/nghttp3/nghttp3_qpack_huffman_data.c",
    "vendor/nghttp3/nghttp3_range.c", "vendor/nghttp3/nghttp3_ratelim.c",
    "vendor/nghttp3/nghttp3_rcbuf.c", "vendor/nghttp3/nghttp3_ringbuf.c",
    "vendor/nghttp3/nghttp3_settings.c", "vendor/nghttp3/nghttp3_str.c",
    "vendor/nghttp3/nghttp3_stream.c", "vendor/nghttp3/nghttp3_tnode.c",
    "vendor/nghttp3/nghttp3_unreachable.c", "vendor/nghttp3/nghttp3_vec.c",
    "vendor/nghttp3/nghttp3_version.c",
    // termbox2, which is `tsllvm:tui`. The header is the library and this is
    // the one unit that asks it for the implementation; see the NOTICE beside
    // it for the two patches the vendored copy carries.
    "vendor/termbox2/termbox2.c",
    // raylib, which is `tsllvm:raylib`. Six units, zlib licence, pure C: no
    // libstdc++, which is what makes it compatible with a runtime that goes
    // out of its way not to link one.
    //
    // Every `SUPPORT_FILEFORMAT_*` in `config.h` is on, which is the opposite
    // trim and deliberate: the formats are code that is already vendored, and
    // a game whose textures happen to be JPEG should not meet a refusal that
    // exists only because raylib's default build is sized for a demo.
    "vendor/raylib/rcore.c", "vendor/raylib/rshapes.c",
    "vendor/raylib/rtextures.c", "vendor/raylib/rtext.c",
    "vendor/raylib/rmodels.c", "vendor/raylib/raudio.c",
    // raygui, which is `tsllvm:raylib/gui`. One header, 61 controls, and the
    // reason a tool with a properties panel is a hundred lines of TypeScript.
    // A vendored unit rather than one of ours, so raygui's own warnings are
    // not this project's to answer.
    "vendor/raygui/raygui.c",
    // SQLite, which is `node:sqlite`. One translation unit of 269,668 lines,
    // public domain, generated by `vendor/sqlite/update.sh` rather than taken
    // from the zip sqlite.org publishes: two of the defines only take effect
    // while the parser is being generated. `runtime/vendor/NOTICE` carries the
    // define set, what each half of it measured, and why `THREADSAFE` is 2.
    "vendor/sqlite/sqlite3.c",
];

/// SQLite's defines, which are in `sqlite_defines.rs` beside `Cargo.toml`.
///
/// A file rather than a constant because a build script cannot read a `const`
/// out of the crate it builds, and `crates/sqlcheck/build.rs` compiles the same
/// amalgamation into the compiler so that a statement can be prepared while
/// compiling. What each define is for, and the other three readers, are
/// written there.
pub const SQLITE_DEFINES: [&str; 15] = include!("../../../../sqlite_defines.rs");

/// BoringSSL, which is `node:crypto`, `crypto.subtle`, `node:tls` and
/// `node:https`.
///
/// The list is `gen/sources.json`'s, which is BoringSSL's own manifest and is
/// vendored beside the sources so the next update regenerates this rather than
/// curating it. Three of its targets are taken: `bcm` (the module holding the
/// primitives), `crypto` and `ssl`.
///
/// Nothing here needs cmake, Go or perl, which is what made it vendorable at
/// all: `gen/` holds the pre-generated assembly and error tables that
/// BoringSSL's own build would otherwise produce, so plain clang compiles all
/// 405 of these.
pub const BORINGSSL_UNITS: [&str; 282] = [
    "vendor/boringssl/crypto/aes/aes.cc", "vendor/boringssl/crypto/asn1/a_bitstr.cc",
    "vendor/boringssl/crypto/asn1/a_bool.cc", "vendor/boringssl/crypto/asn1/a_d2i_fp.cc",
    "vendor/boringssl/crypto/asn1/a_dup.cc", "vendor/boringssl/crypto/asn1/a_gentm.cc",
    "vendor/boringssl/crypto/asn1/a_i2d_fp.cc", "vendor/boringssl/crypto/asn1/a_int.cc",
    "vendor/boringssl/crypto/asn1/a_mbstr.cc", "vendor/boringssl/crypto/asn1/a_object.cc",
    "vendor/boringssl/crypto/asn1/a_octet.cc", "vendor/boringssl/crypto/asn1/a_strex.cc",
    "vendor/boringssl/crypto/asn1/a_strnid.cc", "vendor/boringssl/crypto/asn1/a_time.cc",
    "vendor/boringssl/crypto/asn1/a_type.cc", "vendor/boringssl/crypto/asn1/a_utctm.cc",
    "vendor/boringssl/crypto/asn1/asn1_lib.cc", "vendor/boringssl/crypto/asn1/asn1_par.cc",
    "vendor/boringssl/crypto/asn1/asn_pack.cc", "vendor/boringssl/crypto/asn1/f_int.cc",
    "vendor/boringssl/crypto/asn1/f_string.cc", "vendor/boringssl/crypto/asn1/posix_time.cc",
    "vendor/boringssl/crypto/asn1/tasn_dec.cc", "vendor/boringssl/crypto/asn1/tasn_enc.cc",
    "vendor/boringssl/crypto/asn1/tasn_fre.cc", "vendor/boringssl/crypto/asn1/tasn_new.cc",
    "vendor/boringssl/crypto/asn1/tasn_typ.cc", "vendor/boringssl/crypto/asn1/tasn_utl.cc",
    "vendor/boringssl/crypto/base64/base64.cc", "vendor/boringssl/crypto/bio/bio.cc",
    "vendor/boringssl/crypto/bio/bio_mem.cc", "vendor/boringssl/crypto/bio/connect.cc",
    "vendor/boringssl/crypto/bio/errno.cc", "vendor/boringssl/crypto/bio/fd.cc",
    "vendor/boringssl/crypto/bio/file.cc", "vendor/boringssl/crypto/bio/hexdump.cc",
    "vendor/boringssl/crypto/bio/pair.cc", "vendor/boringssl/crypto/bio/printf.cc",
    "vendor/boringssl/crypto/bio/socket.cc", "vendor/boringssl/crypto/bio/socket_helper.cc",
    "vendor/boringssl/crypto/blake2/blake2.cc", "vendor/boringssl/crypto/bn/bn_asn1.cc",
    "vendor/boringssl/crypto/bn/convert.cc", "vendor/boringssl/crypto/bn/div.cc",
    "vendor/boringssl/crypto/bn/exponentiation.cc", "vendor/boringssl/crypto/bn/sqrt.cc",
    "vendor/boringssl/crypto/buf/buf.cc", "vendor/boringssl/crypto/bytestring/asn1_compat.cc",
    "vendor/boringssl/crypto/bytestring/ber.cc", "vendor/boringssl/crypto/bytestring/cbb.cc",
    "vendor/boringssl/crypto/bytestring/cbs.cc", "vendor/boringssl/crypto/bytestring/unicode.cc",
    "vendor/boringssl/crypto/chacha/chacha.cc", "vendor/boringssl/crypto/cipher/derive_key.cc",
    "vendor/boringssl/crypto/cipher/e_aesctrhmac.cc",
    "vendor/boringssl/crypto/cipher/e_aeseax.cc",
    "vendor/boringssl/crypto/cipher/e_aesgcmsiv.cc",
    "vendor/boringssl/crypto/cipher/e_chacha20poly1305.cc",
    "vendor/boringssl/crypto/cipher/e_des.cc", "vendor/boringssl/crypto/cipher/e_null.cc",
    "vendor/boringssl/crypto/cipher/e_rc2.cc", "vendor/boringssl/crypto/cipher/e_rc4.cc",
    "vendor/boringssl/crypto/cipher/e_tls.cc", "vendor/boringssl/crypto/cipher/get_cipher.cc",
    "vendor/boringssl/crypto/cipher/tls_cbc.cc", "vendor/boringssl/crypto/cms/cms.cc",
    "vendor/boringssl/crypto/conf/conf.cc", "vendor/boringssl/crypto/cpu_aarch64_apple.cc",
    "vendor/boringssl/crypto/cpu_aarch64_fuchsia.cc",
    "vendor/boringssl/crypto/cpu_aarch64_linux.cc",
    "vendor/boringssl/crypto/cpu_aarch64_openbsd.cc",
    "vendor/boringssl/crypto/cpu_aarch64_sysreg.cc",
    "vendor/boringssl/crypto/cpu_aarch64_win.cc", "vendor/boringssl/crypto/cpu_arm_freebsd.cc",
    "vendor/boringssl/crypto/cpu_arm_linux.cc", "vendor/boringssl/crypto/cpu_intel.cc",
    "vendor/boringssl/crypto/crypto.cc", "vendor/boringssl/crypto/curve25519/curve25519.cc",
    "vendor/boringssl/crypto/curve25519/curve25519_64_adx.cc",
    "vendor/boringssl/crypto/curve25519/spake25519.cc", "vendor/boringssl/crypto/des/des.cc",
    "vendor/boringssl/crypto/dh/dh_asn1.cc", "vendor/boringssl/crypto/dh/params.cc",
    "vendor/boringssl/crypto/digest/digest_extra.cc", "vendor/boringssl/crypto/dsa/dsa.cc",
    "vendor/boringssl/crypto/dsa/dsa_asn1.cc", "vendor/boringssl/crypto/ec/ec_asn1.cc",
    "vendor/boringssl/crypto/ec/ec_derive.cc", "vendor/boringssl/crypto/ec/hash_to_curve.cc",
    "vendor/boringssl/crypto/ecdh/ecdh.cc", "vendor/boringssl/crypto/ecdsa/ecdsa_asn1.cc",
    "vendor/boringssl/crypto/ecdsa/ecdsa_p1363.cc", "vendor/boringssl/crypto/engine/engine.cc",
    "vendor/boringssl/crypto/err/err.cc", "vendor/boringssl/crypto/evp/evp.cc",
    "vendor/boringssl/crypto/evp/evp_asn1.cc", "vendor/boringssl/crypto/evp/evp_ctx.cc",
    "vendor/boringssl/crypto/evp/evp_kem.cc", "vendor/boringssl/crypto/evp/p_dh.cc",
    "vendor/boringssl/crypto/evp/p_dsa.cc", "vendor/boringssl/crypto/evp/p_ec.cc",
    "vendor/boringssl/crypto/evp/p_ed25519.cc", "vendor/boringssl/crypto/evp/p_hkdf.cc",
    "vendor/boringssl/crypto/evp/p_mldsa.cc", "vendor/boringssl/crypto/evp/p_mlkem.cc",
    "vendor/boringssl/crypto/evp/p_rsa.cc", "vendor/boringssl/crypto/evp/p_x25519.cc",
    "vendor/boringssl/crypto/evp/p_xwing.cc", "vendor/boringssl/crypto/evp/pbkdf.cc",
    "vendor/boringssl/crypto/evp/print.cc", "vendor/boringssl/crypto/evp/scrypt.cc",
    "vendor/boringssl/crypto/evp/sign.cc", "vendor/boringssl/crypto/ex_data.cc",
    "vendor/boringssl/crypto/fipsmodule/bcm.cc",
    "vendor/boringssl/crypto/fipsmodule/fips_shared_support.cc",
    "vendor/boringssl/crypto/fuzzer_mode.cc", "vendor/boringssl/crypto/hpke/hpke.cc",
    "vendor/boringssl/crypto/hrss/hrss.cc", "vendor/boringssl/crypto/lhash/lhash.cc",
    "vendor/boringssl/crypto/md4/md4.cc", "vendor/boringssl/crypto/md5/md5.cc",
    "vendor/boringssl/crypto/mem.cc", "vendor/boringssl/crypto/mldsa/mldsa.cc",
    "vendor/boringssl/crypto/mlkem/mlkem.cc", "vendor/boringssl/crypto/obj/obj.cc",
    "vendor/boringssl/crypto/obj/obj_xref.cc", "vendor/boringssl/crypto/pem/pem_all.cc",
    "vendor/boringssl/crypto/pem/pem_info.cc", "vendor/boringssl/crypto/pem/pem_lib.cc",
    "vendor/boringssl/crypto/pem/pem_oth.cc", "vendor/boringssl/crypto/pem/pem_pk8.cc",
    "vendor/boringssl/crypto/pem/pem_pkey.cc", "vendor/boringssl/crypto/pem/pem_x509.cc",
    "vendor/boringssl/crypto/pem/pem_xaux.cc", "vendor/boringssl/crypto/pkcs7/pkcs7.cc",
    "vendor/boringssl/crypto/pkcs7/pkcs7_x509.cc", "vendor/boringssl/crypto/pkcs8/p5_pbev2.cc",
    "vendor/boringssl/crypto/pkcs8/pkcs8.cc", "vendor/boringssl/crypto/pkcs8/pkcs8_x509.cc",
    "vendor/boringssl/crypto/poly1305/poly1305.cc",
    "vendor/boringssl/crypto/poly1305/poly1305_arm.cc",
    "vendor/boringssl/crypto/poly1305/poly1305_vec.cc", "vendor/boringssl/crypto/pool/pool.cc",
    "vendor/boringssl/crypto/rand/deterministic.cc",
    "vendor/boringssl/crypto/rand/fork_detect.cc", "vendor/boringssl/crypto/rand/forkunsafe.cc",
    "vendor/boringssl/crypto/rand/getentropy.cc", "vendor/boringssl/crypto/rand/ios.cc",
    "vendor/boringssl/crypto/rand/rand.cc", "vendor/boringssl/crypto/rand/trusty.cc",
    "vendor/boringssl/crypto/rand/urandom.cc", "vendor/boringssl/crypto/rand/windows.cc",
    "vendor/boringssl/crypto/rc4/rc4.cc", "vendor/boringssl/crypto/refcount.cc",
    "vendor/boringssl/crypto/rsa/rsa_asn1.cc", "vendor/boringssl/crypto/rsa/rsa_crypt.cc",
    "vendor/boringssl/crypto/rsa/rsa_extra.cc", "vendor/boringssl/crypto/rsa/rsa_print.cc",
    "vendor/boringssl/crypto/sha/sha1.cc", "vendor/boringssl/crypto/sha/sha256.cc",
    "vendor/boringssl/crypto/sha/sha512.cc", "vendor/boringssl/crypto/siphash/siphash.cc",
    "vendor/boringssl/crypto/slhdsa/slhdsa.cc",
    "vendor/boringssl/crypto/spake2plus/spake2plus.cc", "vendor/boringssl/crypto/stack/stack.cc",
    "vendor/boringssl/crypto/thread.cc", "vendor/boringssl/crypto/thread_none.cc",
    "vendor/boringssl/crypto/thread_pthread.cc", "vendor/boringssl/crypto/thread_win.cc",
    "vendor/boringssl/crypto/trust_token/pmbtoken.cc",
    "vendor/boringssl/crypto/trust_token/trust_token.cc",
    "vendor/boringssl/crypto/trust_token/voprf.cc", "vendor/boringssl/crypto/x509/a_digest.cc",
    "vendor/boringssl/crypto/x509/a_sign.cc", "vendor/boringssl/crypto/x509/a_verify.cc",
    "vendor/boringssl/crypto/x509/algorithm.cc", "vendor/boringssl/crypto/x509/asn1_gen.cc",
    "vendor/boringssl/crypto/x509/by_dir.cc", "vendor/boringssl/crypto/x509/by_file.cc",
    "vendor/boringssl/crypto/x509/i2d_pr.cc", "vendor/boringssl/crypto/x509/name_print.cc",
    "vendor/boringssl/crypto/x509/policy.cc", "vendor/boringssl/crypto/x509/rsa_pss.cc",
    "vendor/boringssl/crypto/x509/t_crl.cc", "vendor/boringssl/crypto/x509/t_req.cc",
    "vendor/boringssl/crypto/x509/t_x509.cc", "vendor/boringssl/crypto/x509/t_x509a.cc",
    "vendor/boringssl/crypto/x509/v3_akey.cc", "vendor/boringssl/crypto/x509/v3_akeya.cc",
    "vendor/boringssl/crypto/x509/v3_alt.cc", "vendor/boringssl/crypto/x509/v3_bcons.cc",
    "vendor/boringssl/crypto/x509/v3_bitst.cc", "vendor/boringssl/crypto/x509/v3_conf.cc",
    "vendor/boringssl/crypto/x509/v3_cpols.cc", "vendor/boringssl/crypto/x509/v3_crld.cc",
    "vendor/boringssl/crypto/x509/v3_enum.cc", "vendor/boringssl/crypto/x509/v3_extku.cc",
    "vendor/boringssl/crypto/x509/v3_genn.cc", "vendor/boringssl/crypto/x509/v3_ia5.cc",
    "vendor/boringssl/crypto/x509/v3_info.cc", "vendor/boringssl/crypto/x509/v3_int.cc",
    "vendor/boringssl/crypto/x509/v3_lib.cc", "vendor/boringssl/crypto/x509/v3_ncons.cc",
    "vendor/boringssl/crypto/x509/v3_ocsp.cc", "vendor/boringssl/crypto/x509/v3_pcons.cc",
    "vendor/boringssl/crypto/x509/v3_pmaps.cc", "vendor/boringssl/crypto/x509/v3_prn.cc",
    "vendor/boringssl/crypto/x509/v3_purp.cc", "vendor/boringssl/crypto/x509/v3_skey.cc",
    "vendor/boringssl/crypto/x509/v3_utl.cc", "vendor/boringssl/crypto/x509/x509.cc",
    "vendor/boringssl/crypto/x509/x509_att.cc", "vendor/boringssl/crypto/x509/x509_cmp.cc",
    "vendor/boringssl/crypto/x509/x509_d2.cc", "vendor/boringssl/crypto/x509/x509_def.cc",
    "vendor/boringssl/crypto/x509/x509_ext.cc", "vendor/boringssl/crypto/x509/x509_lu.cc",
    "vendor/boringssl/crypto/x509/x509_mtc.cc", "vendor/boringssl/crypto/x509/x509_obj.cc",
    "vendor/boringssl/crypto/x509/x509_req.cc", "vendor/boringssl/crypto/x509/x509_set.cc",
    "vendor/boringssl/crypto/x509/x509_trs.cc", "vendor/boringssl/crypto/x509/x509_txt.cc",
    "vendor/boringssl/crypto/x509/x509_v3.cc", "vendor/boringssl/crypto/x509/x509_vfy.cc",
    "vendor/boringssl/crypto/x509/x509_vpm.cc", "vendor/boringssl/crypto/x509/x509cset.cc",
    "vendor/boringssl/crypto/x509/x509name.cc", "vendor/boringssl/crypto/x509/x509rset.cc",
    "vendor/boringssl/crypto/x509/x509spki.cc", "vendor/boringssl/crypto/x509/x_algor.cc",
    "vendor/boringssl/crypto/x509/x_all.cc", "vendor/boringssl/crypto/x509/x_attrib.cc",
    "vendor/boringssl/crypto/x509/x_crl.cc", "vendor/boringssl/crypto/x509/x_exten.cc",
    "vendor/boringssl/crypto/x509/x_name.cc", "vendor/boringssl/crypto/x509/x_pubkey.cc",
    "vendor/boringssl/crypto/x509/x_req.cc", "vendor/boringssl/crypto/x509/x_sig.cc",
    "vendor/boringssl/crypto/x509/x_spki.cc", "vendor/boringssl/crypto/x509/x_x509.cc",
    "vendor/boringssl/crypto/x509/x_x509a.cc", "vendor/boringssl/crypto/xwing/xwing.cc",
    "vendor/boringssl/gen/crypto/err_data.cc", "vendor/boringssl/ssl/bio_ssl.cc",
    "vendor/boringssl/ssl/d1_both.cc", "vendor/boringssl/ssl/d1_lib.cc",
    "vendor/boringssl/ssl/d1_pkt.cc", "vendor/boringssl/ssl/d1_srtp.cc",
    "vendor/boringssl/ssl/dtls_method.cc", "vendor/boringssl/ssl/dtls_record.cc",
    "vendor/boringssl/ssl/encrypted_client_hello.cc", "vendor/boringssl/ssl/extensions.cc",
    "vendor/boringssl/ssl/handoff.cc", "vendor/boringssl/ssl/handshake.cc",
    "vendor/boringssl/ssl/handshake_client.cc", "vendor/boringssl/ssl/handshake_server.cc",
    "vendor/boringssl/ssl/s3_both.cc", "vendor/boringssl/ssl/s3_lib.cc",
    "vendor/boringssl/ssl/s3_pkt.cc", "vendor/boringssl/ssl/ssl_aead_ctx.cc",
    "vendor/boringssl/ssl/ssl_asn1.cc", "vendor/boringssl/ssl/ssl_buffer.cc",
    "vendor/boringssl/ssl/ssl_cert.cc", "vendor/boringssl/ssl/ssl_cipher.cc",
    "vendor/boringssl/ssl/ssl_credential.cc", "vendor/boringssl/ssl/ssl_file.cc",
    "vendor/boringssl/ssl/ssl_key_share.cc", "vendor/boringssl/ssl/ssl_lib.cc",
    "vendor/boringssl/ssl/ssl_privkey.cc", "vendor/boringssl/ssl/ssl_session.cc",
    "vendor/boringssl/ssl/ssl_stat.cc", "vendor/boringssl/ssl/ssl_transcript.cc",
    "vendor/boringssl/ssl/ssl_versions.cc", "vendor/boringssl/ssl/ssl_x509.cc",
    "vendor/boringssl/ssl/t1_enc.cc", "vendor/boringssl/ssl/tls13_both.cc",
    "vendor/boringssl/ssl/tls13_client.cc", "vendor/boringssl/ssl/tls13_enc.cc",
    "vendor/boringssl/ssl/tls13_server.cc", "vendor/boringssl/ssl/tls_method.cc",
    "vendor/boringssl/ssl/tls_record.cc"
];

/// The assembly beside it, which is where the speed is: SHA on the SHA
/// extensions, AES-GCM on VAES, and the bignum cores.
///
/// Every one of these is compiled on every platform, because each guards
/// itself (`#if !defined(OPENSSL_NO_ASM) && defined(OPENSSL_X86_64) &&
/// defined(__ELF__)`) and the ones that do not apply produce an empty object.
/// That is why there is no per-platform list here to rot.
pub const BORINGSSL_ASM: [&str; 125] = [
    "vendor/boringssl/crypto/curve25519/asm/x25519-asm-arm.S",
    "vendor/boringssl/crypto/hrss/asm/poly_rq_mul.S",
    "vendor/boringssl/crypto/poly1305/poly1305_arm_asm.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx2-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx2-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx512-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx512-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aesni-gcm-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aesni-gcm-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aesni-x86-apple.S", "vendor/boringssl/gen/bcm/aesni-x86-linux.S",
    "vendor/boringssl/gen/bcm/aesni-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aesni-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aesv8-armv7-linux.S",
    "vendor/boringssl/gen/bcm/aesv8-armv8-apple.S",
    "vendor/boringssl/gen/bcm/aesv8-armv8-linux.S", "vendor/boringssl/gen/bcm/aesv8-armv8-win.S",
    "vendor/boringssl/gen/bcm/aesv8-gcm-armv8-apple.S",
    "vendor/boringssl/gen/bcm/aesv8-gcm-armv8-linux.S",
    "vendor/boringssl/gen/bcm/aesv8-gcm-armv8-win.S",
    "vendor/boringssl/gen/bcm/armv4-mont-linux.S", "vendor/boringssl/gen/bcm/armv8-mont-apple.S",
    "vendor/boringssl/gen/bcm/armv8-mont-linux.S", "vendor/boringssl/gen/bcm/armv8-mont-win.S",
    "vendor/boringssl/gen/bcm/bn-586-apple.S", "vendor/boringssl/gen/bcm/bn-586-linux.S",
    "vendor/boringssl/gen/bcm/bn-armv8-apple.S", "vendor/boringssl/gen/bcm/bn-armv8-linux.S",
    "vendor/boringssl/gen/bcm/bn-armv8-win.S", "vendor/boringssl/gen/bcm/bsaes-armv7-linux.S",
    "vendor/boringssl/gen/bcm/co-586-apple.S", "vendor/boringssl/gen/bcm/co-586-linux.S",
    "vendor/boringssl/gen/bcm/ghash-armv4-linux.S",
    "vendor/boringssl/gen/bcm/ghash-neon-armv8-apple.S",
    "vendor/boringssl/gen/bcm/ghash-neon-armv8-linux.S",
    "vendor/boringssl/gen/bcm/ghash-neon-armv8-win.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86-apple.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86-linux.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/ghash-x86-apple.S", "vendor/boringssl/gen/bcm/ghash-x86-linux.S",
    "vendor/boringssl/gen/bcm/ghash-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/ghash-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv7-linux.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv8-apple.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv8-linux.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv8-win.S",
    "vendor/boringssl/gen/bcm/p256-armv8-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256-armv8-asm-linux.S",
    "vendor/boringssl/gen/bcm/p256-armv8-asm-win.S",
    "vendor/boringssl/gen/bcm/p256-x86_64-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256-x86_64-asm-linux.S",
    "vendor/boringssl/gen/bcm/p256_beeu-armv8-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256_beeu-armv8-asm-linux.S",
    "vendor/boringssl/gen/bcm/p256_beeu-armv8-asm-win.S",
    "vendor/boringssl/gen/bcm/p256_beeu-x86_64-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256_beeu-x86_64-asm-linux.S",
    "vendor/boringssl/gen/bcm/rdrand-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/rdrand-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/rsaz-avx2-apple.S", "vendor/boringssl/gen/bcm/rsaz-avx2-linux.S",
    "vendor/boringssl/gen/bcm/sha1-586-apple.S", "vendor/boringssl/gen/bcm/sha1-586-linux.S",
    "vendor/boringssl/gen/bcm/sha1-armv4-large-linux.S",
    "vendor/boringssl/gen/bcm/sha1-armv8-apple.S", "vendor/boringssl/gen/bcm/sha1-armv8-linux.S",
    "vendor/boringssl/gen/bcm/sha1-armv8-win.S", "vendor/boringssl/gen/bcm/sha1-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha1-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/sha256-586-apple.S", "vendor/boringssl/gen/bcm/sha256-586-linux.S",
    "vendor/boringssl/gen/bcm/sha256-armv4-linux.S",
    "vendor/boringssl/gen/bcm/sha256-armv8-apple.S",
    "vendor/boringssl/gen/bcm/sha256-armv8-linux.S",
    "vendor/boringssl/gen/bcm/sha256-armv8-win.S",
    "vendor/boringssl/gen/bcm/sha256-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha256-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/sha512-586-apple.S", "vendor/boringssl/gen/bcm/sha512-586-linux.S",
    "vendor/boringssl/gen/bcm/sha512-armv4-linux.S",
    "vendor/boringssl/gen/bcm/sha512-armv8-apple.S",
    "vendor/boringssl/gen/bcm/sha512-armv8-linux.S",
    "vendor/boringssl/gen/bcm/sha512-armv8-win.S",
    "vendor/boringssl/gen/bcm/sha512-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha512-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/sha512-avx2-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha512-avx2-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/vpaes-armv7-linux.S",
    "vendor/boringssl/gen/bcm/vpaes-armv8-apple.S",
    "vendor/boringssl/gen/bcm/vpaes-armv8-linux.S", "vendor/boringssl/gen/bcm/vpaes-armv8-win.S",
    "vendor/boringssl/gen/bcm/vpaes-x86-apple.S", "vendor/boringssl/gen/bcm/vpaes-x86-linux.S",
    "vendor/boringssl/gen/bcm/vpaes-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/vpaes-x86_64-linux.S", "vendor/boringssl/gen/bcm/x86-mont-apple.S",
    "vendor/boringssl/gen/bcm/x86-mont-linux.S", "vendor/boringssl/gen/bcm/x86_64-mont-apple.S",
    "vendor/boringssl/gen/bcm/x86_64-mont-linux.S",
    "vendor/boringssl/gen/bcm/x86_64-mont5-apple.S",
    "vendor/boringssl/gen/bcm/x86_64-mont5-linux.S",
    "vendor/boringssl/gen/crypto/aes128gcmsiv-x86_64-apple.S",
    "vendor/boringssl/gen/crypto/aes128gcmsiv-x86_64-linux.S",
    "vendor/boringssl/gen/crypto/chacha-armv4-linux.S",
    "vendor/boringssl/gen/crypto/chacha-armv8-apple.S",
    "vendor/boringssl/gen/crypto/chacha-armv8-linux.S",
    "vendor/boringssl/gen/crypto/chacha-armv8-win.S",
    "vendor/boringssl/gen/crypto/chacha-x86-apple.S",
    "vendor/boringssl/gen/crypto/chacha-x86-linux.S",
    "vendor/boringssl/gen/crypto/chacha-x86_64-apple.S",
    "vendor/boringssl/gen/crypto/chacha-x86_64-linux.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_armv8-apple.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_armv8-linux.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_armv8-win.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_x86_64-apple.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_x86_64-linux.S",
    "vendor/boringssl/gen/crypto/md5-586-apple.S", "vendor/boringssl/gen/crypto/md5-586-linux.S",
    "vendor/boringssl/gen/crypto/md5-x86_64-apple.S",
    "vendor/boringssl/gen/crypto/md5-x86_64-linux.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_curve25519_adx_mul.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_curve25519_adx_square.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_p256_adx_mul.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_p256_adx_sqr.S"
];

/// ICU4C's two libraries, which are what `Intl` is.
///
/// The lists are `common/sources.txt` and `i18n/sources.txt` read in order,
/// and both manifests are vendored beside the sources so the next upgrade
/// regenerates this rather than curating it, exactly as BoringSSL's
/// `gen/sources.json` does. Nothing here needs ICU's configure: `platform.h`
/// is checked in rather than generated, so the only thing its build system
/// contributes is one define per library, which `objects` passes.
///
/// Whole rather than pared down. What a program does not reach costs it
/// nothing, the archive being taken a member at a time and `--gc-sections`
/// taking the rest. `NEXT-ICU.md` has the two axes `--icu` slices along, and
/// neither of them is a shorter list than this: the code axis was measured at
/// 4,136 bytes of 2,374,912 and declined.
pub const ICU_UNITS: [&str; 457] = [
    // ICU's own empty package, which is here for the archive's sake rather
    // than for any program's. A program that reaches `Intl` carries its own
    // sliced package and defines `icudt78_dat` before the archive is read, so
    // this member is never taken; the runtime's C tests link every unit and
    // define none, and without it they do not link at all.
    "vendor/icu/stubdata/stubdata.cpp",
    "vendor/icu/common/appendable.cpp", "vendor/icu/common/bmpset.cpp",
    "vendor/icu/common/brkeng.cpp", "vendor/icu/common/brkiter.cpp",
    "vendor/icu/common/bytesinkutil.cpp", "vendor/icu/common/bytestream.cpp",
    "vendor/icu/common/bytestrie.cpp", "vendor/icu/common/bytestriebuilder.cpp",
    "vendor/icu/common/bytestrieiterator.cpp", "vendor/icu/common/caniter.cpp",
    "vendor/icu/common/characterproperties.cpp", "vendor/icu/common/chariter.cpp",
    "vendor/icu/common/charstr.cpp", "vendor/icu/common/cmemory.cpp", "vendor/icu/common/cstr.cpp",
    "vendor/icu/common/cstring.cpp", "vendor/icu/common/cwchar.cpp",
    "vendor/icu/common/dictbe.cpp", "vendor/icu/common/dictionarydata.cpp",
    "vendor/icu/common/dtintrv.cpp", "vendor/icu/common/edits.cpp",
    "vendor/icu/common/emojiprops.cpp", "vendor/icu/common/errorcode.cpp",
    "vendor/icu/common/filteredbrk.cpp", "vendor/icu/common/filterednormalizer2.cpp",
    "vendor/icu/common/fixedstring.cpp", "vendor/icu/common/icudataver.cpp",
    "vendor/icu/common/icuplug.cpp", "vendor/icu/common/loadednormalizer2impl.cpp",
    "vendor/icu/common/localebuilder.cpp", "vendor/icu/common/localematcher.cpp",
    "vendor/icu/common/localeprioritylist.cpp", "vendor/icu/common/locavailable.cpp",
    "vendor/icu/common/locbased.cpp", "vendor/icu/common/locdispnames.cpp",
    "vendor/icu/common/locdistance.cpp", "vendor/icu/common/locdspnm.cpp",
    "vendor/icu/common/locid.cpp", "vendor/icu/common/loclikely.cpp",
    "vendor/icu/common/loclikelysubtags.cpp", "vendor/icu/common/locmap.cpp",
    "vendor/icu/common/locresdata.cpp", "vendor/icu/common/locutil.cpp",
    "vendor/icu/common/lsr.cpp", "vendor/icu/common/lstmbe.cpp",
    "vendor/icu/common/messagepattern.cpp", "vendor/icu/common/mlbe.cpp",
    "vendor/icu/common/normalizer2.cpp", "vendor/icu/common/normalizer2impl.cpp",
    "vendor/icu/common/normlzr.cpp", "vendor/icu/common/parsepos.cpp",
    "vendor/icu/common/patternprops.cpp", "vendor/icu/common/pluralmap.cpp",
    "vendor/icu/common/propname.cpp", "vendor/icu/common/propsvec.cpp",
    "vendor/icu/common/punycode.cpp", "vendor/icu/common/putil.cpp", "vendor/icu/common/rbbi.cpp",
    "vendor/icu/common/rbbi_cache.cpp", "vendor/icu/common/rbbidata.cpp",
    "vendor/icu/common/rbbinode.cpp", "vendor/icu/common/rbbirb.cpp",
    "vendor/icu/common/rbbiscan.cpp", "vendor/icu/common/rbbisetb.cpp",
    "vendor/icu/common/rbbistbl.cpp", "vendor/icu/common/rbbitblb.cpp",
    "vendor/icu/common/resbund.cpp", "vendor/icu/common/resbund_cnv.cpp",
    "vendor/icu/common/resource.cpp", "vendor/icu/common/restrace.cpp",
    "vendor/icu/common/ruleiter.cpp", "vendor/icu/common/schriter.cpp",
    "vendor/icu/common/serv.cpp", "vendor/icu/common/servlk.cpp", "vendor/icu/common/servlkf.cpp",
    "vendor/icu/common/servls.cpp", "vendor/icu/common/servnotf.cpp",
    "vendor/icu/common/servrbf.cpp", "vendor/icu/common/servslkf.cpp",
    "vendor/icu/common/sharedobject.cpp", "vendor/icu/common/simpleformatter.cpp",
    "vendor/icu/common/static_unicode_sets.cpp", "vendor/icu/common/stringpiece.cpp",
    "vendor/icu/common/stringtriebuilder.cpp", "vendor/icu/common/uarrsort.cpp",
    "vendor/icu/common/ubidi.cpp", "vendor/icu/common/ubidi_props.cpp",
    "vendor/icu/common/ubidiln.cpp", "vendor/icu/common/ubiditransform.cpp",
    "vendor/icu/common/ubidiwrt.cpp", "vendor/icu/common/ubrk.cpp", "vendor/icu/common/ucase.cpp",
    "vendor/icu/common/ucasemap.cpp", "vendor/icu/common/ucasemap_titlecase_brkiter.cpp",
    "vendor/icu/common/ucat.cpp", "vendor/icu/common/uchar.cpp",
    "vendor/icu/common/ucharstrie.cpp", "vendor/icu/common/ucharstriebuilder.cpp",
    "vendor/icu/common/ucharstrieiterator.cpp", "vendor/icu/common/uchriter.cpp",
    "vendor/icu/common/ucln_cmn.cpp", "vendor/icu/common/ucmndata.cpp",
    "vendor/icu/common/ucnv.cpp", "vendor/icu/common/ucnv2022.cpp",
    "vendor/icu/common/ucnv_bld.cpp", "vendor/icu/common/ucnv_cb.cpp",
    "vendor/icu/common/ucnv_cnv.cpp", "vendor/icu/common/ucnv_ct.cpp",
    "vendor/icu/common/ucnv_err.cpp", "vendor/icu/common/ucnv_ext.cpp",
    "vendor/icu/common/ucnv_io.cpp", "vendor/icu/common/ucnv_lmb.cpp",
    "vendor/icu/common/ucnv_set.cpp", "vendor/icu/common/ucnv_u16.cpp",
    "vendor/icu/common/ucnv_u32.cpp", "vendor/icu/common/ucnv_u7.cpp",
    "vendor/icu/common/ucnv_u8.cpp", "vendor/icu/common/ucnvbocu.cpp",
    "vendor/icu/common/ucnvdisp.cpp", "vendor/icu/common/ucnvhz.cpp",
    "vendor/icu/common/ucnvisci.cpp", "vendor/icu/common/ucnvlat1.cpp",
    "vendor/icu/common/ucnvmbcs.cpp", "vendor/icu/common/ucnvscsu.cpp",
    "vendor/icu/common/ucnvsel.cpp", "vendor/icu/common/ucol_swp.cpp",
    "vendor/icu/common/ucptrie.cpp", "vendor/icu/common/ucurr.cpp", "vendor/icu/common/udata.cpp",
    "vendor/icu/common/udatamem.cpp", "vendor/icu/common/udataswp.cpp",
    "vendor/icu/common/uenum.cpp", "vendor/icu/common/uhash.cpp", "vendor/icu/common/uhash_us.cpp",
    "vendor/icu/common/uidna.cpp", "vendor/icu/common/uinit.cpp", "vendor/icu/common/uinvchar.cpp",
    "vendor/icu/common/uiter.cpp", "vendor/icu/common/ulist.cpp", "vendor/icu/common/uloc.cpp",
    "vendor/icu/common/uloc_keytype.cpp", "vendor/icu/common/uloc_tag.cpp",
    "vendor/icu/common/ulocale.cpp", "vendor/icu/common/ulocbuilder.cpp",
    "vendor/icu/common/umapfile.cpp", "vendor/icu/common/umath.cpp",
    "vendor/icu/common/umutablecptrie.cpp", "vendor/icu/common/umutex.cpp",
    "vendor/icu/common/unames.cpp", "vendor/icu/common/unifiedcache.cpp",
    "vendor/icu/common/unifilt.cpp", "vendor/icu/common/unifunct.cpp",
    "vendor/icu/common/uniset.cpp", "vendor/icu/common/uniset_closure.cpp",
    "vendor/icu/common/uniset_props.cpp", "vendor/icu/common/unisetspan.cpp",
    "vendor/icu/common/unistr.cpp", "vendor/icu/common/unistr_case.cpp",
    "vendor/icu/common/unistr_case_locale.cpp", "vendor/icu/common/unistr_cnv.cpp",
    "vendor/icu/common/unistr_props.cpp", "vendor/icu/common/unistr_titlecase_brkiter.cpp",
    "vendor/icu/common/unorm.cpp", "vendor/icu/common/unormcmp.cpp",
    "vendor/icu/common/uobject.cpp", "vendor/icu/common/uprops.cpp",
    "vendor/icu/common/ures_cnv.cpp", "vendor/icu/common/uresbund.cpp",
    "vendor/icu/common/uresdata.cpp", "vendor/icu/common/usc_impl.cpp",
    "vendor/icu/common/uscript.cpp", "vendor/icu/common/uscript_props.cpp",
    "vendor/icu/common/uset.cpp", "vendor/icu/common/uset_props.cpp",
    "vendor/icu/common/usetiter.cpp", "vendor/icu/common/ushape.cpp",
    "vendor/icu/common/usprep.cpp", "vendor/icu/common/ustack.cpp",
    "vendor/icu/common/ustr_cnv.cpp", "vendor/icu/common/ustr_titlecase_brkiter.cpp",
    "vendor/icu/common/ustr_wcs.cpp", "vendor/icu/common/ustrcase.cpp",
    "vendor/icu/common/ustrcase_locale.cpp", "vendor/icu/common/ustrenum.cpp",
    "vendor/icu/common/ustrfmt.cpp", "vendor/icu/common/ustring.cpp",
    "vendor/icu/common/ustrtrns.cpp", "vendor/icu/common/utext.cpp",
    "vendor/icu/common/utf_impl.cpp", "vendor/icu/common/util.cpp",
    "vendor/icu/common/util_props.cpp", "vendor/icu/common/utrace.cpp",
    "vendor/icu/common/utrie.cpp", "vendor/icu/common/utrie2.cpp",
    "vendor/icu/common/utrie2_builder.cpp", "vendor/icu/common/utrie_swap.cpp",
    "vendor/icu/common/uts46.cpp", "vendor/icu/common/utypes.cpp", "vendor/icu/common/uvector.cpp",
    "vendor/icu/common/uvectr32.cpp", "vendor/icu/common/uvectr64.cpp",
    "vendor/icu/common/wintz.cpp", "vendor/icu/i18n/alphaindex.cpp",
    "vendor/icu/i18n/anytrans.cpp", "vendor/icu/i18n/astro.cpp", "vendor/icu/i18n/basictz.cpp",
    "vendor/icu/i18n/bocsu.cpp", "vendor/icu/i18n/brktrans.cpp", "vendor/icu/i18n/buddhcal.cpp",
    "vendor/icu/i18n/calendar.cpp", "vendor/icu/i18n/casetrn.cpp", "vendor/icu/i18n/cecal.cpp",
    "vendor/icu/i18n/chnsecal.cpp", "vendor/icu/i18n/choicfmt.cpp", "vendor/icu/i18n/coleitr.cpp",
    "vendor/icu/i18n/coll.cpp", "vendor/icu/i18n/collation.cpp",
    "vendor/icu/i18n/collationbuilder.cpp", "vendor/icu/i18n/collationcompare.cpp",
    "vendor/icu/i18n/collationdata.cpp", "vendor/icu/i18n/collationdatabuilder.cpp",
    "vendor/icu/i18n/collationdatareader.cpp", "vendor/icu/i18n/collationdatawriter.cpp",
    "vendor/icu/i18n/collationfastlatin.cpp", "vendor/icu/i18n/collationfastlatinbuilder.cpp",
    "vendor/icu/i18n/collationfcd.cpp", "vendor/icu/i18n/collationiterator.cpp",
    "vendor/icu/i18n/collationkeys.cpp", "vendor/icu/i18n/collationroot.cpp",
    "vendor/icu/i18n/collationrootelements.cpp", "vendor/icu/i18n/collationruleparser.cpp",
    "vendor/icu/i18n/collationsets.cpp", "vendor/icu/i18n/collationsettings.cpp",
    "vendor/icu/i18n/collationtailoring.cpp", "vendor/icu/i18n/collationweights.cpp",
    "vendor/icu/i18n/compactdecimalformat.cpp", "vendor/icu/i18n/coptccal.cpp",
    "vendor/icu/i18n/cpdtrans.cpp", "vendor/icu/i18n/csdetect.cpp", "vendor/icu/i18n/csmatch.cpp",
    "vendor/icu/i18n/csr2022.cpp", "vendor/icu/i18n/csrecog.cpp", "vendor/icu/i18n/csrmbcs.cpp",
    "vendor/icu/i18n/csrsbcs.cpp", "vendor/icu/i18n/csrucode.cpp", "vendor/icu/i18n/csrutf8.cpp",
    "vendor/icu/i18n/curramt.cpp", "vendor/icu/i18n/currfmt.cpp", "vendor/icu/i18n/currpinf.cpp",
    "vendor/icu/i18n/currunit.cpp", "vendor/icu/i18n/dangical.cpp", "vendor/icu/i18n/datefmt.cpp",
    "vendor/icu/i18n/dayperiodrules.cpp", "vendor/icu/i18n/dcfmtsym.cpp",
    "vendor/icu/i18n/decContext.cpp", "vendor/icu/i18n/decNumber.cpp",
    "vendor/icu/i18n/decimfmt.cpp", "vendor/icu/i18n/displayoptions.cpp",
    "vendor/icu/i18n/double-conversion-bignum-dtoa.cpp",
    "vendor/icu/i18n/double-conversion-bignum.cpp",
    "vendor/icu/i18n/double-conversion-cached-powers.cpp",
    "vendor/icu/i18n/double-conversion-double-to-string.cpp",
    "vendor/icu/i18n/double-conversion-fast-dtoa.cpp",
    "vendor/icu/i18n/double-conversion-string-to-double.cpp",
    "vendor/icu/i18n/double-conversion-strtod.cpp", "vendor/icu/i18n/dtfmtsym.cpp",
    "vendor/icu/i18n/dtitvfmt.cpp", "vendor/icu/i18n/dtitvinf.cpp", "vendor/icu/i18n/dtptngen.cpp",
    "vendor/icu/i18n/dtrule.cpp", "vendor/icu/i18n/erarules.cpp", "vendor/icu/i18n/esctrn.cpp",
    "vendor/icu/i18n/ethpccal.cpp", "vendor/icu/i18n/fmtable.cpp",
    "vendor/icu/i18n/fmtable_cnv.cpp", "vendor/icu/i18n/format.cpp",
    "vendor/icu/i18n/formatted_string_builder.cpp", "vendor/icu/i18n/formattedval_iterimpl.cpp",
    "vendor/icu/i18n/formattedval_sbimpl.cpp", "vendor/icu/i18n/formattedvalue.cpp",
    "vendor/icu/i18n/fphdlimp.cpp", "vendor/icu/i18n/fpositer.cpp", "vendor/icu/i18n/funcrepl.cpp",
    "vendor/icu/i18n/gender.cpp", "vendor/icu/i18n/gregocal.cpp", "vendor/icu/i18n/gregoimp.cpp",
    "vendor/icu/i18n/hebrwcal.cpp", "vendor/icu/i18n/indiancal.cpp",
    "vendor/icu/i18n/inputext.cpp", "vendor/icu/i18n/islamcal.cpp",
    "vendor/icu/i18n/iso8601cal.cpp", "vendor/icu/i18n/japancal.cpp",
    "vendor/icu/i18n/listformatter.cpp", "vendor/icu/i18n/measfmt.cpp",
    "vendor/icu/i18n/measunit.cpp", "vendor/icu/i18n/measunit_extra.cpp",
    "vendor/icu/i18n/measure.cpp", "vendor/icu/i18n/msgfmt.cpp",
    "vendor/icu/i18n/messageformat2.cpp", "vendor/icu/i18n/messageformat2_arguments.cpp",
    "vendor/icu/i18n/messageformat2_checker.cpp", "vendor/icu/i18n/messageformat2_data_model.cpp",
    "vendor/icu/i18n/messageformat2_errors.cpp", "vendor/icu/i18n/messageformat2_evaluation.cpp",
    "vendor/icu/i18n/messageformat2_formatter.cpp",
    "vendor/icu/i18n/messageformat2_formattable.cpp",
    "vendor/icu/i18n/messageformat2_function_registry.cpp",
    "vendor/icu/i18n/messageformat2_parser.cpp", "vendor/icu/i18n/messageformat2_serializer.cpp",
    "vendor/icu/i18n/name2uni.cpp", "vendor/icu/i18n/nfrs.cpp", "vendor/icu/i18n/nfrule.cpp",
    "vendor/icu/i18n/nfsubs.cpp", "vendor/icu/i18n/nortrans.cpp", "vendor/icu/i18n/nultrans.cpp",
    "vendor/icu/i18n/number_affixutils.cpp", "vendor/icu/i18n/number_asformat.cpp",
    "vendor/icu/i18n/number_capi.cpp", "vendor/icu/i18n/number_compact.cpp",
    "vendor/icu/i18n/number_currencysymbols.cpp", "vendor/icu/i18n/number_decimalquantity.cpp",
    "vendor/icu/i18n/number_decimfmtprops.cpp", "vendor/icu/i18n/number_fluent.cpp",
    "vendor/icu/i18n/number_formatimpl.cpp", "vendor/icu/i18n/number_grouping.cpp",
    "vendor/icu/i18n/number_integerwidth.cpp", "vendor/icu/i18n/number_longnames.cpp",
    "vendor/icu/i18n/number_mapper.cpp", "vendor/icu/i18n/number_modifiers.cpp",
    "vendor/icu/i18n/number_multiplier.cpp", "vendor/icu/i18n/number_notation.cpp",
    "vendor/icu/i18n/number_output.cpp", "vendor/icu/i18n/number_padding.cpp",
    "vendor/icu/i18n/number_patternmodifier.cpp", "vendor/icu/i18n/number_patternstring.cpp",
    "vendor/icu/i18n/number_rounding.cpp", "vendor/icu/i18n/number_scientific.cpp",
    "vendor/icu/i18n/number_simple.cpp", "vendor/icu/i18n/number_skeletons.cpp",
    "vendor/icu/i18n/number_symbolswrapper.cpp", "vendor/icu/i18n/number_usageprefs.cpp",
    "vendor/icu/i18n/number_utils.cpp", "vendor/icu/i18n/numfmt.cpp",
    "vendor/icu/i18n/numparse_affixes.cpp", "vendor/icu/i18n/numparse_compositions.cpp",
    "vendor/icu/i18n/numparse_currency.cpp", "vendor/icu/i18n/numparse_decimal.cpp",
    "vendor/icu/i18n/numparse_impl.cpp", "vendor/icu/i18n/numparse_parsednumber.cpp",
    "vendor/icu/i18n/numparse_scientific.cpp", "vendor/icu/i18n/numparse_symbols.cpp",
    "vendor/icu/i18n/numparse_validators.cpp", "vendor/icu/i18n/numrange_capi.cpp",
    "vendor/icu/i18n/numrange_fluent.cpp", "vendor/icu/i18n/numrange_impl.cpp",
    "vendor/icu/i18n/numsys.cpp", "vendor/icu/i18n/olsontz.cpp", "vendor/icu/i18n/persncal.cpp",
    "vendor/icu/i18n/pluralranges.cpp", "vendor/icu/i18n/plurfmt.cpp",
    "vendor/icu/i18n/plurrule.cpp", "vendor/icu/i18n/quant.cpp",
    "vendor/icu/i18n/quantityformatter.cpp", "vendor/icu/i18n/rbnf.cpp", "vendor/icu/i18n/rbt.cpp",
    "vendor/icu/i18n/rbt_data.cpp", "vendor/icu/i18n/rbt_pars.cpp", "vendor/icu/i18n/rbt_rule.cpp",
    "vendor/icu/i18n/rbt_set.cpp", "vendor/icu/i18n/rbtz.cpp", "vendor/icu/i18n/regexcmp.cpp",
    "vendor/icu/i18n/regeximp.cpp", "vendor/icu/i18n/regexst.cpp", "vendor/icu/i18n/regextxt.cpp",
    "vendor/icu/i18n/region.cpp", "vendor/icu/i18n/reldatefmt.cpp", "vendor/icu/i18n/reldtfmt.cpp",
    "vendor/icu/i18n/rematch.cpp", "vendor/icu/i18n/remtrans.cpp", "vendor/icu/i18n/repattrn.cpp",
    "vendor/icu/i18n/rulebasedcollator.cpp", "vendor/icu/i18n/scientificnumberformatter.cpp",
    "vendor/icu/i18n/scriptset.cpp", "vendor/icu/i18n/search.cpp", "vendor/icu/i18n/selfmt.cpp",
    "vendor/icu/i18n/sharedbreakiterator.cpp", "vendor/icu/i18n/simpletz.cpp",
    "vendor/icu/i18n/smpdtfmt.cpp", "vendor/icu/i18n/smpdtfst.cpp", "vendor/icu/i18n/sortkey.cpp",
    "vendor/icu/i18n/standardplural.cpp", "vendor/icu/i18n/string_segment.cpp",
    "vendor/icu/i18n/strmatch.cpp", "vendor/icu/i18n/strrepl.cpp", "vendor/icu/i18n/stsearch.cpp",
    "vendor/icu/i18n/taiwncal.cpp", "vendor/icu/i18n/timezone.cpp", "vendor/icu/i18n/titletrn.cpp",
    "vendor/icu/i18n/tmunit.cpp", "vendor/icu/i18n/tmutamt.cpp", "vendor/icu/i18n/tmutfmt.cpp",
    "vendor/icu/i18n/tolowtrn.cpp", "vendor/icu/i18n/toupptrn.cpp", "vendor/icu/i18n/translit.cpp",
    "vendor/icu/i18n/transreg.cpp", "vendor/icu/i18n/tridpars.cpp", "vendor/icu/i18n/tzfmt.cpp",
    "vendor/icu/i18n/tzgnames.cpp", "vendor/icu/i18n/tznames.cpp",
    "vendor/icu/i18n/tznames_impl.cpp", "vendor/icu/i18n/tzrule.cpp",
    "vendor/icu/i18n/tztrans.cpp", "vendor/icu/i18n/ucal.cpp", "vendor/icu/i18n/ucln_in.cpp",
    "vendor/icu/i18n/ucol.cpp", "vendor/icu/i18n/ucol_res.cpp", "vendor/icu/i18n/ucol_sit.cpp",
    "vendor/icu/i18n/ucoleitr.cpp", "vendor/icu/i18n/ucsdet.cpp", "vendor/icu/i18n/udat.cpp",
    "vendor/icu/i18n/udateintervalformat.cpp", "vendor/icu/i18n/udatpg.cpp",
    "vendor/icu/i18n/ufieldpositer.cpp", "vendor/icu/i18n/uitercollationiterator.cpp",
    "vendor/icu/i18n/ulistformatter.cpp", "vendor/icu/i18n/ulocdata.cpp",
    "vendor/icu/i18n/umsg.cpp", "vendor/icu/i18n/unesctrn.cpp", "vendor/icu/i18n/uni2name.cpp",
    "vendor/icu/i18n/units_data.cpp", "vendor/icu/i18n/units_complexconverter.cpp",
    "vendor/icu/i18n/units_converter.cpp", "vendor/icu/i18n/units_router.cpp",
    "vendor/icu/i18n/unum.cpp", "vendor/icu/i18n/unumsys.cpp", "vendor/icu/i18n/upluralrules.cpp",
    "vendor/icu/i18n/uregex.cpp", "vendor/icu/i18n/uregexc.cpp", "vendor/icu/i18n/uregion.cpp",
    "vendor/icu/i18n/usearch.cpp", "vendor/icu/i18n/uspoof.cpp",
    "vendor/icu/i18n/uspoof_build.cpp", "vendor/icu/i18n/uspoof_conf.cpp",
    "vendor/icu/i18n/uspoof_impl.cpp", "vendor/icu/i18n/utf16collationiterator.cpp",
    "vendor/icu/i18n/utf8collationiterator.cpp", "vendor/icu/i18n/utmscale.cpp",
    "vendor/icu/i18n/utrans.cpp", "vendor/icu/i18n/vtzone.cpp", "vendor/icu/i18n/vzone.cpp",
    "vendor/icu/i18n/windtfmt.cpp", "vendor/icu/i18n/winnmfmt.cpp",
    "vendor/icu/i18n/wintzimpl.cpp", "vendor/icu/i18n/zonemeta.cpp", "vendor/icu/i18n/zrule.cpp",
    "vendor/icu/i18n/ztrans.cpp",
];

/// The data package, as the one object that is not compiled from anything.
///
/// `icudata.S` is an `.incbin` of `icudt78l.dat` under the name
/// `U_ICUDATA_ENTRY_POINT` expands to, which is ICU's static data packaging.
/// It is 31.6 MB against 1.4 MB for all the code a formatting program takes,
/// so it is the whole of what `--icu` has to slice, and it is not per target:
/// one little-endian package answers every LE machine where a Rust staticlib
/// would have been rebuilt for each.
/// The assembly that includes the package, compiled per program rather than
/// into the archive: the code is the same everywhere and the data is not.
pub const ICU_DATA_UNIT: &str = "vendor/icu/icudata.S";

/// The C++ units, which are why the link line asks for the
/// C++ standard library rather than for the unwinder alone.
///
/// `ada` is the URL parser node itself uses, so what this answers for a URL is
/// what node answers by construction rather than by chasing its edge cases.
/// `ieee754.cc` is the same argument for `Math`, and `math.cpp` the C surface
/// over it: the machine's own `libm` disagrees with node on a quarter of the
/// values tried, and a last-ulp difference is still a different answer.
/// `dtoa.cpp` is thirty lines of ours over Dragonbox, which is the shortest
/// round-trip digits of a double: what was there before ran `snprintf` and
/// `strtod` up to eighteen times each and cost about 1050 nanoseconds a
/// number against Dragonbox's 7.
///
/// Both are compiled with the standard swapped and this project's warning set
/// off, because the set is C's.
pub const VENDOR_CXX_UNITS: [&str; 31] = [
    "vendor/ada/ada.cpp", "vendor/fdlibm/ieee754.cc", "dtoa.cpp", "math.cpp", "cxxshim.cc",
    // libyuv, which converts a frame to RGB as Chrome's copy of one does,
    // and skcms, which is Skia's colour space arithmetic behind the draw.
    "vendor/libyuv/source/convert.cc", "vendor/libyuv/source/convert_argb.cc",
    "vendor/libyuv/source/convert_from.cc", "vendor/libyuv/source/convert_from_argb.cc",
    "vendor/libyuv/source/convert_to_argb.cc", "vendor/libyuv/source/convert_to_i420.cc",
    "vendor/libyuv/source/cpu_id.cc", "vendor/libyuv/source/planar_functions.cc",
    "vendor/libyuv/source/rotate.cc", "vendor/libyuv/source/rotate_any.cc",
    "vendor/libyuv/source/rotate_argb.cc", "vendor/libyuv/source/rotate_common.cc",
    "vendor/libyuv/source/rotate_gcc.cc", "vendor/libyuv/source/row_any.cc", "vendor/libyuv/source/row_common.cc", "vendor/libyuv/source/row_gcc.cc",
    "vendor/libyuv/source/scale.cc", "vendor/libyuv/source/scale_any.cc",
    "vendor/libyuv/source/scale_argb.cc", "vendor/libyuv/source/scale_common.cc",
    "vendor/libyuv/source/scale_gcc.cc", "vendor/libyuv/source/scale_rgb.cc", "vendor/libyuv/source/scale_uv.cc",
    "vendor/libyuv/source/video_common.cc",
    "vendor/skcms/skcms.cc", "vendor/skcms/src/skcms_TransformBaseline.cc",
];


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_uses_the_relative_source_path() {
        let project = Unit::new(Path::new("/home/vendor/cache/core.c"), "core.c", &[]);
        assert!(!project.vendored);
        let library = Unit::new(Path::new("/cache/vendor/lib/a.c"), "vendor/lib/a.c", &[]);
        assert!(library.vendored);
    }
}
