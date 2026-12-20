# Native Packages (`packages/`)

First-class native packages bundled in this repository. Each package pairs
vendored C sources, a declarative `[native]` / `[[native]]` manifest in
`ferrits.toml`, compile-time ABI-verified `ferrits:native` declarations, and an
idiomatic TypeScript API that compiles directly into the binary under FatLTO
with deterministic Perceus RC ownership.

For architecture, manifest keys, ABI verification, and authoring guidelines, see
[`docs/design/native-packages.md`](../docs/design/native-packages.md).

## Catalog

| Package | Upstream & Version | License | Targets | `abi-headers` | Entry points (`exports`) |
|-|-|-|-|-|-|
| [`@ferrits/raylib`](raylib/) | raylib `6.1-dev` + raygui `5.0` (SDL3 / OpenGL 3.3 / WebGL2) | zlib/libpng | Linux, macOS, `wasm32-browser` (`wasi` refused via `unsupported`) | `c/gfx_abi.h` | `.` (`./index.ts`), `./raylib` (`./raylib.ts`), `./loop` (`./loop.ts`), `./gui` (`./gui.ts`) |
| [`@ferrits/box2d`](box2d/) | Box2D `v3.3.0` | MIT | Linux, macOS, `wasm32-wasip1`, `wasm32-browser` | `c/box2d_abi.h` | `.` (`./src/index.ts`), `./raw` (`./src/raw.d.ts`) |
| [`@ferrits/box3d`](box3d/) | Box3D `v0.2.0` | MIT | Linux, macOS, `wasm32-wasip1`, `wasm32-browser` | `c/box3d_abi.h` | `.` (`./src/index.ts`), `./raw` (`./src/raw.d.ts`) |
| [`@ferrits/lz4`](lz4/) | LZ4 `v1.10.0` | BSD-2-Clause | Linux, macOS, `wasm32-wasip1`, `wasm32-browser` | `native/lz4_shim.h` | `.` (`./src/index.ts`), `./raw` (`./src/raw.d.ts`) |
| [`@ferrits/stb_image`](stb_image/) | `nothings/stb` (`stb_image` `v2.34`, `stb_image_write` `v1.19`, `stb_image_resize2` `v2.51`) | Public Domain / MIT | Linux, macOS, `wasm32-wasip1`, `wasm32-browser` | `native/stb_image_shim.h` | `.` (`./src/index.ts`), `./raw` (`./src/raw.d.ts`) |

## Quick Usage

### `@ferrits/raylib`

2D/3D graphics, windowing, audio, input, and immediate-mode GUI (`raygui`).
Uses `capabilities = ["window"]` (SDL3) on desktop and `browser/raylib-host.js`
on `wasm32-browser`.

```ts
import { window, draw, frame, input, Key } from "@ferrits/raylib";
import { RED, RAYWHITE } from "@ferrits/math/colors";

window.open(900, 560, "hello");
let at = window.centre;
await frame((dt) => {
  at = at.add(input.direction(Key.A, Key.D, Key.W, Key.S).scale(300 * dt));
  draw.clear(RAYWHITE);
  draw.circle(at, 24, RED);
});
```

### `@ferrits/box2d`

2D rigid-body physics (Box2D v3.3.0) with RC-managed `World` lifetime, unboxed
`i53` generational body handles, and zero-allocation `Float32Array` out-slices.

```ts
import { World, BodyType } from "@ferrits/box2d";

const world = new World({ gravity: { x: 0, y: -9.81 } });
const ground = world.createBody({ type: BodyType.Static, x: 0, y: -1 });
ground.addBox(20, 1);

const box = world.createBody({ type: BodyType.Dynamic, x: 0, y: 4 });
box.addBox(0.5, 0.5, { density: 1, friction: 0.4 });

const pos = new Float32Array(2);
for (let i = 0; i < 60; i++) world.step(1 / 60, 4);
box.getPositionInto(pos);
```

