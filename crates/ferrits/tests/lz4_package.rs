use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempApp {
    dir: PathBuf,
}

impl TempApp {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ferrits-lz4-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules/@ferrits")).unwrap();

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();

        #[cfg(unix)]
        {
            let src = repo_root.join("packages/lz4");
            let dst = dir.join("node_modules/@ferrits/lz4");
            std::os::unix::fs::symlink(&src, &dst).unwrap();
        }

        let app = Self { dir };
        app.write(
            "package.json",
            r#"{ "name": "lz4-app", "version": "1.0.0", "type": "module" }"#,
        );
        app
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
        p
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ferrits_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ferrits")
}

fn run_ferrits_build_and_exec(
    dir: &Path,
    entry: &Path,
    out_bin: &Path,
    extra_flags: &[&str],
) -> String {
    let mut cmd = Command::new(ferrits_bin());
    cmd.current_dir(dir)
        .arg(entry)
        .arg("-o")
        .arg(out_bin)
        .args(extra_flags);
    let build = cmd.output().expect("spawn ferrits");
    assert!(
        build.status.success(),
        "ferrits build {:?} failed:\nstdout:\n{}\nstderr:\n{}",
        extra_flags,
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(out_bin).output().expect("run compiled binary");
    assert!(
        run.status.success(),
        "binary {:?} failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        extra_flags,
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout).into_owned()
}

fn find_wasmtime() -> Option<PathBuf> {
    let probe = Command::new("which").arg("wasmtime").output().ok()?;
    if probe.status.success() {
        let p = String::from_utf8_lossy(&probe.stdout).trim().to_string();
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    None
}

const LZ4_TEST_PROGRAM: &str = r#"
import {
  versionNumber,
  versionString,
  compressBound,
  compressInto,
  decompressInto,
  decompressPartialInto,
  compress,
  decompress,
  compressFrame,
  decompressFrame,
} from "@ferrits/lz4";

function assert(cond: boolean, msg: string): void {
  if (!cond) throw new Error("ASSERT FAILED: " + msg);
}

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i]! !== b[i]!) return false;
  }
  return true;
}

// 1. Version & compressBound checks
const vnum = versionNumber();
const vstr = versionString();
assert(vnum === 11000, "expected LZ4 versionNumber 11000, got " + vnum);
assert(vstr === "1.10.0", "expected LZ4 versionString 1.10.0, got " + vstr);
assert(compressBound(-1) === 0, "compressBound(-1) should be 0");
assert(compressBound(0) === 16, "compressBound(0) should be 16");
assert(compressBound(65536) > 65536, "compressBound(65536) should exceed 65536");

// 2. Empty input round-trip across all APIs
const empty = new Uint8Array(0);
const emptyCmp = compress(empty);
assert(emptyCmp.length === 0, "compress(empty) should return 0 bytes");
const emptyDec = decompress(emptyCmp, 0);
assert(emptyDec.length === 0, "decompress(empty) should return 0 bytes");

const scratchEmpty = new Uint8Array(32);
assert(compressInto(empty, scratchEmpty) === 0, "compressInto(empty) should return 0");
assert(decompressInto(empty, scratchEmpty) === 0, "decompressInto(empty) should return 0");

const emptyFrame = compressFrame(empty);
assert(emptyFrame.length === 4, "compressFrame(empty) should be 4-byte header");
const emptyFrameDec = decompressFrame(emptyFrame);
assert(emptyFrameDec.length === 0, "decompressFrame(empty) should return 0 bytes");

// 3. Repetitive 64 KB buffer: high compression ratio (< 5% of original size)
const rep = new Uint8Array(65536);
for (let i = 0; i < rep.length; i++) {
  rep[i] = (i * 7 + (i & 31)) & 0xff;
}
const repCmp = compress(rep);
assert(
  repCmp.length > 0 && repCmp.length < rep.length * 0.05,
  "expected <5% compressed size for 64 KB repetitive data, got " + repCmp.length,
);
const repDec = decompress(repCmp, rep.length);
assert(bytesEqual(rep, repDec), "repetitive 64 KB round-trip mismatch");

// Fast acceleration variant round-trip
const repFast = compress(rep, 4);
assert(repFast.length > 0 && repFast.length < rep.length * 0.1, "fast compression too large");
assert(bytesEqual(rep, decompress(repFast, rep.length)), "fast compression round-trip mismatch");

// Partial decompression of first 256 bytes
const partBuf = new Uint8Array(256);
const partLen = decompressPartialInto(repCmp, partBuf, 256);
assert(partLen === 256, "expected 256 partial bytes, got " + partLen);
for (let i = 0; i < 256; i++) {
  assert(partBuf[i]! === rep[i]!, "partial decompress byte mismatch at " + i);
}

// 4. Pseudo-random incompressible 16 KB buffer round-trip
const rand = new Uint8Array(16384);
let seed = 0x12345678;
for (let i = 0; i < rand.length; i++) {
  seed ^= (seed << 13) | 0;
  seed ^= seed >>> 17;
  seed ^= (seed << 5) | 0;
  rand[i] = seed & 0xff;
}
const randCmp = compress(rand);
assert(randCmp.length > 0, "random compressed size should be > 0");
const randDec = decompress(randCmp, rand.length);
assert(bytesEqual(rand, randDec), "random 16 KB round-trip mismatch");

// 5. Framed helpers (4-byte LE uncompressed length prefix)
const repFrame = compressFrame(rep);
assert(repFrame.length === repCmp.length + 4, "frame should add 4-byte header");
assert(bytesEqual(rep, decompressFrame(repFrame)), "repetitive frame round-trip mismatch");

const randFrame = compressFrame(rand, 2);
assert(bytesEqual(rand, decompressFrame(randFrame)), "random frame round-trip mismatch");

