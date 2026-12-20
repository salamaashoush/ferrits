//! Safe Rust API over the in-process LLVM codegen and LLD linking bridge.
//!
//! All `unsafe` FFI calls into `libLLVM` and `liblld` are encapsulated in this
//! crate so `crates/ferrits` keeps `unsafe_code = "forbid"`.

#[cfg(ferrits_has_llvm)]
use std::ffi::{CStr, CString, c_char};
use std::path::Path;

pub mod elf_link;
#[cfg(ferrits_has_llvm)]
pub mod ir;
pub mod macho_link;

/// Per-stage timing breakdown returned by LLVM codegen calls (in microseconds).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompileStats {
    pub parse_us: u64,
    pub opt_us: u64,
    pub emit_us: u64,
}

/// Optimisation level mapped directly to LLVM's New Pass Manager pipelines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OptLevel {
    O0,
    O1,
    O2,
    O3,
    Os,
    Oz,
}

impl OptLevel {
    pub fn parse(flag: &str) -> Option<Self> {
        match flag {
            "-O0" => Some(Self::O0),
            "-O1" => Some(Self::O1),
            "-O2" => Some(Self::O2),
            "-O3" => Some(Self::O3),
            "-Os" => Some(Self::Os),
            "-Oz" => Some(Self::Oz),
            _ => None,
        }
    }

    #[cfg(ferrits_has_llvm)]
    fn as_i32(self) -> i32 {
        match self {
            Self::O0 => 0,
            Self::O1 => 1,
            Self::O2 => 2,
            Self::O3 => 3,
            Self::Os => 4,
            Self::Oz => 5,
        }
    }
}

/// Output artifact mode for an IR compilation unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LtoMode {
    /// Emit a native object file directly via `TargetMachine`.
    Off,
    /// Run `thinlto-pre-link` and write ThinLTO bitcode with module summary.
    Thin,
    /// Run `lto-pre-link` and write FatLTO bitcode.
    Fat,
}

#[cfg(ferrits_has_llvm)]
impl LtoMode {
    fn as_i32(self) -> i32 {
        match self {
            Self::Off => 0,
            Self::Thin => 1,
            Self::Fat => 2,
        }
    }
}

/// Options controlling in-process LLVM IR compilation.
#[derive(Clone, Debug)]
pub struct CodegenOpts {
    /// Target triple (empty string selects host default triple).
    pub triple: String,
    /// Target CPU (`""` = generic, `"native"` = host CPU + host features).
    pub cpu: String,
    /// Comma-separated LLVM target features (e.g. `"+avx2,+fma"`).
    pub features: String,
    pub opt: OptLevel,
    pub lto: LtoMode,
    pub pic: bool,
    pub function_sections: bool,
    pub data_sections: bool,
    /// Apply `-unswitch-threshold=200` and `-force-ordered-reductions=true`.
    pub o3_extra_tuning: bool,
}

/// Whether this compiler binary was built with the in-process LLVM backend.
pub const fn available() -> bool {
    cfg!(ferrits_has_llvm)
}

/// Whether this compiler binary was built with in-process LLD ELF linking.
pub const fn has_lld() -> bool {
    cfg!(ferrits_has_lld)
}

/// Whether this compiler binary was built with in-process LLD Wasm linking.
pub const fn has_lld_wasm() -> bool {
    cfg!(ferrits_has_lld_wasm)
}

/// Whether this compiler binary was built with in-process LLD Mach-O linking.
pub const fn has_lld_macho() -> bool {
    cfg!(ferrits_has_lld_macho)
}

/// The linked LLVM version string (e.g. `"23.1.5"`), or `"none"` if unavailable.
pub const fn llvm_version() -> &'static str {
    env!("FERRITS_LLVM_VERSION")
}

