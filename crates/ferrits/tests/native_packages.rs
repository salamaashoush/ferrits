use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempPkg {
    dir: PathBuf,
}

impl TempPkg {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ferrits-native-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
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

impl Drop for TempPkg {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ferrits_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ferrits")
}

#[test]
fn c_package_end_to_end_rc_check_lto_and_zero_heap_escape() {
    let pkg = TempPkg::new("c-e2e");
    pkg.write(
        "package.json",
        r#"{ "name": "native-demo", "version": "1.0.0", "type": "module" }"#,
    );
    pkg.write(
        "ferrits.toml",
        r#"
[native]
name = "demo"
sources = ["c/demo.c"]
bindings = ["src/raw.d.ts"]
includes = ["include"]
abi-headers = ["include/demo.h"]
defines = { DEMO_SCALE = "3", DEMO_ENABLED = true }
unwind = true
"#,
    );
    pkg.write(
        "include/demo.h",
        r#"
#ifndef DEMO_H
#define DEMO_H
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include <ferrits.h>

int32_t demo_add_i32(int32_t a, int32_t b);
uint32_t demo_high_u32(uint32_t x);
int64_t demo_add_i53(int64_t a, int64_t b);
int64_t demo_add_i64(int64_t a, int64_t b);
bool demo_is_even(int32_t n);
float demo_dot_f32(const float *a, size_t a_len, const float *b, size_t b_len);
void demo_scale_f32(float *buf, size_t len, float factor);
int32_t demo_cstr_len(const char *s);
ferrits_str demo_greet(ferrits_str name);
ferrits_f32_array demo_make_f32(int32_t n);
ferrits_ext demo_box_new(int32_t v);
int32_t demo_box_get(ferrits_ext h);
int32_t demo_box_drops(void);
int32_t demo_renamed_symbol(int32_t x);
int32_t demo_checked_div(int32_t a, int32_t b);
double demo_pure_norm(double x, double y);
int32_t demo_double(int32_t x);
ferrits_arraybuffer demo_ext_buf(int32_t len);
int32_t demo_ext_buf_drops(void);
#endif
"#,
    );
    pkg.write(
        "c/demo.c",
        r#"
#include "demo.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

static const ferrits_type_tag BOX_TAG = { "demo.Box" };
static int32_t g_box_drops = 0;
static int32_t g_buf_drops = 0;

typedef struct { int32_t value; } DemoBox;

static void box_finalize(void *ptr, void *hint) {
  (void)ptr;
  (void)hint;
  g_box_drops++;
}

int32_t demo_add_i32(int32_t a, int32_t b) {
  return (a + b) * DEMO_SCALE;
}

uint32_t demo_high_u32(uint32_t x) {
  return x + 1u;
}

int64_t demo_add_i53(int64_t a, int64_t b) {
  return a + b;
}

int64_t demo_add_i64(int64_t a, int64_t b) {
  return a + b;
}

bool demo_is_even(int32_t n) {
  return (n & 1) == 0;
}

float demo_dot_f32(const float *a, size_t a_len, const float *b, size_t b_len) {
  size_t n = a_len < b_len ? a_len : b_len;
  float sum = 0.0f;
  for (size_t i = 0; i < n; i++) sum += a[i] * b[i];
  return sum;
}

void demo_scale_f32(float *buf, size_t len, float factor) {
  for (size_t i = 0; i < len; i++) buf[i] *= factor;
}

int32_t demo_cstr_len(const char *s) {
  return (int32_t)strlen(s);
}

ferrits_str demo_greet(ferrits_str name) {
  ferrits_str_view v = ferrits_str_as_view(name);
  char tmp[128];
  size_t prefix = 6;
  memcpy(tmp, "hello ", prefix);
  size_t n = v.len < 100 ? v.len : 100;
  ferrits_memcpy(tmp + prefix, v.ptr, n);
  return ferrits_str_new(tmp, prefix + n);
}

ferrits_f32_array demo_make_f32(int32_t n) {
  float *out = NULL;
  ferrits_f32_array arr = ferrits_f32_array_alloc((size_t)n, &out);
  for (int32_t i = 0; i < n; i++) out[i] = (float)(i * 2);
  return arr;
}

ferrits_ext demo_box_new(int32_t v) {
  void *raw = NULL;
  ferrits_ext h = ferrits_ext_alloc(sizeof(DemoBox), &BOX_TAG, box_finalize, NULL, &raw);
  ((DemoBox *)raw)->value = v;
  return h;
}

int32_t demo_box_get(ferrits_ext h) {
  DemoBox *b = (DemoBox *)ferrits_ext_get(h, &BOX_TAG);
  return b ? b->value : -1;
}

int32_t demo_box_drops(void) {
  return g_box_drops;
}

int32_t demo_renamed_symbol(int32_t x) {
  return x + 100;
}

int32_t demo_checked_div(int32_t a, int32_t b) {
  if (b == 0) ferrits_throw_range_error("division by zero");
  return a / b;
}

double demo_pure_norm(double x, double y) {
  return sqrt(x * x + y * y);
}

int32_t demo_double(int32_t x) {
  return x * 2;
}

static void ext_buf_finalize(void *ctx) {
  free(ctx);
  g_buf_drops++;
}

ferrits_arraybuffer demo_ext_buf(int32_t len) {
  uint8_t *p = (uint8_t *)malloc((size_t)len);
  for (int32_t i = 0; i < len; i++) p[i] = (uint8_t)(i + 10);
  return ferrits_arraybuffer_external(p, (size_t)len, ext_buf_finalize, p);
}

int32_t demo_ext_buf_drops(void) {
  return g_buf_drops;
}
"#,
    );
    pkg.write(
        "src/raw.d.ts",
        r#"
import type {
  i32, u32, i53, i64, f32, f64, bool, cstr,
  f32_slice, ts_str, ts_f32_array, ts_ext, ts_arraybuffer,
  Symbol, Throws, Pure, Readonly,
} from "ferrits:native";

export declare function demo_add_i32(a: i32, b: i32): i32;
export declare function demo_high_u32(x: u32): u32;
export declare function demo_add_i53(a: i53, b: i53): i53;
export declare function demo_add_i64(a: i64, b: i64): i64;
export declare function demo_is_even(n: i32): bool;
export declare function demo_dot_f32(a: f32_slice, b: f32_slice): Readonly<f32>;
export declare function demo_scale_f32(buf: f32_slice, factor: f32): void;
export declare function demo_cstr_len(s: cstr): i32;
export declare function demo_greet(name: ts_str): ts_str;
export declare function demo_make_f32(n: i32): ts_f32_array;
export declare function demo_box_new(v: i32): ts_ext;
export declare function demo_box_get(h: ts_ext): i32;
export declare function demo_box_drops(): i32;
export declare function renamedFn(x: i32): Symbol<"demo_renamed_symbol", i32>;
export declare function demo_checked_div(a: i32, b: i32): Throws<i32>;
export declare function demo_pure_norm(x: f64, y: f64): Pure<f64>;
export declare function demo_double(x: i32): i32;
export declare function demo_ext_buf(len: i32): ts_arraybuffer;
export declare function demo_ext_buf_drops(): i32;
"#,
    );
    let main = pkg.write(
        "src/main.ts",
        r#"
import {
  demo_add_i32,
  demo_high_u32,
  demo_add_i53,
  demo_add_i64,
  demo_is_even,
  demo_dot_f32,
  demo_scale_f32,
  demo_cstr_len,
  demo_greet,
  demo_make_f32,
  demo_box_new,
  demo_box_get,
  demo_box_drops,
  renamedFn,
  demo_checked_div,
  demo_pure_norm,
  demo_double,
  demo_ext_buf,
  demo_ext_buf_drops,
} from "./raw";

function testHandles(): number {
  const b = demo_box_new(77);
  return demo_box_get(b);
}

function testExtBuf(): number {
  const ab = demo_ext_buf(4);
  const view = new Uint8Array(ab);
  return (view[0] ?? 0) + (view[3] ?? 0);
}

// Verify zero-heap escape for local object passed through pure native call.
class Vec2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
function localNorm(x: number, y: number): number {
  const v = new Vec2(x, y);
  return demo_pure_norm(v.x, v.y);
}

console.log("add_i32", demo_add_i32(4, 5));
console.log("high_u32", demo_high_u32(3000000000));
console.log("add_i53", demo_add_i53(1000000000000, 234567));
console.log("add_i64", demo_add_i64(9000000000000000000n, 42n));
console.log("even", demo_is_even(4), demo_is_even(5));

const a = new Float32Array([1, 2, 3, 4]);
const b = new Float32Array([10, 20, 30, 40]);
const empty = new Float32Array(0);
console.log("dot", demo_dot_f32(a, b), demo_dot_f32(empty, empty));
demo_scale_f32(a, 2.5);
console.log("scaled", a[0], a[1], a[2], a[3]);

const dyn = "world" + "!";
console.log("cstr", demo_cstr_len("literal"), demo_cstr_len(dyn));
console.log("greet", demo_greet("ferrits"));

const mk = demo_make_f32(4);
console.log("make_f32", mk.length, mk[0], mk[3]);

console.log("handle", testHandles(), "drops", demo_box_drops());
console.log("extbuf", testExtBuf(), "drops", demo_ext_buf_drops());
console.log("renamed", renamedFn(23));

let caught = "";
try {
  demo_checked_div(10, 0);
} catch (e) {
  caught = (e as Error).message;
}
console.log("div", demo_checked_div(20, 4), "caught", caught);
console.log("norm", localNorm(3, 4));
console.log("map", [1, 2, 3].map(demo_double).join(","));
"#,
    );

    let expected = "\
add_i32 27
high_u32 3000000001
add_i53 1000000234567
add_i64 9000000000000000042n
even true false
dot 300 0
scaled 2.5 5 7.5 10
cstr 7 6
greet hello ferrits
make_f32 4 0 6
handle 77 drops 1
extbuf 23 drops 1
renamed 123
div 5 caught division by zero
norm 5
map 2,4,6
";

    // 1. Default -O1 + --rc-check
    let out1 = Command::new(ferrits_bin())
        .args(["run", "--rc-check"])
        .arg(&main)
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "-O1 --rc-check failed:\nstderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out1.stderr),
        String::from_utf8_lossy(&out1.stdout)
    );
    assert_eq!(String::from_utf8_lossy(&out1.stdout), expected);