// Frame validation: truncated header, maxSize exceeded, corrupt payload
let frameTruncCaught = false;
try {
  decompressFrame(new Uint8Array([1, 2, 3]));
} catch (_e) {
  frameTruncCaught = true;
}
assert(frameTruncCaught, "truncated frame header must throw");

let frameMaxCaught = false;
try {
  decompressFrame(repFrame, 1024);
} catch (e) {
  frameMaxCaught = e instanceof RangeError;
}
assert(frameMaxCaught, "frame exceeding maxSize must throw RangeError");

const corruptFrame = repFrame.slice();
corruptFrame[4] = (corruptFrame[4]! ^ 0xff) & 0xff;
corruptFrame[5] = (corruptFrame[5]! ^ 0xaa) & 0xff;
let frameCorruptCaught = false;
try {
  decompressFrame(corruptFrame);
} catch (_e) {
  frameCorruptCaught = true;
}
assert(frameCorruptCaught, "corrupt frame payload must throw");

// 6. Zero-alloc hot loop: 10,000 compressInto + decompressInto iterations
const pktSrc = new Uint8Array(512);
for (let i = 0; i < pktSrc.length; i++) {
  pktSrc[i] = (i & 15) === 0 ? 0xaa : (i % 29);
}
const pktCmp = new Uint8Array(compressBound(pktSrc.length));
const pktOut = new Uint8Array(pktSrc.length);
let checksum = 0;
for (let iter = 0; iter < 10000; iter++) {
  pktSrc[0] = iter & 0xff;
  pktSrc[511] = (iter >>> 8) & 0xff;
  const cw = compressInto(pktSrc, pktCmp);
  const dw = decompressInto(pktCmp.subarray(0, cw), pktOut);
  assert(dw === 512, "hot-loop decompressed length mismatch: " + dw);
  assert(
    pktOut[0]! === pktSrc[0]! && pktOut[511]! === pktSrc[511]!,
    "hot-loop payload mismatch at iter " + iter,
  );
  checksum = (checksum + cw + pktOut[0]! + pktOut[255]!) | 0;
}
assert(checksum !== 0, "hot-loop checksum should be non-zero");

// 7. Error handling: corrupt LZ4 block & insufficient dst capacity
const garbage = new Uint8Array([0xff, 0xff, 0xff, 0xff, 0x01, 0x02, 0x03, 0x04, 0x99, 0x88, 0x77, 0x66]);
let corruptCaught = false;
try {
  decompress(garbage, 4096);
} catch (_e) {
  corruptCaught = true;
}
assert(corruptCaught, "corrupt LZ4 stream must throw");

let smallDstCompressCaught = false;
try {
  const tiny = new Uint8Array(4);
  compressInto(rand, tiny);
} catch (e) {
  smallDstCompressCaught = e instanceof RangeError;
}
assert(smallDstCompressCaught, "compressInto with tiny dst must throw RangeError");

let smallDstDecompressCaught = false;
try {
  const tinyOut = new Uint8Array(16);
  decompressInto(repCmp, tinyOut);
} catch (_e) {
  smallDstDecompressCaught = true;
}
assert(smallDstDecompressCaught, "decompressInto with tiny dst must throw");

console.log("lz4 ok", vstr, repCmp.length, checksum);
"#;

#[test]
fn lz4_end_to_end_o1_release_rc_check_and_sanitize() {
    let app = TempApp::new("e2e");
    let entry = app.write("main.ts", LZ4_TEST_PROGRAM);

    let bin_o1 = app.path().join("lz4_o1");
    let out_o1 = run_ferrits_build_and_exec(app.path(), &entry, &bin_o1, &["--rc-check"]);
    assert!(
        out_o1.contains("lz4 ok 1.10.0"),
        "unexpected O1 output: {out_o1}"
    );

    let bin_rel = app.path().join("lz4_rel");
    let out_rel =
        run_ferrits_build_and_exec(app.path(), &entry, &bin_rel, &["--release", "--rc-check"]);
    assert!(
        out_rel.contains("lz4 ok 1.10.0"),
        "unexpected release output: {out_rel}"
    );

    let bin_san = app.path().join("lz4_san");
    let out_san = run_ferrits_build_and_exec(app.path(), &entry, &bin_san, &["--sanitize"]);
    assert!(
        out_san.contains("lz4 ok 1.10.0"),
        "unexpected sanitize output: {out_san}"
    );
}

#[test]
fn lz4_wasm32_wasip1_builds_and_runs_in_wasmtime() {
    if ferrits::toolchain::wasi_sdk().is_none() {
        return;
    }
    let app = TempApp::new("wasm32");
    let entry = app.write("main.ts", LZ4_TEST_PROGRAM);

    let wasm_out = app.path().join("lz4_app.wasm");
    let build = Command::new(ferrits_bin())
        .current_dir(app.path())
        .arg(&entry)
        .arg("--target")
        .arg("wasm32-wasip1")
        .arg("-o")
        .arg(&wasm_out)
        .output()
        .expect("spawn ferrits wasm32-wasip1");
    assert!(
        build.status.success(),
        "wasm32-wasip1 build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(wasm_out.is_file(), "expected lz4_app.wasm output");

    if let Some(wasmtime) = find_wasmtime() {
        let run = Command::new(wasmtime)
            .arg(&wasm_out)
            .output()
            .expect("run wasmtime");
        assert!(
            run.status.success(),
            "wasmtime execution failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        let out_wasm = String::from_utf8_lossy(&run.stdout);
        assert!(
            out_wasm.contains("lz4 ok 1.10.0"),
            "unexpected wasm32 output: {out_wasm}"
        );
    }
}