#[cfg(ferrits_has_llvm)]
unsafe extern "C" {
    fn ferrits_free_cstr(p: *mut c_char);
    fn ferrits_backend_init();
    fn ferrits_default_triple() -> *mut c_char;
    fn ferrits_host_cpu_name() -> *mut c_char;
    fn ferrits_compile_ir(
        ir_ptr: *const c_char,
        ir_len: usize,
        out_path: *const c_char,
        triple_cstr: *const c_char,
        cpu_cstr: *const c_char,
        features_cstr: *const c_char,
        opt_level: i32,
        lto_mode: i32,
        reloc_pic: i32,
        function_sections: i32,
        data_sections: i32,
        o3_extra_tuning: i32,
        stats_out: *mut CompileStats,
        err_out: *mut *mut c_char,
    ) -> i32;
    fn ferrits_emit_data_object(
        symbol_cstr: *const c_char,
        data_ptr: *const u8,
        data_len: usize,
        align: u32,
        out_path: *const c_char,
        triple_cstr: *const c_char,
        err_out: *mut *mut c_char,
    ) -> i32;
    fn ferrits_link_elf(
        argc: i32,
        argv: *const *const c_char,
        o3_extra_tuning: i32,
        err_out: *mut *mut c_char,
    ) -> i32;
    fn ferrits_link_wasm(argc: i32, argv: *const *const c_char, err_out: *mut *mut c_char) -> i32;
    fn ferrits_link_macho(argc: i32, argv: *const *const c_char, err_out: *mut *mut c_char) -> i32;
    fn ferrits_write_archive(
        out_path: *const c_char,
        members: *const *const c_char,
        count: usize,
        kind: i32,
        err_out: *mut *mut c_char,
    ) -> i32;
}

#[cfg(ferrits_has_llvm)]
fn take_owned_cstr(ptr: *mut c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: `ptr` was allocated with `std::malloc` and NUL-terminated by the
    // C++ bridge; we copy its bytes to an owned `String` and free it once.
    let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    // SAFETY: `ptr` came from `dup_cstr` in `cpp/backend.cpp` and has not been freed.
    unsafe { ferrits_free_cstr(ptr) };
    s
}

/// Initialises LLVM targets once (safe to call from any thread).
pub fn init() {
    #[cfg(ferrits_has_llvm)]
    // SAFETY: `ferrits_backend_init` synchronises via `std::call_once`.
    unsafe {
        ferrits_backend_init();
    }
}

/// Returns the host default target triple reported by LLVM.
pub fn default_triple() -> Option<String> {
    #[cfg(ferrits_has_llvm)]
    {
        // SAFETY: `ferrits_default_triple` returns a freshly malloc'd NUL-terminated string.
        let p = unsafe { ferrits_default_triple() };
        Some(take_owned_cstr(p))
    }
    #[cfg(not(ferrits_has_llvm))]
    {
        None
    }
}

/// Returns the host CPU name reported by LLVM.
pub fn host_cpu_name() -> Option<String> {
    #[cfg(ferrits_has_llvm)]
    {
        // SAFETY: `ferrits_host_cpu_name` returns a freshly malloc'd NUL-terminated string.
        let p = unsafe { ferrits_host_cpu_name() };
        Some(take_owned_cstr(p))
    }
    #[cfg(not(ferrits_has_llvm))]
    {
        None
    }
}

/// Compiles textual LLVM IR directly in memory to `out_path` (either a native
/// `.o` object file or an LTO bitcode `.o`, depending on `opts.lto`).
///
/// Safe to call concurrently from multiple threads; each call owns a dedicated
/// `llvm::LLVMContext`.
pub fn compile_ir(ir: &str, out_path: &Path, opts: &CodegenOpts) -> Result<(), String> {
    compile_ir_timed(ir, out_path, opts).map(|_| ())
}

/// Like [`compile_ir`], returning per-stage `parse`/`opt`/`emit` microseconds.
pub fn compile_ir_timed(ir: &str, out_path: &Path, opts: &CodegenOpts) -> Result<CompileStats, String> {
    #[cfg(ferrits_has_llvm)]
    {
        let out_c = CString::new(out_path.to_string_lossy().as_bytes())
            .map_err(|_| format!("output path contains NUL byte: {}", out_path.display()))?;
        let triple_c = CString::new(opts.triple.as_bytes())
            .map_err(|_| "target triple contains NUL byte".to_string())?;
        let cpu_c = CString::new(opts.cpu.as_bytes())
            .map_err(|_| "target CPU contains NUL byte".to_string())?;
        let features_c = CString::new(opts.features.as_bytes())
            .map_err(|_| "target features contain NUL byte".to_string())?;
        let mut stats = CompileStats::default();
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `ir` bytes live for the call duration; all C strings are valid
        // NUL-terminated pointers; `err_ptr` is initialized to null and freed
        // below if populated by the C++ bridge.
        let rc = unsafe {
            ferrits_compile_ir(
                ir.as_ptr().cast::<c_char>(),
                ir.len(),
                out_c.as_ptr(),
                triple_c.as_ptr(),
                cpu_c.as_ptr(),
                features_c.as_ptr(),
                opts.opt.as_i32(),
                opts.lto.as_i32(),
                i32::from(opts.pic),
                i32::from(opts.function_sections),
                i32::from(opts.data_sections),
                i32::from(opts.o3_extra_tuning),
                &mut stats,
                &mut err_ptr,
            )
        };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(stats)
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLVM codegen failed with code {rc}") } else { msg })
        }
    }
    #[cfg(not(ferrits_has_llvm))]
    {
        let _ = (ir, out_path, opts);
        Err("ferrits was built without in-process LLVM backend support".to_string())
    }
}

