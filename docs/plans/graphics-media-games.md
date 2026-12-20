# Graphics, Media, Audio & Hardware Expansion Plan (Serious Games & Interactive Apps)

> [!NOTE]
> `work/rc` has been refreshed (`5,967` ledger members built) and fast-forward merged cleanly into `main` (`71c6f080`). All new work starts on a fresh branch (e.g. `work/graphics-media-games`) built on top of `main` and enforced by our 3-tier runtime policy ([docs/design/runtime.md](file:///home/sashoush/Workspace/ferrits/docs/design/runtime.md)), `MAX_RUNTIME_C_UNITS`, and `just corpus`.

---

## Baseline: Where We Start From

Our Web-standard graphics/media foundation is already strong and benchmarked against raw C++/Chrome:

| Subsystem | Current Stack | Measured Baseline |
|---|---|---|
| **WebGPU** | `lib/@ferrits/webgpu/` over **Dawn** | 20k triangles: **59.43M instr/frame** vs C+Dawn **57.73M** (`+2.9%`, faster than Chrome); `GPURenderBundle`: **18.44M** vs **18.43M** (`+0.1%`). Swapchain fence/semaphore pool already patched (`1.12s → 0.02s` kernel time). |
| **Canvas 2D & Vector** | `lib/@ferrits/canvas/` + `lib/@ferrits/geometry/` over **Skia Graphite** on the WebGPU device | Full 2D game frame (2k sprites + 500 circles + 300 rects + 100 labels): **8.75M instr/frame** vs **Raylib 10.32M** (**18% faster than Raylib**); 4k circles: **+4.4%** of raw C++ Skia. |
| **Web Audio** | `lib/@ferrits/audio/` over Chrome-matched C engine (`runtime/audio*.c`) | Full DSP graph + `AudioWorklet` + HRTF `PannerNode` + `decodeAudioData` (WAV/FLAC/MP3/Vorbis/Opus/AAC/HE-AAC/MKV/MP4), within `1e-7` of Chrome across 31 suites. |
| **WebCodecs & Images** | `lib/@ferrits/webcodecs/` over libvpx, dav1d, libaom, OpenH264, VA-API, libopus, libjpeg-turbo, PNG | Full `AudioDecoder`/`AudioEncoder`/`VideoDecoder`/`VideoEncoder`/`VideoFrame`/`ImageDecoder` held to Chrome across 23 suites. |
| **Windowing & Gamepad** | `lib/@ferrits/window/` over **SDL3** | HiDPI, multi-monitor, fullscreen, pointer lock, cursors, IME, clipboard, async `events()`/`frames()`, and `navigator.getGamepads()`. |

```mermaid
flowchart TB
    App["Game / Interactive App (TypeScript)"]
    subgraph WebAPIs["Tier 2: Standard Web APIs (lib/@ferrits/* & lib/global/*)"]
        GPU["WebGPU + RenderBundle + ExternalTexture"]
        C2D["Canvas 2D + OffscreenCanvas + Path2D + DOMMatrix"]
        WIN["Window + rAF + Pointer/Keyboard/Gamepad Events"]
        AUD["Web Audio + AudioWorklet + Spatial HRTF"]
        MED["WebCodecs + ImageDecoder + MediaStream + MediaRecorder"]
        HW["WebSerial + WebMIDI + WebHID + WebUSB + Web Bluetooth"]
    end
    subgraph Core["Tier 1: Thin Native Shims (runtime/*.c)"]
        DAWN["Dawn (Vulkan / Metal / D3D12)"]
        SKIA["Skia Graphite (shared GPUDevice)"]
        SDL["SDL3 (Window, Input, Audio, Gamepad)"]
        CODEC["dav1d / libvpx / libaom / OpenH264 / VA-API / VideoToolbox"]
        OS["PipeWire / V4L2 / termios / ALSA / hidraw / libusb / BlueZ"]
    end
    App --> WebAPIs
    GPU --> DAWN
    C2D --> SKIA --> DAWN
    WIN --> SDL
    AUD --> SDL
    MED --> CODEC
    MED --> OS
    HW --> OS
```

---

## Phase 1 — WebGPU Optimization & Completeness (Zero-Overhead 3D/Compute)

**Goal:** Match raw C/Dawn on hot draw paths (eliminating the remaining `+2.9%` / `+7.4%` per-call overhead), finish missing WebGPU 1.0/game features, and close WebGPU ↔ Media/Canvas zero-copy interop.

### 1.1 Hot-Path Draw & Upload Optimization
- **Unboxed `i32` fast paths for encoder calls**: Replace `double → checked u32` conversions on `draw`, `drawIndexed`, `drawIndirect`, `drawIndexedIndirect`, `dispatchWorkgroups`, `setVertexBuffer`, `setIndexBuffer`, `setViewport`, `setScissorRect`, and `setBindGroup` with `Repr::Int`-friendly fast paths in `runtime/webgpu.c` and `crates/ferrits-core/src/api/webgpu.rs` (targeting the remaining 70 instructions/draw-call gap vs `benchmarks/webgpu/frames.c`).
- **Zero-allocation `setBindGroup` with dynamic offsets**: Add a direct `Uint32Array` pointer+offset+length fast path (`ts_gpu_set_bind_group_u32`) alongside `number[]` so games using ring-buffered uniform pools pay **0 allocations** and **0 double-to-u32 loops** per draw (`+7.4% → < +2%` vs C).
- **Zero-copy `queue.writeBuffer` / `queue.writeTexture` slicing**: Ensure typed-array subviews pass `(base_ptr + byteOffset, byteLength)` directly to Dawn without intermediate copies or bounds-check overhead in tight frame loops.
- **Swapchain present-mode & frame-latency control**: Expose `presentMode` (`"fifo"`, `"mailbox"`, `"immediate"`) and configurable frame-in-flight pacing on native `GPUCanvasContext.configure` so competitive/high-refresh (120/240/360 Hz) games can choose tear-free low-latency `mailbox` or uncapped `immediate`.

### 1.2 WebGPU Parity & Game Features
- **`GPUDevice.lost`, `GPUDeviceLostInfo`, and `uncapturederror` (`EventTarget`)**: Complete the missing `GPUDevice` error/lifecycle surface noted in `docs/design/webgpu.md` so games recover gracefully from GPU resets and catch shader/pipeline validation bugs cleanly.
- **Zero-copy `VideoFrame` → WebGPU (`device.importExternalTexture` + `queue.copyExternalImageToTexture`)**: Support importing decoded `VideoFrame`s (including VA-API / YUV planes with YUV→RGB GPU conversion & HDR tone mapping) directly into WebGPU shaders for cutscenes, animated UI textures, and live camera feeds.
- **Worker-thread WebGPU & multi-window surfaces**: Verify `GPUDevice` + `OffscreenCanvas` rendering from `Worker` threads (dedicated render thread decoupled from simulation/UI) and multiple simultaneous `Window` swapchains sharing one `GPUDevice`.
- **Optional game-critical Dawn features**: Enable and expose `timestamp-query`, `indirect-first-instance`, `shader-f16`, `bgra8unorm-storage`, `texture-compression-bc` / `etc2` / `astc`, `float32-filterable`, and `multi-draw-indirect` where the adapter supports them.

**Verification:**
- `benchmarks/webgpu/frames.ts` & `animometer.ts` (`perf stat` slope vs `frames.c` / `animometer.c`): target `< +1.5%` per bind-group draw, `< +2.5%` per dynamic-offset draw, `< +0.1%` bundle.
- `just webgpu` (including IDL coverage, `lost`, `errors`, `lifetimes`, `video_frame` external texture, and `--rc-check`).

---

## Phase 2 — Game-Grade Windowing, Input & Frame Pacing

**Goal:** Give native games browser-compatible, rock-solid frame pacing and ultra-low-latency input without losing `ferrits:window`'s explicit native control.

- **`requestAnimationFrame` / `cancelAnimationFrame` on `Window` (and global helper)**: Vsync-aligned callback scheduling integrated directly with the event loop and Dawn presentation turn so 60/120/144/240 Hz loops never miss vblank or double-present.
- **Standard Web Input Events (`KeyboardEvent`, `PointerEvent`, `WheelEvent`, `FocusEvent`)**: Layer standard DOM event dispatch (`window.addEventListener("keydown" | "pointermove" | ...)` alongside `window.events()`) in `lib/@ferrits/window/` with zero per-frame garbage (reusable event structs or escape-elided locals).
- **Raw Mouse Motion & High-Rate Input Coalescing**: Expose `getCoalescedEvents()` / raw unaccelerated relative deltas under `pointerLock` for crisp FPS camera control, plus file drag-and-drop (`DropEvent` with file paths).
- **Gamepad Completeness & Haptics**: Verify `GamepadHapticActuator.playEffect("dual-rumble", ...)` and trigger rumble via SDL3, hotplug `gamepadconnected`/`gamepaddisconnected` events, and deadzone-free raw axis reads.
- **Seamless Live Resize**: Ensure window resize reconfigures the Dawn swapchain and Skia Graphite surface atomically in one turn without black flashes or stale texture handles.

**Verification:**
- Native window + gamepad + pointer-lock + resize fixtures under `--rc-check` and `leaks`.
- Frame-pacing benchmark: zero dropped frames over 600 frames at monitor refresh rate, `< 0.5 ms` CPU frame overhead.

---

## Phase 3 — 2D Vector Rendering, Text & Retiring Legacy OpenGL (`raylib`)

**Goal:** Make Canvas 2D + Skia Graphite the undisputed fast 2D/vector/HUD renderer (already 18% faster than Raylib!) and remove duplicate OpenGL renderer debt once parity is complete.

- **Single-Submit WebGPU + Skia HUD Compositing**: Allow a `CanvasRenderingContext2D` / Skia Graphite recorder to render vector UI, text, and HUD overlays directly onto the active WebGPU swapchain texture in the **same `GPUQueue` submit** (eliminating the extra `40K` second Dawn submit measured in `benchmarks/canvas/README.md`).
- **Expanded Batching in `runtime/canvas.c`**: Extend the sprite/rect vertex batcher to handle transformed/rotated/alpha-blended sprite atlases (`drawImage` with source rects + rotation/scale + tint) so a 10,000-sprite 2D game renders in a single draw call!
- **Rich Vector & Text Completeness**:
  - Verify full `Path2D` SVG path parsing, `CanvasFilter` (`blur`, `drop-shadow`, `color-matrix`), `roundRect`, conic gradients, and `OffscreenCanvas` in workers.
  - Multi-line / fallback / emoji font shaping via Skia `SkShaper` + `SkParagraph` cache, plus WebP & AVIF decoding in `ImageDecoder`.
- **Cleanly Retire or Isolate Legacy Raylib/OpenGL** *(only after all examples & benchmarks beat it, per [docs/plans/graphics-foundation.md](file:///home/sashoush/Workspace/ferrits/docs/plans/graphics-foundation.md))*: Keep `ferrits:raylib` strictly opt-in and never linked by WebGPU/Canvas apps, and migrate remaining showcase demos onto WebGPU + Canvas 2D + Web Audio.

**Verification:**
- New 10,000-sprite atlas benchmark (`benchmarks/canvas/sprites.ts`) + `benchmarks/canvas/overhead.ts` (`< 7.5M` instr/frame) + `just canvas` (`--rc-check`).

---

## Phase 4 — Media Capture, Streaming & Codecs Completion

**Goal:** Close every remaining gap listed in [docs/design/media.md](file:///home/sashoush/Workspace/ferrits/docs/design/media.md#L579-L588) and [docs/design/audio.md](file:///home/sashoush/Workspace/ferrits/docs/design/audio.md#L434-L442) so apps can capture mic/camera, stream live video/audio, and record gameplay natively.

- **`MediaStream` & `MediaStreamTrack` + `navigator.mediaDevices.getUserMedia`**:
  - Thin Tier-1 capture backends: **Linux PipeWire / V4L2 + SDL3 Audio Capture** (and macOS AVFoundation / Windows MediaFoundation hooks).
  - Pure TypeScript `MediaStream`, `MediaStreamTrack`, `MediaDeviceInfo`, and `MediaDevices` (`enumerateDevices`, `getUserMedia`) under `lib/@ferrits/media/`.
  - Zero-copy `VideoFrame` emission from camera tracks (`MediaStreamTrackProcessor` / `VideoFrame` feed straight into WebGPU or `VideoEncoder`).
- **`MediaRecorder`**: Encode `MediaStream` (camera, mic, or `canvas.captureStream()` for built-in gameplay recording!) into WebM/MP4 via our existing WebCodecs encoders (`VP9`/`AV1`/`H.264` + `Opus`).
- **Remaining 4 Web Audio Media Nodes**: `MediaStreamAudioSourceNode`, `MediaStreamAudioDestinationNode`, `MediaElementAudioSourceNode`, and `MediaStreamTrackAudioSourceNode` — bringing Web Audio IDL coverage to **100%**.
- **Codec Polish**: HEVC hardware decode (VA-API on Linux, VideoToolbox on macOS) + macOS VideoToolbox H.264 decode + HDR tone mapping on `VideoFrame` RGB conversion.

**Verification:**
- `just audio` and `just media` IDL coverage checks expanded to own the new declarations, tested against Chrome where applicable and under `--rc-check` + `leaks`.

---

## Phase 5 — Web Hardware & Peripheral APIs (Strict 3-Tier Architecture)

**Goal:** Implement the complete Web Hardware surface behind `navigator` for custom game controllers, flight sticks, MIDI synths, LED/haptic devices, robotics, and embedded tools — keeping every OS layer a tiny Tier-1 C shim (`< 400` LOC each, dynamically loaded or zero-dep so unused programs pay **0 bytes**) and all protocol/promise/stream logic in TypeScript under `lib/`.

Ordered from cleanest OS layer to heaviest:

1. **WebSerial (`navigator.serial`)** — *Zero external dependencies*
   - Tier 1: Tiny POSIX `termios` + `open`/`ioctl`/`poll` (Linux `/dev/ttyUSB*`, `/dev/ttyACM*`, macOS `/dev/cu.*`) integrated into `runtime/poll.c`.
   - Tier 2 (`lib/@ferrits/serial/`): `Serial`, `SerialPort` exposing standard `ReadableStream<Uint8Array>` & `WritableStream<Uint8Array>`, `open({ baudRate, dataBits, stopBits, parity, flowControl })`, `getSignals`/`setSignals`.
2. **WebMIDI (`navigator.requestMIDIAccess`)** — *Direct audio/music-game integration*
   - Tier 1: Thin ALSA Sequencer (`libasound` dlopen) on Linux / CoreMIDI on macOS.
   - Tier 2 (`lib/@ferrits/midi/`): `MIDIAccess`, `MIDIInput`, `MIDIOutput`, `MIDIMessageEvent` with high-resolution `performance.now()` timestamps ready to drive `AudioWorklet` synthesizers with sub-millisecond jitter.
3. **WebHID (`navigator.hid`)** — *Pro game controllers (DualSense adaptive triggers, gyro/accel, Switch Pro, HOTAS, sim racing wheels)*
   - Tier 1: Thin Linux `hidraw` + `udev`/sysfs enumeration (or `hidapi` dlopen) + macOS IOKit HID.
   - Tier 2 (`lib/@ferrits/hid/`): `HID`, `HIDDevice` (`open`, `close`, `sendReport`, `sendFeatureReport`, `receiveFeatureReport`, `inputreport` events with `DataView`).
4. **WebUSB (`navigator.usb`)**
   - Tier 1: Thin `libusb-1.0` dlopen shim (async transfer completion bridged onto the `ferrits` event loop).
   - Tier 2 (`lib/@ferrits/usb/`): `USB`, `USBDevice`, `USBConfiguration`, `USBInterface`, `USBAlternateInterface`, `USBEndpoint`, bulk/interrupt/isochronous/control transfers.
5. **Web Bluetooth (`navigator.bluetooth`)**
   - Tier 1: Thin BlueZ D-Bus GATT client on Linux / CoreBluetooth on macOS.
   - Tier 2 (`lib/@ferrits/bluetooth/`): `Bluetooth`, `BluetoothDevice`, `BluetoothRemoteGATTServer`, `BluetoothRemoteGATTService`, `BluetoothRemoteGATTCharacteristic` (`readValue`, `writeValue`, `startNotifications`).

> [!IMPORTANT]
> Every hardware backend uses dynamic loading (`dlopen` / OS syscalls) and modular runtime components (`Component::Hardware` or separate lazy libs) so a CLI or server binary **never** links `libusb`, `libasound`, or D-Bus and keeps its **44 KB** minimal binary floor intact.

---

## Phase 6 — Serious Game Showcase, Cross-Platform SDK & Regression Gates

**Goal:** Prove the entire stack works together at rock-solid 120+ FPS with zero leaks, and make Dawn/Skia/SDL3 builds reproducible across Linux, macOS, and Windows.

- **Flagship Dogfooding Showcase (`examples/games/`):** Build a real interactive 3D/2D game exercising **every subsystem simultaneously**:
  - WebGPU instanced PBR 3D scene + shadow map + post-processing bloom
  - Skia Graphite 2D vector HUD + crisp shaped text rendered in the same GPU submit
  - Spatial 3D HRTF Web Audio sound effects + live `AudioWorklet` procedural synth
  - SDL3 Window + `requestAnimationFrame` + pointer-lock FPS controls + Gamepad rumble
  - Decoded `VideoFrame` animated texture / `MediaRecorder` gameplay capture toggle
- **Performance & Memory Gates**:
  - Zero per-frame heap growth under `tests/leaks/` (`--stats` flat across 200 vs 600 frames) and `--rc-check`.
  - CPU frame budget verified `< 2 ms` at 1080p/4K on desktop GPU.
- **Reproducible Graphics SDK Packaging**:
  - Pin Dawn + Skia + SDL3 prebuilt/source build recipes (including our Dawn Vulkan swapchain semaphore/fence pool patch) for Linux x64/arm64, macOS arm64 (Metal), and Windows x64 (D3D12/Vulkan), and document `ferrits.toml` asset/library bundling for shipping standalone game binaries.

---

## Open Decisions Before Starting Phase 1

1. **Branch & execution order**: Should we start immediately on a new branch `work/graphics-media-games` with **Phase 1 (WebGPU draw-call/dynamic-offset optimization + `GPUDevice.lost`/`uncapturederror` + `VideoFrame` → WebGPU external texture)** and **Phase 2 (`requestAnimationFrame` + standard input events + live resize)**?
2. **Hardware APIs priority**: Within Phase 5, do you want **WebSerial + WebMIDI + WebHID** first (highest value for games/controllers/synths/embedded, minimal OS friction) before **WebUSB + Web Bluetooth**, or is there a specific hardware device/API you want first?
3. **Dawn/Skia on this machine**: Let's confirm whether `FERRITS_DAWN_LIBRARY` and `FERRITS_SKIA_LIBRARY` are already built locally on this machine so we can run live GPU benchmarks and pixel tests directly during Phase 1–3.

---

## Implementation Status (`work/graphics-media-games`)

- [x] **Compiler soundness fix (`c500ab61`)**: Propagated `NATIVE_CLASSES` `thread_local!` behind an `Arc` into all parallel MIR/ownership/LLVM emit worker threads (`emit.rs`, `emit_ir.rs`, `mir.rs`, `own/count.rs`, `own/storage.rs`), eliminating refcount corruption on `EventTarget` subclasses under `--rc-check`, with conformance test `tests/conformance/native_subclass_parallel_emit.ts`.
- [x] **Phase 1 — WebGPU Hot Paths & Interop (`d73bd57f`)**: Zero-copy 4-byte-aligned `Uint32Array` dynamic offsets, direct render/compute `setBindGroup`, allocation-free `setImmediates`, swapchain `presentMode` (`fifo`/`fifo-relaxed`/`mailbox`/`immediate`), `VideoFrame` -> `copyExternalImageToTexture`, and browser WebGPU `dom.c` Core linking fix.
- [x] **Phase 2 — Game-Grade Windowing & Input (`d73bd57f`, `8798bd8a`)**: `Window.requestAnimationFrame`/`cancelAnimationFrame`, `addEventListener`/`removeEventListener`, `devicePixelRatio`, `setMinSize`/`setMaxSize`, `setMouseGrab`/`mouseGrabbed`, `requestPointerLock`/`exitPointerLock`, and synchronous `drainEvents(coalescePointerMove)` with gate coverage in `tests/window/raf_listeners.ts`.
- [x] **Phase 3 — Canvas 2D / Skia Graphite (`8798bd8a`)**: Device-space transformed + per-vertex colored `SpriteBatch` in `runtime/skia.cc` + `runtime/canvas.c` (no batch flushes on transforms, solid `fillStyle`, `globalAlpha`, or clip-free `save`/`restore`), plus `CanvasSurface.beginTexture()` / `createOverlay()` and `presentMode` options on `getContext()`.
- [x] **Phase 4 — Media Capture, Recording & 100% Web Audio IDL (`780954c4`)**: 7 thin SDL3 mic/camera capture primitives in `runtime/audio_device.c` (0 new C units), pure-TS `@ferrits/media` (`MediaStream`, `MediaStreamTrack`, `MediaDevices` / `navigator.mediaDevices`, streaming EBML/WebM muxer, `MediaRecorder` over WebCodecs `AudioEncoder`/`VideoEncoder`), and all 4 remaining Web Audio media nodes (`MediaStreamAudioSourceNode`, `MediaStreamTrackAudioSourceNode`, `MediaStreamAudioDestinationNode`, `MediaElementAudioSourceNode`) bringing `AudioContext` + all media nodes into the pinned `webaudio.idl` check (`tests/window/media_capture.ts`).
- [x] **Phase 5 — Web Hardware APIs (`dbd13139`)**: Thin lazy-loaded Tier-1 OS shim `runtime/hardware.c` (keeping `RUNTIME_UNITS` at `128 <= MAX_RUNTIME_C_UNITS` by folding 11-LOC `buf.c` into `sys.c`) + pure-TS `@ferrits/hardware` (`WebSerial` over POSIX `termios` + PTY loopback, `WebMIDI` over `dlopen("libasound.so.2")`, `WebHID` over Linux `hidraw` + binary report descriptor parser, `WebUSB` over `dlopen("libusb-1.0.so.0")`, `Web Bluetooth` over `dlopen("libdbus-1.so.3")` BlueZ GATT) wired onto `navigator`, verified under `--rc-check` in `tests/window/hardware.ts`.
- [x] **Phase 6 — Flagship Game Showcase & Gates (`8addb089`)**: Added `examples/webgpu/neon_arena.ts` combining WebGPU 3D instancing (`mailbox`), zero-copy Skia Graphite HUD (`createOverlay().beginTexture`), `requestAnimationFrame` + `drainEvents`, Gamepad haptics, spatial HRTF Web Audio, and optional `MediaRecorder` WebM audio capture; verified `examples/hello.ts` stays at `44,376 bytes (44 KB)`.
- [x] **Hardening, Zero-Stub Completion & C++/Chrome-Beating Optimization Pass**:
  - **Canvas 2D / Skia Graphite (`runtime/skia.cc`, `runtime/canvas.c`)**:
    - GPU-batched anti-aliased filled circles via lazily cached 256×256 mipmapped white circle mask + cached shader in `SpriteBatch` (`FastPath::Circle` + `fillCircle`, preserving `kSrc`/`copy` and `r > 124 px` analytic fallback).
    - Cached 2D affine CTM (`ctm[6]`, `ctmIdentity`, `ctmAxisAligned`) and hot paint flags on `TsSkiaSurface`, eliminating `getTotalMatrix()`, `getLocalToDevice()`, `SkMatrix::computeTypeMask()`, and `lround()` on hot sprite/rect/circle draws.
    - Zero-allocation text shaping cache (`shapeKeyScratch` reuse + 1-entry inline MRU + cached `SkFontMetrics` + skip `getMetrics()` on default `alphabetic` baseline) and `TextBatch` coalescing consecutive same-font/paint `fillText` calls into one `SkTextBlob` draw call.
    - **2,900 Canvas 2D draw calls/frame collapse into 4 GPU draw calls total.**
  - **WebGPU (`runtime/webgpu.c`, `runtime/webgpu_render.inc`, `runtime/webgpu_shader.inc`)**:
    - 1-offset render-pass fast path in `ts_gpu_set_bind_group_numbers`.
    - 1 KB stack-buffered `GpuRenderArena` eliminating per-pass heap allocation/free in `beginRenderPass`, `executeBundles`, and pipeline creation.
    - Live GPU pixel-readback fixture `tests/webgpu/video_present_overlay.ts` + `presentMode` runtime validation in `tests/webgpu/surface.ts`.
  - **Windowing (`lib/@ferrits/window/index.ts`)**: `{ once, signal }` listener options + `coalesceWindowEvents()` helper (`tests/window/raf_listeners.ts`).
  - **Media & Audio (`runtime/video_color.c`, `runtime/video_color_stages.h`, `lib/@ferrits/audio/index.ts`, `lib/@ferrits/media/recorder.ts`)**: Linear-light HDR PQ & HLG → SDR max-RGB Reinhard tone mapping, `TrackPullNode`/`MediaStreamAudioDestinationNode` lifecycle cleanup on track end / context close, `MediaRecorder` 44.1 kHz → 48 kHz Opus resampling and pause/resume timestamp continuity (`tests/window/media_capture.ts`).
  - **Web Hardware Zero-Stub Completion (`runtime/hardware.c`, `lib/@ferrits/hardware/*`)**: Linux `TS_TCGETS2`/`TS_TCSETS2`/`TS_BOTHER` arbitrary baud rates + W3C `SerialPort.close()` lock checks, pre-open HID sysfs descriptor + `Push`/`Pop` global stack, ALSA Sequencer (`snd_seq_*`) alongside RawMIDI + W3C `validateMIDISend`, WebUSB `libusb_set_auto_detach_kernel_driver` + full `USBConfiguration`/`USBInterface`/`USBAlternateInterface`/`USBEndpoint` tree + bulk/interrupt dispatch, and BlueZ D-Bus discovery (`StartDiscovery`/`StopDiscovery`), GATT notifications (`StartNotify`/`StopNotify` + `PropertiesChanged` poll), `WriteValue` `{ type }` options, and `BluetoothRemoteGATTDescriptor` (`tests/window/hardware.ts`).

### Measured Live RTX 5090 (Blackwell, Vulkan) Results

| Benchmark | Before Optimization | Google Chrome Stable | **`ferrits` Compiled TS (`--release`)** | Speedup |
|---|---|---|---|---|
| **Canvas 2D `overhead.ts` (`all`, 100 frames incl. startup, `perf stat -r 3`)** | 973.9M cyc / 1,915.2M insns | — | **381.0M cyc / 746.7M insns** (**1.41M cyc / 2.56M insns steady-state per 2,900-draw frame**) | **2.56× fewer cycles (-60.9%)** |
| **Canvas 2D 2,900-draw frame (wall ms/frame, 200 frames)** | — | `2.336 ms` (record only) | **`0.327 ms`** (record) / **`0.472 ms`** (record + Skia Graphite + Vulkan submit) | **7.14× faster** (record) / **4.95× faster** (full GPU submit vs Chrome record-only) |
| **WebGPU Animometer `bindgroups` (20k tris, `onSubmittedWorkDone` e2e)** | — | `6.07 ms` | **`3.15 ms`** (<3.6% over raw C++ Dawn) | **1.93× faster vs Chrome** |
| **WebGPU Animometer `dynamic` (20k tris, e2e)** | — | `6.36 ms` | **`3.62 ms`** | **1.76× faster vs Chrome** |
| **WebGPU Animometer `bundles` (20k tris, e2e)** | — | `0.99 ms` | **`0.71 ms`** | **1.39× faster vs Chrome** |
| **Minimal CLI Binary (`examples/hello.ts --release`)** | 44 KB | — | **44,376 bytes (44 KB)** | **0 B bloat** |

Ledger updated (`just ledger`): **6,063 built / 9,136 members** (`docs/ledger.md`, `site/src/data/ledger.json`, `docs/roadmap.md`).

- [x] **Full Graphics, Web & TypeScript Stack Completion**:
  - **Compiler Core — Full TypedArray Union Indexing & Generic Object Web Streams**:
    - Enabled indexing reads, assignments (`=`), compound assignments (`+=`, `-=`, `*=`, bitwise, `**`), and `++`/`--` on TypedArray unions (such as `Uint8ClampedArray | Float16Array` for `ImageData.data`) across `ty.rs`, `infer/expr.rs`, `build/member.rs`, `build/assign.rs`, and `build/expr.rs` (`tests/conformance/typed_array_union_index.ts`).
    - Generalized `ReadableStream<T>`, `WritableStream<T>`, and `TransformStream<I, O>` in `infer/call.rs` + `runtime/stream.c` to carry any non-optional counted pointer chunk type (classes, shapes, builtins like `VideoFrame`/`AudioData`, and unions/sums like `VideoFrame | AudioData`), verified against Node and under `--rc-check` (`tests/conformance/stream_object_chunks.ts`).
  - **Wide-Gamut (`display-p3`) & HDR (`float16` / `rgba-float16`) Canvas 2D + `ImageData`**:
    - Extended `runtime/skia.cc`, `runtime/canvas.c`, and `lib/@ferrits/canvas/index.ts` with `colorSpace: "display-p3"`, `colorType: "float16"`, and `ImageData` (`Uint8ClampedArray | Float16Array`, `pixelFormat: "rgba-unorm8" | "rgba-float16"`), verified live on RTX 5090 under `--rc-check` (`tests/canvas/hdr_p3.ts`).
  - **Native `GPUDevice.importExternalTexture` + 100% WebGPU & WebCodecs IDL Coverage**:
    - Implemented native `GPUDevice.importExternalTexture` and `GPUBindGroupLayout` / `GPUBindGroup` `externalTexture` (`texture_external` in WGSL) over Dawn's `wgpuDeviceCreateExternalTexture`, removing the last `ELSEWHERE` exception in `crates/gate/src/groups/webgpu/mod.rs` (**100% of all 694 pinned `webgpu.idl` members on their exact standard interfaces**).
    - Unlocked HDR `OffscreenCanvas.getContext("webgpu")` (`rgba16float`, `display-p3`, `toneMapping: { mode: "extended" }`) and Display P3 Skia texture wrapping (`tests/canvas/external_texture.ts`).
    - Added all 6 `ImageDecoder` declarations to `WEBCODECS_OWNED` in `crates/gate/src/groups/media.rs` (**100% of all pinned WebCodecs IDL declarations**).
  - **W3C Insertable Streams, Canvas Capture, Standard DOM Input Events & Worker Graphics**:
    - Added pure-TS `MediaStreamTrackProcessor`, `MediaStreamTrackGenerator`, `CanvasCaptureMediaStreamTrack`, and `captureCanvasStream` (`lib/@ferrits/media/streams.ts`, exposed globally via `lib/global/media/index.ts`).
    - Added pure-TS standard W3C DOM input events (`UIEvent`, `KeyboardEvent`, `MouseEvent`, `PointerEvent`, `WheelEvent`, `FocusEvent`, `GamepadEvent`, `toDOMEvent`) in `lib/@ferrits/window/events.ts`.
    - Verified live RTX 5090 worker-thread WebGPU compute (`tests/webgpu/worker.ts`) and worker-thread `OffscreenCanvas` 2D rendering (`tests/canvas/worker.ts`) under `--rc-check`.
