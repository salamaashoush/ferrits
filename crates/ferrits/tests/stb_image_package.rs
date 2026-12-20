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
            "ferrits-stb-image-test-{tag}-{}-{id}",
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
            let src = repo_root.join("packages/stb_image");
            let dst = dir.join("node_modules/@ferrits/stb_image");
            std::os::unix::fs::symlink(&src, &dst).unwrap();
        }

        let app = Self { dir };
        app.write(
            "package.json",
            r#"{ "name": "stb-image-app", "version": "1.0.0", "type": "module" }"#,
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

const STB_IMAGE_TEST_PROGRAM: &str = r#"
import {
  info,
  decodeRGBA,
  decodeRGBAInto,
  encodePNG,
  encodeBMP,
  encodeTGA,
  encodeJPEG,
  resizeRGBA,
  resizeRGBAInto,
} from "@ferrits/stb_image";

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

// Construct a 32x24 RGBA8888 linear gradient pattern with varying alpha
const W = 32;
const H = 24;
const src = new Uint8Array(W * H * 4);
for (let y = 0; y < H; y++) {
  for (let x = 0; x < W; x++) {
    const idx = (y * W + x) * 4;
    src[idx + 0] = (x * 8) & 0xff;
    src[idx + 1] = (y * 10) & 0xff;
    src[idx + 2] = (x * 4 + y * 5) & 0xff;
    src[idx + 3] = 192 + ((x + y) & 63);
  }
}

// 1. PNG lossless round-trip (exact pixel-for-pixel match)
const png = encodePNG(src, W, H, 4);
assert(
  png.length > 8 && png[0]! === 0x89 && png[1]! === 0x50 && png[2]! === 0x4e && png[3]! === 0x47,
  "invalid PNG signature",
);
const pngMeta = info(png);
assert(
  pngMeta.width === W && pngMeta.height === H && pngMeta.channels === 4,
  "PNG info mismatch: " + pngMeta.width + "x" + pngMeta.height + "x" + pngMeta.channels,
);
const pngDec = decodeRGBA(png);
assert(
  pngDec.width === W && pngDec.height === H && pngDec.channels === 4,
  "PNG decode metadata mismatch",
);
assert(bytesEqual(src, pngDec.pixels), "PNG lossless round-trip pixel mismatch");

// 2. BMP lossless RGBA round-trip (stb_image_write v1.19 writes 32-bit v4 BMP for 4 channels)
const bmp = encodeBMP(src, W, H, 4);
assert(bmp.length > 54 && bmp[0]! === 0x42 && bmp[1]! === 0x4d, "invalid BMP signature");
const bmpMeta = info(bmp);
assert(bmpMeta.width === W && bmpMeta.height === H, "BMP info dimension mismatch");
const bmpDec = decodeRGBA(bmp);
assert(bmpDec.width === W && bmpDec.height === H, "BMP decode dimension mismatch");
assert(bytesEqual(src, bmpDec.pixels), "BMP lossless RGBA round-trip pixel mismatch");

// 3. TGA lossless RGBA round-trip (exact pixel-for-pixel match)
const tga = encodeTGA(src, W, H, 4);
assert(tga.length > 18, "TGA output unexpectedly short");
const tgaMeta = info(tga);
assert(
  tgaMeta.width === W && tgaMeta.height === H && tgaMeta.channels === 4,
  "TGA info mismatch",
);
const tgaDec = decodeRGBA(tga);
assert(
  tgaDec.width === W && tgaDec.height === H && tgaDec.channels === 4,
  "TGA decode metadata mismatch",
);
assert(bytesEqual(src, tgaDec.pixels), "TGA lossless round-trip pixel mismatch");

// 4. JPEG encode + decode (valid dimensions + close pixel values)
const jpg = encodeJPEG(src, W, H, 4, 92);
assert(jpg.length > 16 && jpg[0]! === 0xff && jpg[1]! === 0xd8, "invalid JPEG signature");
const jpgMeta = info(jpg);
assert(
  jpgMeta.width === W && jpgMeta.height === H && jpgMeta.channels === 3,
  "JPEG info mismatch",
);
const jpgDec = decodeRGBA(jpg);
assert(
  jpgDec.width === W && jpgDec.height === H && jpgDec.channels === 3,
  "JPEG decode metadata mismatch",
);
let totalDiff = 0;
let maxDiff = 0;
for (let i = 0; i < W * H; i++) {
  const o = i * 4;
  const dr = Math.abs(jpgDec.pixels[o + 0]! - src[o + 0]!);
  const dg = Math.abs(jpgDec.pixels[o + 1]! - src[o + 1]!);
  const db = Math.abs(jpgDec.pixels[o + 2]! - src[o + 2]!);
  if (dr > maxDiff) maxDiff = dr;
  if (dg > maxDiff) maxDiff = dg;
  if (db > maxDiff) maxDiff = db;
  totalDiff += dr + dg + db;
  assert(jpgDec.pixels[o + 3]! === 255, "JPEG decoded alpha must be 255");
}
const avgDiff = totalDiff / (W * H * 3);
assert(maxDiff < 28 && avgDiff < 8, "JPEG fidelity drift: max=" + maxDiff + " avg=" + avgDiff);

// 5. decodeRGBAInto zero-alloc buffer reuse loop
const reuseBuf = new Uint8Array(W * H * 4);
for (let iter = 0; iter < 50; iter++) {
  const encoded = (iter & 1) === 0 ? png : tga;
  const meta = decodeRGBAInto(encoded, reuseBuf);
  assert(meta.width === W && meta.height === H && meta.channels === 4, "reuse meta mismatch");
  assert(bytesEqual(src, reuseBuf), "reuse decode pixel mismatch at iter " + iter);
}

// 6. resizeRGBA & resizeRGBAInto: 32x24 -> 16x12 gradient verification
const RW = 16;
const RH = 12;
const resized = resizeRGBA(src, W, H, RW, RH);
assert(resized.length === RW * RH * 4, "resized buffer length mismatch");

// Check top-left (0, 0), center (8, 6), and bottom-right (15, 11)
const tlR = resized[0]!;
const tlG = resized[1]!;
assert(tlR < 20 && tlG < 20, "resized top-left not dark: " + tlR + "," + tlG);

const centerIdx = (6 * RW + 8) * 4;
const cR = resized[centerIdx + 0]!;
const cG = resized[centerIdx + 1]!;
const cB = resized[centerIdx + 2]!;
const cA = resized[centerIdx + 3]!;
assert(Math.abs(cR - 132) <= 12, "resized center R out of range: " + cR);
assert(Math.abs(cG - 125) <= 12, "resized center G out of range: " + cG);
assert(Math.abs(cB - 128) <= 12, "resized center B out of range: " + cB);
assert(cA >= 192 && cA <= 255, "resized center A out of range: " + cA);

const brIdx = ((RH - 1) * RW + (RW - 1)) * 4;
const brR = resized[brIdx + 0]!;
const brG = resized[brIdx + 1]!;
assert(brR > 220 && brG > 205, "resized bottom-right not bright: " + brR + "," + brG);

const resizedIntoBuf = new Uint8Array(RW * RH * 4);
const resizedBytes = resizeRGBAInto(src, W, H, resizedIntoBuf, RW, RH);
assert(resizedBytes === RW * RH * 4, "resizeRGBAInto byte count mismatch");
assert(bytesEqual(resized, resizedIntoBuf), "resizeRGBAInto output mismatch");

// 7. Error handling: corrupt image bytes & undersized buffers
const corrupt = new Uint8Array([0xde, 0xad, 0xbe, 0xef, 0x01, 0x02, 0x03, 0x04, 0x55, 0x66]);

let infoCorruptCaught = false;
try {
  info(corrupt);
} catch (_e) {
  infoCorruptCaught = true;
}
assert(infoCorruptCaught, "info(corrupt) must throw");

let decodeCorruptCaught = false;
try {
  decodeRGBA(corrupt);
} catch (_e) {
  decodeCorruptCaught = true;
}
assert(decodeCorruptCaught, "decodeRGBA(corrupt) must throw");

let decodeIntoCorruptCaught = false;
try {
  decodeRGBAInto(corrupt, reuseBuf);
} catch (_e) {
  decodeIntoCorruptCaught = true;
}
assert(decodeIntoCorruptCaught, "decodeRGBAInto(corrupt) must throw");

let decodeTooSmallCaught = false;
try {
  decodeRGBAInto(png, new Uint8Array(16));
} catch (e) {
  decodeTooSmallCaught = e instanceof RangeError;
}
assert(decodeTooSmallCaught, "decodeRGBAInto with undersized buffer must throw RangeError");

let encodeTooSmallCaught = false;
try {
  encodePNG(new Uint8Array(16), W, H, 4);
} catch (e) {
  encodeTooSmallCaught = e instanceof RangeError;
}
assert(encodeTooSmallCaught, "encodePNG with undersized pixels must throw RangeError");

let encodeBadDimsCaught = false;
try {
  encodePNG(src, 0, H, 4);
} catch (e) {
  encodeBadDimsCaught = e instanceof RangeError;
}
assert(encodeBadDimsCaught, "encodePNG with zero width must throw RangeError");

let resizeTooSmallSrcCaught = false;
try {
  resizeRGBA(new Uint8Array(16), W, H, RW, RH);
} catch (e) {
  resizeTooSmallSrcCaught = e instanceof RangeError;
}
assert(resizeTooSmallSrcCaught, "resizeRGBA with undersized src must throw RangeError");

let resizeTooSmallDstCaught = false;
try {
  resizeRGBAInto(src, W, H, new Uint8Array(16), RW, RH);
} catch (e) {
  resizeTooSmallDstCaught = e instanceof RangeError;
}
assert(resizeTooSmallDstCaught, "resizeRGBAInto with undersized dst must throw RangeError");

console.log("stb_image ok", png.length, bmp.length, tga.length, jpg.length, resized.length);
"#;

#[test]
fn stb_image_end_to_end_o1_release_rc_check_and_sanitize() {
    let app = TempApp::new("e2e");
    let entry = app.write("main.ts", STB_IMAGE_TEST_PROGRAM);

    let bin_o1 = app.path().join("stb_image_o1");
    let out_o1 = run_ferrits_build_and_exec(app.path(), &entry, &bin_o1, &["--rc-check"]);
    assert!(
        out_o1.contains("stb_image ok"),
        "unexpected O1 output: {out_o1}"
    );

    let bin_rel = app.path().join("stb_image_rel");
    let out_rel =
        run_ferrits_build_and_exec(app.path(), &entry, &bin_rel, &["--release", "--rc-check"]);
    assert!(
        out_rel.contains("stb_image ok"),
        "unexpected release output: {out_rel}"
    );

    let bin_san = app.path().join("stb_image_san");
    let out_san = run_ferrits_build_and_exec(app.path(), &entry, &bin_san, &["--sanitize"]);
    assert!(
        out_san.contains("stb_image ok"),
        "unexpected sanitize output: {out_san}"
    );
}

#[test]
fn stb_image_wasm32_wasip1_builds_and_runs_in_wasmtime() {
    if ferrits::toolchain::wasi_sdk().is_none() {
        return;
    }
    let app = TempApp::new("wasm32-wasip1");
    let entry = app.write("main.ts", STB_IMAGE_TEST_PROGRAM);

    let wasm_out = app.path().join("stb_image_app.wasm");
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
    assert!(wasm_out.is_file(), "expected stb_image_app.wasm output");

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
            out_wasm.contains("stb_image ok"),
            "unexpected wasm32 output: {out_wasm}"
        );
    }
}

#[test]
fn stb_image_wasm32_browser_builds() {
    if ferrits::toolchain::wasi_sdk().is_none() {
        return;
    }
    let app = TempApp::new("wasm32-browser");
    let entry = app.write("main.ts", STB_IMAGE_TEST_PROGRAM);

    let wasm_out = app.path().join("stb_image_browser.wasm");
    let build = Command::new(ferrits_bin())
        .current_dir(app.path())
        .arg(&entry)
        .arg("--target")
        .arg("wasm32-browser")
        .arg("-o")
        .arg(&wasm_out)
        .output()
        .expect("spawn ferrits wasm32-browser");
    assert!(
        build.status.success(),
        "wasm32-browser build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let wasm_bytes = std::fs::read(&wasm_out).expect("read stb_image_browser.wasm");
    assert!(
        wasm_bytes.len() > 10_000 && &wasm_bytes[..4] == b"\0asm",
        "invalid wasm32-browser binary ({} bytes)",
        wasm_bytes.len()
    );
}