/// Emits a native object file defining a single constant byte-array symbol
/// (e.g. `icudt78_dat`) directly from memory without invoking an external
/// compiler or assembler.
pub fn emit_data_object(
    symbol: &str,
    data: &[u8],
    align: u32,
    out_path: &Path,
    triple: &str,
) -> Result<(), String> {
    #[cfg(ferrits_has_llvm)]
    {
        let sym_c = CString::new(symbol.as_bytes())
            .map_err(|_| format!("symbol contains NUL byte: {symbol:?}"))?;
        let out_c = CString::new(out_path.to_string_lossy().as_bytes())
            .map_err(|_| format!("output path contains NUL byte: {}", out_path.display()))?;
        let triple_c = CString::new(triple.as_bytes())
            .map_err(|_| "target triple contains NUL byte".to_string())?;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `data` bytes remain valid for the duration of the call; all
        // C strings are NUL-terminated; `err_ptr` is freed if non-null.
        let rc = unsafe {
            ferrits_emit_data_object(
                sym_c.as_ptr(),
                data.as_ptr(),
                data.len(),
                align,
                out_c.as_ptr(),
                triple_c.as_ptr(),
                &mut err_ptr,
            )
        };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(())
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLVM data object emit failed with code {rc}") } else { msg })
        }
    }
    #[cfg(not(ferrits_has_llvm))]
    {
        let _ = (symbol, data, align, out_path, triple);
        Err("ferrits was built without in-process LLVM backend support".to_string())
    }
}

/// Links an ELF executable in-process using LLD (`ld.lld`).
///
/// `args` are the linker flags without `argv[0]` (this function prepends `"ld.lld"`).
pub fn link_elf(args: &[String], o3_extra_tuning: bool) -> Result<(), String> {
    #[cfg(all(ferrits_has_llvm, ferrits_has_lld))]
    {
        let mut cstrings: Vec<CString> = Vec::with_capacity(args.len() + 1);
        cstrings.push(CString::new("ld.lld").expect("static string has no NUL"));
        for a in args {
            cstrings.push(
                CString::new(a.as_bytes())
                    .map_err(|_| format!("linker argument contains NUL byte: {a:?}"))?,
            );
        }
        let ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        let argc = i32::try_from(ptrs.len()).map_err(|_| "too many linker arguments".to_string())?;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `ptrs` references valid NUL-terminated strings kept alive in
        // `cstrings` for the full call; `ferrits_link_elf` serialises access via
        // an internal mutex and allocates `err_ptr` on failure.
        let rc = unsafe { ferrits_link_elf(argc, ptrs.as_ptr(), i32::from(o3_extra_tuning), &mut err_ptr) };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(())
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLD ELF link failed with code {rc}") } else { msg })
        }
    }
    #[cfg(not(all(ferrits_has_llvm, ferrits_has_lld)))]
    {
        let _ = (args, o3_extra_tuning);
        Err("ferrits was built without in-process LLD support".to_string())
    }
}