### `@ferrits/box3d`

3D rigid-body physics (Box3D v0.2.0) following the same RC `World3D` + unboxed
`i53` handle and `Float32Array` out-slice architecture.

```ts
import { World3D, BodyType } from "@ferrits/box3d";

const world = new World3D({ gravity: { x: 0, y: -9.81, z: 0 } });
const floor = world.createBody({ type: BodyType.Static, position: { x: 0, y: -1, z: 0 } });
floor.addBox(20, 1, 20);

const ball = world.createBody({ type: BodyType.Dynamic, position: { x: 0, y: 5, z: 0 } });
ball.addSphere(0.5, 0, 0, 0, { density: 1, restitution: 0.5 });

const pos = new Float32Array(3);
for (let i = 0; i < 60; i++) world.step(1 / 60, 4);
ball.getPositionInto(pos);
```

### `@ferrits/lz4`

Ultra-fast lossless block and framed compression (LZ4 v1.10.0) compiled as pure
C11 (`LZ4_FREESTANDING = "0"`, zero OS syscalls).

```ts
import { compressBound, compressInto, decompressInto, compressFrame, decompressFrame } from "@ferrits/lz4";

const input = new TextEncoder().encode("hello ferrits ".repeat(128));

// Zero-allocation slice-to-slice hot path
const compressed = new Uint8Array(compressBound(input.length));
const written = compressInto(input, compressed);
const restored = new Uint8Array(input.length);
decompressInto(compressed.subarray(0, written), restored);

// Self-describing length-prefixed frame
const frame = compressFrame(input);
const decoded = decompressFrame(frame);
```

### `@ferrits/stb_image`

Zero-OS-dependency PNG/JPEG/BMP/TGA decode, encode, and RGBA resizing
(`STBI_NO_STDIO` / `STBI_WRITE_NO_STDIO`, static `stbi_*`/`stbir_*` linkage so
it coexists cleanly with `@ferrits/raylib`).

```ts
import { encodePNG, decodeRGBAInto, resizeRGBAInto } from "@ferrits/stb_image";

const rgba = new Uint8Array(4 * 4 * 4);
rgba.fill(255);

// Encode raw RGBA pixels to PNG in memory
const png = encodePNG(rgba, 4, 4, 4);

// Zero-allocation decode & resize into caller-owned buffers
const decoded = new Uint8Array(4 * 4 * 4);
decodeRGBAInto(png, decoded);

const resized = new Uint8Array(8 * 8 * 4);
resizeRGBAInto(decoded, 4, 4, resized, 8, 8);
```

## Inspecting Manifests & Running Tests

Inspect the resolved native groups, language standards, link libraries, ABI
headers, and browser host plugins for any entry point and target:

```sh
ferrits config app.ts
ferrits config --target=wasm32-wasip1 app.ts
ferrits config --target=wasm32-browser app.ts
```

Run each package's integration test suite (covering `-O1`, `--release` FatLTO,
`--rc-check`, `--sanitize`, and `wasm32` targets where supported):

```sh
# Native package pipeline, ABI verification, depfile caching, and manifest diagnostics
cargo test --release -p ferrits --test native_packages

# @ferrits/raylib (desktop SDL3 window ownership & 3D arena end-to-end + wasm32-browser)
cargo test --release -p ferrits --test window_platform
cargo test --release -p ferrits --test arena3d_e2e

# @ferrits/box2d and @ferrits/box3d (native FatLTO, sanitize, combined wasm32-wasip1)
cargo test --release -p ferrits --test physics_packages

# @ferrits/lz4 (native FatLTO, --rc-check, --sanitize, wasm32-wasip1)
cargo test --release -p ferrits --test lz4_package

# @ferrits/stb_image (decode/encode/resize, native FatLTO, --rc-check, --sanitize, wasm32-wasip1)
cargo test --release -p ferrits --test stb_image_package
```