    // 2. Release FatLTO + --rc-check
    let out2 = Command::new(ferrits_bin())
        .args(["run", "--release", "--rc-check"])
        .arg(&main)
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "--release --rc-check failed:\nstderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out2.stderr),
        String::from_utf8_lossy(&out2.stdout)
    );
    assert_eq!(String::from_utf8_lossy(&out2.stdout), expected);

    // 3. Verify `localNorm` keeps `Vec2` on stack (zero heap escape) in MIR.
    let mir = Command::new(ferrits_bin())
        .args(["build", "--emit", "mir"])
        .arg(&main)
        .output()
        .unwrap();
    assert!(mir.status.success(), "{}", String::from_utf8_lossy(&mir.stderr));
    let mir_text = String::from_utf8_lossy(&mir.stdout);
    let norm_body = mir_text
        .split("fn ")
        .find(|s| s.contains("localNorm"))
        .unwrap_or(&mir_text);
    assert!(
        !norm_body.contains("heap new"),
        "expected localNorm to avoid heap allocation:\n{norm_body}"
    );
}

#[test]
fn cpp_package_compiles_and_links() {
    let pkg = TempPkg::new("cpp");
    pkg.write("package.json", r#"{ "name": "cpp-demo", "version": "1.0.0" }"#);
    pkg.write(
        "ferrits.toml",
        r#"
[native]
sources = ["cpp/sort.cpp"]
bindings = ["src/sort.d.ts"]
cxx-std = "c++20"
"#,
    );
    pkg.write(
        "cpp/sort.cpp",
        r#"
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <ferrits.h>

extern "C" void cpp_sort_i32(int32_t *data, size_t len) {
  if (len > 1) std::sort(data, data + len);
}
"#,
    );
    pkg.write(
        "src/sort.d.ts",
        r#"
import type { i32_slice } from "ferrits:native";
export declare function cpp_sort_i32(data: i32_slice): void;
"#,
    );
    let main = pkg.write(
        "src/main.ts",
        r#"
import { cpp_sort_i32 } from "./sort";
const arr = new Int32Array([9, -2, 5, 1, 7]);
cpp_sort_i32(arr);
console.log(arr[0], arr[1], arr[2], arr[3], arr[4]);
"#,
    );

    let out = Command::new(ferrits_bin())
        .args(["run", "--release", "--rc-check"])
        .arg(&main)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "C++ package failed:\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "-2 1 5 7 9\n");
}

#[test]
fn abi_header_mismatch_fails_compile() {
    let pkg = TempPkg::new("abi-err");
    pkg.write("package.json", r#"{ "name": "abi-bad", "version": "1.0.0" }"#);
    pkg.write(
        "ferrits.toml",
        r#"
[native]
sources = ["c/bad.c"]
bindings = ["src/bad.d.ts"]
includes = ["include"]
abi-headers = ["include/bad.h"]
"#,
    );
    pkg.write(
        "include/bad.h",
        r#"
#include <stdint.h>
int32_t mismatch_fn(int32_t x);
"#,
    );
    pkg.write(
        "c/bad.c",
        r#"
#include "bad.h"
int32_t mismatch_fn(int32_t x) { return x + 1; }
"#,
    );
    pkg.write(
        "src/bad.d.ts",
        r#"
import type { i32, f64 } from "ferrits:native";
export declare function mismatch_fn(x: i32): f64;
"#,
    );
    let main = pkg.write(
        "src/main.ts",
        r#"
import { mismatch_fn } from "./bad";
console.log(mismatch_fn(1));
"#,
    );

    let out = Command::new(ferrits_bin())
        .arg("check")
        .arg(&main)
        .output()
        .unwrap();
    assert!(!out.status.success(), "expected ABI mismatch to fail `ferrits check`");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("ABI mismatch") && stderr.contains("bad.d.ts"),
        "expected ABI mismatch diagnostic referencing bad.d.ts, got:\n{stderr}"
    );
}

#[test]
fn refused_member_and_depfile_header_invalidation() {
    // 1. Refused<Reason>
    let pkg1 = TempPkg::new("refused");
    pkg1.write("package.json", r#"{ "name": "refused-pkg", "version": "1.0.0" }"#);
    pkg1.write(
        "ferrits.toml",
        r#"
[native]
bindings = ["src/raw.d.ts"]
"#,
    );
    pkg1.write(
        "src/raw.d.ts",
        r#"
import type { Refused } from "ferrits:native";
export declare function gpu_only(): Refused<"requires hardware GPU">;
"#,
    );
    let main1 = pkg1.write(
        "src/main.ts",
        r#"
import { gpu_only } from "./raw";
gpu_only();
"#,
    );
    let out1 = Command::new(ferrits_bin())
        .arg("check")
        .arg(&main1)
        .output()
        .unwrap();
    assert!(!out1.status.success(), "expected Refused function to fail");
    assert!(
        String::from_utf8_lossy(&out1.stderr).contains("requires hardware GPU"),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );

    // 2. Depfile header invalidation: editing ONLY an included header must rebuild!
    let pkg2 = TempPkg::new("depfile");
    pkg2.write("package.json", r#"{ "name": "dep-pkg", "version": "1.0.0" }"#);
    pkg2.write(
        "ferrits.toml",
        r#"
[native]
sources = ["c/val.c"]
bindings = ["src/val.d.ts"]
includes = ["include"]
"#,
    );
    pkg2.write("include/val.h", "#define VAL_MAGIC 42\n");
    pkg2.write(
        "c/val.c",
        r#"
#include <stdint.h>
#include "val.h"
int32_t get_magic(void) { return VAL_MAGIC; }
"#,
    );
    pkg2.write(
        "src/val.d.ts",
        r#"
import type { i32 } from "ferrits:native";
export declare function get_magic(): i32;
"#,
    );
    let main2 = pkg2.write(
        "src/main.ts",
        r#"
import { get_magic } from "./val";
console.log(get_magic());
"#,
    );

    let r1 = Command::new(ferrits_bin()).args(["run"]).arg(&main2).output().unwrap();
    assert!(r1.status.success(), "{}", String::from_utf8_lossy(&r1.stderr));
    assert_eq!(String::from_utf8_lossy(&r1.stdout), "42\n");

    // Edit ONLY include/val.h without touching c/val.c or src/main.ts.
    pkg2.write("include/val.h", "#define VAL_MAGIC 99\n");

    let r2 = Command::new(ferrits_bin()).args(["run"]).arg(&main2).output().unwrap();
    assert!(r2.status.success(), "{}", String::from_utf8_lossy(&r2.stderr));
    assert_eq!(String::from_utf8_lossy(&r2.stdout), "99\n");
}

#[test]
fn sanitize_and_wasm_native_package() {
    let pkg = TempPkg::new("san-wasm");
    pkg.write("package.json", r#"{ "name": "san-wasm", "version": "1.0.0" }"#);
    pkg.write(
        "ferrits.toml",
        r#"
[native]
sources = ["c/sum.c"]
bindings = ["src/sum.d.ts"]
"#,
    );
    pkg.write(
        "c/sum.c",
        r#"
#include <stddef.h>
#include <stdint.h>
int32_t sum_u8(const uint8_t *p, size_t len) {
  int32_t acc = 0;
  for (size_t i = 0; i < len; i++) acc += (int32_t)p[i];
  return acc;
}
"#,
    );
    pkg.write(
        "src/sum.d.ts",
        r#"
import type { i32, u8_slice } from "ferrits:native";
export declare function sum_u8(p: u8_slice): i32;
"#,
    );
    let main = pkg.write(
        "src/main.ts",
        r#"
import { sum_u8 } from "./sum";
const b = new Uint8Array([10, 20, 30, 40]);
console.log(sum_u8(b));
"#,
    );

    // 1. ASan + UBSan
    let san = Command::new(ferrits_bin())
        .args(["run", "--sanitize"])
        .arg(&main)
        .output()
        .unwrap();
    assert!(
        san.status.success(),
        "--sanitize failed:\n{}",
        String::from_utf8_lossy(&san.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&san.stdout), "100\n");

    // 2. Wasm32-wasip1 (when wasi-sdk and wasmtime are installed on this host)
    if ferrits::toolchain::wasi_sdk().is_some() {
        let wasm_out = pkg.path().join("app.wasm");
        let build = Command::new(ferrits_bin())
            .args(["build", "--target", "wasm32-wasip1", "--release", "-o"])
            .arg(&wasm_out)
            .arg(&main)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "wasm32-wasip1 build failed:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(ferrits_bin())
            .args(["run", "--target", "wasm32-wasip1"])
            .arg(&main)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "wasm32-wasip1 run failed:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout), "100\n");
    }
}

#[test]
fn invalid_native_manifest_diagnostics() {
    // 1. Duplicate `[[native]]` group names
    let pkg_dup = TempPkg::new("diag-dup");
    pkg_dup.write("package.json", r#"{ "name": "diag-dup", "version": "1.0.0" }"#);
    pkg_dup.write("c/a.c", "int a(void) { return 1; }\n");
    pkg_dup.write("c/b.c", "int b(void) { return 2; }\n");
    pkg_dup.write(
        "ferrits.toml",
        r#"
[[native]]
name = "dup"
sources = ["c/a.c"]

[[native]]
name = "dup"
sources = ["c/b.c"]
"#,
    );
    let main_dup = pkg_dup.write("src/main.ts", "console.log(1);\n");
    let out_dup = Command::new(ferrits_bin())
        .arg("check")
        .arg(&main_dup)
        .output()
        .unwrap();
    assert!(!out_dup.status.success(), "expected duplicate group name to fail");
    let stderr_dup = String::from_utf8_lossy(&out_dup.stderr);
    assert!(
        stderr_dup.contains("ferrits.toml") && stderr_dup.contains("duplicate native group"),
        "unexpected stderr for duplicate native group:\n{stderr_dup}"
    );

    // 2. Malformed `c-std` and non-existent `abi-headers`
    let pkg_bad = TempPkg::new("diag-bad");
    pkg_bad.write("package.json", r#"{ "name": "diag-bad", "version": "1.0.0" }"#);
    pkg_bad.write("c/ok.c", "int ok(void) { return 0; }\n");
    pkg_bad.write(
        "ferrits.toml",
        r#"
[native]
sources = ["c/ok.c"]
c-std = "-std=c17"
abi-headers = ["include/does_not_exist.h"]
"#,
    );
    let main_bad = pkg_bad.write("src/main.ts", "console.log(1);\n");
    let out_bad = Command::new(ferrits_bin())
        .arg("check")
        .arg(&main_bad)
        .output()
        .unwrap();
    assert!(!out_bad.status.success(), "expected invalid c-std / missing abi-header to fail");
    let stderr_bad = String::from_utf8_lossy(&out_bad.stderr);
    assert!(
        stderr_bad.contains("ferrits.toml")
            && stderr_bad.contains("native.c-std")
            && stderr_bad.contains("include/does_not_exist.h"),
        "unexpected stderr for malformed c-std / missing abi-header:\n{stderr_bad}"
    );

    // 3. Empty `[native]` section
    let pkg_empty = TempPkg::new("diag-empty");
    pkg_empty.write("package.json", r#"{ "name": "diag-empty", "version": "1.0.0" }"#);
    pkg_empty.write(
        "ferrits.toml",
        r#"
[native]
c-std = "c17"
"#,
    );
    let main_empty = pkg_empty.write("src/main.ts", "console.log(1);\n");
    let out_empty = Command::new(ferrits_bin())
        .arg("check")
        .arg(&main_empty)
        .output()
        .unwrap();
    assert!(!out_empty.status.success(), "expected empty [native] group to fail");
    let stderr_empty = String::from_utf8_lossy(&out_empty.stderr);
    assert!(
        stderr_empty.contains("ferrits.toml") && stderr_empty.contains("declares no"),
        "unexpected stderr for empty [native] group:\n{stderr_empty}"
    );
}