/// Links a WebAssembly module in-process using LLD (`wasm-ld`).
pub fn link_wasm(args: &[String]) -> Result<(), String> {
    #[cfg(all(ferrits_has_llvm, ferrits_has_lld_wasm))]
    {
        let mut cstrings: Vec<CString> = Vec::with_capacity(args.len() + 1);
        cstrings.push(CString::new("wasm-ld").expect("static string has no NUL"));
        for a in args {
            cstrings.push(
                CString::new(a.as_bytes())
                    .map_err(|_| format!("linker argument contains NUL byte: {a:?}"))?,
            );
        }
        let ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        let argc = i32::try_from(ptrs.len()).map_err(|_| "too many linker arguments".to_string())?;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `ptrs` references valid NUL-terminated strings kept alive in
        // `cstrings`; `ferrits_link_wasm` serialises via an internal mutex.
        let rc = unsafe { ferrits_link_wasm(argc, ptrs.as_ptr(), &mut err_ptr) };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(())
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLD Wasm link failed with code {rc}") } else { msg })
        }
    }
    #[cfg(not(all(ferrits_has_llvm, ferrits_has_lld_wasm)))]
    {
        let _ = args;
        Err("ferrits was built without in-process LLD Wasm support".to_string())
    }
}

/// Links a Mach-O executable in-process using LLD (`ld64.lld`).
pub fn link_macho(args: &[String]) -> Result<(), String> {
    #[cfg(all(ferrits_has_llvm, ferrits_has_lld_macho))]
    {
        let mut cstrings: Vec<CString> = Vec::with_capacity(args.len() + 1);
        cstrings.push(CString::new("ld64.lld").expect("static string has no NUL"));
        for a in args {
            cstrings.push(
                CString::new(a.as_bytes())
                    .map_err(|_| format!("linker argument contains NUL byte: {a:?}"))?,
            );
        }
        let ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        let argc = i32::try_from(ptrs.len()).map_err(|_| "too many linker arguments".to_string())?;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `ptrs` references valid NUL-terminated strings kept alive in
        // `cstrings`; `ferrits_link_macho` serialises via an internal mutex.
        let rc = unsafe { ferrits_link_macho(argc, ptrs.as_ptr(), &mut err_ptr) };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(())
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLD Mach-O link failed with code {rc}") } else { msg })
        }
    }
    #[cfg(not(all(ferrits_has_llvm, ferrits_has_lld_macho)))]
    {
        let _ = args;
        Err("ferrits was built without in-process LLD Mach-O support".to_string())
    }
}

/// Archive format for `write_archive`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    /// GNU archive (ELF Linux and WebAssembly bitcode/object archives).
    Gnu = 0,
    /// Darwin / BSD archive (macOS Mach-O).
    Darwin = 1,
}

/// Writes a deterministic static archive (`.a`) in-process using LLVM's
/// `writeArchive` without spawning an external `ar` or `llvm-ar` binary.
pub fn write_archive(
    out_path: &Path,
    members: &[std::path::PathBuf],
    kind: ArchiveKind,
) -> Result<(), String> {
    #[cfg(ferrits_has_llvm)]
    {
        let out_c = CString::new(out_path.to_string_lossy().as_bytes())
            .map_err(|_| format!("archive path contains NUL byte: {}", out_path.display()))?;
        let mut cstrings: Vec<CString> = Vec::with_capacity(members.len());
        for m in members {
            cstrings.push(
                CString::new(m.to_string_lossy().as_bytes())
                    .map_err(|_| format!("member path contains NUL byte: {}", m.display()))?,
            );
        }
        let ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `out_c` and `ptrs` remain valid NUL-terminated C strings for
        // the full call; `err_ptr` is initialized to null and freed if non-null.
        let rc = unsafe {
            ferrits_write_archive(
                out_c.as_ptr(),
                ptrs.as_ptr(),
                ptrs.len(),
                kind as i32,
                &mut err_ptr,
            )
        };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(())
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLVM writeArchive failed with code {rc}") } else { msg })
        }
    }
    #[cfg(not(ferrits_has_llvm))]
    {
        let _ = (out_path, members, kind);
        Err("ferrits was built without in-process LLVM backend support".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_ir_to_object_and_bitcode_in_process() {
        if !available() {
            return;
        }
        init();
        let ir = r#"
define i32 @add_one(i32 %x) {
entry:
  %r = add nsw i32 %x, 1
  ret i32 %r
}
"#;
        let dir = std::env::temp_dir().join(format!("ferrits_backend_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        for (name, opt, lto) in [
            ("o1.o", OptLevel::O1, LtoMode::Off),
            ("o3_thin.o", OptLevel::O3, LtoMode::Thin),
            ("o3_fat.o", OptLevel::O3, LtoMode::Fat),
        ] {
            let path = dir.join(name);
            let opts = CodegenOpts {
                triple: String::new(),
                cpu: String::new(),
                features: String::new(),
                opt,
                lto,
                pic: true,
                function_sections: true,
                data_sections: true,
                o3_extra_tuning: opt == OptLevel::O3,
            };
            compile_ir(ir, &path, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
            let bytes = std::fs::read(&path).expect("output exists");
            assert!(!bytes.is_empty(), "{name} should be non-empty");
            if lto == LtoMode::Off {
                assert_eq!(&bytes[..4], b"\x7fELF", "{name} should be an ELF object");
            } else {
                assert_eq!(&bytes[..2], b"BC", "{name} should be LLVM bitcode");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compiles_and_links_executable_in_process_without_clang() {
        if !available() || !has_lld() || elf_link::host_elf_env().is_none() {
            return;
        }
        init();
        let ir = r#"
define i32 @main() {
entry:
  ret i32 42
}
"#;
        let dir = std::env::temp_dir().join(format!("ferrits_lld_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let obj = dir.join("main.o");
        let exe = dir.join("main_bin");
        compile_ir(
            ir,
            &obj,
            &CodegenOpts {
                triple: String::new(),
                cpu: String::new(),
                features: String::new(),
                opt: OptLevel::O3,
                lto: LtoMode::Fat,
                pic: false,
                function_sections: true,
                data_sections: true,
                o3_extra_tuning: true,
            },
        )
        .expect("compile_ir");
        elf_link::link_elf_executable(&elf_link::ElfLinkSpec {
            target_triple: None,
            output: &exe,
            objects: std::slice::from_ref(&obj),
            extra_inputs: &[],
            runtime: &[],
            system_libs: &[],
            ldflags_user: &[],
            opt: OptLevel::O3,
            lto: LtoMode::Fat,
            thinlto_cache_dir: None,
            pie: false,
            gc_sections: true,
            icf_safe: true,
            strip_all: true,
            o3_extra_tuning: true,
        })
        .expect("link_elf_executable");
        let status = std::process::Command::new(&exe).status().expect("run linked binary");
        assert_eq!(status.code(), Some(42));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_compiles_ir_to_aarch64_and_wasm32_in_process() {
        if !available() {
            return;
        }
        init();
        let ir = r#"
define i32 @mul_two(i32 %x) {
entry:
  %r = shl i32 %x, 1
  ret i32 %r
}
"#;
        let dir = std::env::temp_dir().join(format!("ferrits_cross_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        // Cross-compile to AArch64 ELF object (e_machine = EM_AARCH64 = 183 = 0xB7).
        let a64 = dir.join("a64.o");
        compile_ir(
            ir,
            &a64,
            &CodegenOpts {
                triple: "aarch64-unknown-linux-musl".into(),
                cpu: "generic".into(),
                features: String::new(),
                opt: OptLevel::O1,
                lto: LtoMode::Off,
                pic: true,
                function_sections: true,
                data_sections: true,
                o3_extra_tuning: false,
            },
        )
        .expect("compile_ir aarch64");
        let a64_bytes = std::fs::read(&a64).expect("a64 object exists");
        assert_eq!(&a64_bytes[..4], b"\x7fELF", "a64 should be ELF");
        let e_machine = u16::from_le_bytes([a64_bytes[18], a64_bytes[19]]);
        assert_eq!(e_machine, 183, "e_machine should be EM_AARCH64 (183)");

        // Cross-compile to WebAssembly object (magic = \0asm).
        let wasm = dir.join("w32.o");
        compile_ir(
            ir,
            &wasm,
            &CodegenOpts {
                triple: "wasm32-unknown-wasip1".into(),
                cpu: "generic".into(),
                features: "+simd128,+tail-call,+exception-handling,+bulk-memory,+sign-ext,+mutable-globals,+nontrapping-fptoint,+multivalue,+reference-types".into(),
                opt: OptLevel::O1,
                lto: LtoMode::Off,
                pic: false,
                function_sections: true,
                data_sections: true,
                o3_extra_tuning: false,
            },
        )
        .expect("compile_ir wasm32");
        let wasm_bytes = std::fs::read(&wasm).expect("wasm object exists");
        assert_eq!(&wasm_bytes[..4], b"\0asm", "wasm should start with \\0asm magic");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
