# Shared graphics foundation

Status: active. The native SDL ownership layer and raylib integration are
implemented and tested. Native TypeScript controls and event streams are implemented.
Browser controls and event streams now share the owner with raylib. Remaining
windowing capabilities, native SDK packaging, Dawn and Skia remain incomplete.
[Windowing design](../design/windowing.md) records the backend choice and current
ownership boundary. Numeric optimization is
paused at the [2026-09-20 checkpoint](../checkpoints/numeric-2026-09-20/README.md),
with remaining strict performance failures recorded there. It is not a
prerequisite to keep optimizing before starting this work.

Build one reusable windowing layer, then browser-compatible WebGPU backed by
Dawn on desktop, then browser-compatible Canvas 2D backed by Skia. These are
the graphics foundation for the Saladin TypeScript rewrite, not game-specific
helpers. Binding native entry points alone does not establish browser parity.

## The objective is the browser's primitives, and raylib is on the way out

Decided 2026-09-21, in that order and not before it: `ferrits:gfx` stays
supported and unchanged until Canvas 2D is complete enough to be measured
against it. Nothing about raylib changes on the strength of a plan. What a program draws with here is what a page draws
with: Canvas 2D, WebGPU, Web Audio, and the window and input events
`ferrits:window` already owns. `ferrits:gfx` is raylib 6.1, rlgl and raygui
bound whole, 946 members over nine files, and it carries a second GPU stack:
raylib keeps its own OpenGL renderer where everything else here is Dawn.
Two rasterisers, two font stacks and two GPU APIs in one runtime is the
duplication this removes.

What replaces each half, by where its members are today:

| today | members | replaced by |
| --- | --- | --- |
| `shapes.rs`, `text.rs` | 156 | Canvas 2D over Skia Graphite |
| `textures.rs` | 133 | Canvas 2D images, and WebGPU textures |
| `models.rs`, `gl.rs` | 274 | WebGPU, with glTF as a library over it |
| `core.rs` | 232 | `ferrits:window`, which already owns the window |
| `audio.rs` | 90 | Web Audio over the SDL3 device |
| `gui.rs` | 61 | a widget library over Canvas 2D |

Two of those have no browser primitive behind them and are libraries rather
than surfaces: loading a glTF model, and raygui's controls. A page has
neither, and neither is a reason to keep an OpenGL renderer.

**Nothing is removed before its replacement is measured against it.** The
order is Canvas 2D to completeness first, because it is what `shapes`,
`text` and half of `textures` become. Then a graphics surface of this
project's own over it, then Web Audio, then the examples move. Only then do
`ferrits:gfx` and rlgl go, and with them the only OpenGL in the runtime.
Until that last step every raylib member keeps working.

Current evidence: `target/window-native.erEWqn/ready.json` records 452 passes
and one browser skip across ABI, runtime, workspace unit, graphics and browser
checks. After adding raylib's explicit renderer lease,
`target/window-native.erEWqn/final-native.json` records all 14 native checks
passing with compiler `a01481432e`. Native Wayland pixel and X11 interaction
goldens passed. Standalone ownership tests run both normally and with ASan/UBSan;
offscreen tests cover raylib coexistence, retained gamepad references and
multi-codepoint UTF-8 commits. None of these results proves the public window
API, Dawn or Skia complete.

Typed API and scheduler verification is under `target/window-api.zjlEvF/`.
The broad `ready.json` run covered 3,331 checks: 3,286 passed, 42 skipped,
and three failed. Two failures are the separately handled HTTP chunking
differences. The third identified 32-bit C declarations for two byte-sized
record booleans; these are corrected. The final `final-native.json` run with
compiler `9b2f0cb31c` passed all 15 ABI/runtime/workspace-unit/graphics checks.
The broader run also passed all 439 browser checks apart from its one recorded
skip, including the structural representation regression. Native window tests
exercise the public API and SDL-produced records under ordinary, RC, strict-f64
and sanitizer builds; callback-driven closure has dedicated FFI regressions.

Browser owner verification is under `target/window-browser.r1vXEi/` with
compiler `86ab16aca5`. All 42 host lifecycle tests passed. The new real-browser
close/reopen fixture failed against the preceding compiler because closed
renderers still received input; it passes with owner teardown. The final
`ready.json` gate recorded 453 passes, one skip and one timeout across browser,
ABI, workspace unit and runtime checks. The timeout was `sort_and_math.ts`:
its 30-second diagnostic reported zero HTTP requests and zero output posts,
and the gate terminated it at 90 seconds. A single isolated uncached check
passed in 3.3 seconds (`sort-startup.json`). Its cause is not established;
the isolated pass does not replace the failed broad-run result. Browser passes
include 24 target refusals and 23 cases explicitly not compared, not 439 executed
conformance programs. Clippy passed; an optional repository-wide rustfmt check
reported existing formatting differences, which were not rewritten.

The checked browser exception boundary is verified by
`target/browser-exceptions.ToezQy/ready.json`, compiler `54ff1c63fa`: 2,254 passed,
42 skipped and the same two separately handled HTTP chunking failures across
2,298 conformance, RC, browser, ABI, unit, runtime, sanitizer and leak checks.
Browser results were 442 passes and one skip; the earlier startup timeout did
not recur, but no launcher fix is claimed. All 53 host tests
passed. The compiled exception fixture also passed release with RC checking and
O0 with strict-f64 and RC checking. Clippy passed, and regeneration left every
generated DOM file identical.

The typed browser Window backend is verified by
`target/window-browser-api.NsdGKW/ready.json`, compiler `27f7453d62`: 462 passed
and one skipped across 463 browser, ABI, workspace unit, runtime, graphics and
ledger checks. All five native window suites passed. The browser controls fixture
also passed O0 with strict-f64 and RC checking; compiled tests cover raylib
coexistence and JSPI delivery during nested imports. All 71 host tests passed,
including DPI, composition, pointer chords, caret-frame lifetime and file drops.
Clippy passed. The ledger now has 8,566 rows, 4,763 built.

Cancelable window reads are verified by
`target/window-cancel.HZCLZL/ready.json`, compiler `cf3102cae3`: 2,803 passed,
42 skipped and three failures across 2,848 checks. All 450 browser checks,
512 sanitizer checks, 81 leak checks, 13 C runtime tests and the workspace
tests passed, including all seven native window suites. The failures remain
visible: the two separately handled Node 26.9 HTTP chunking differences and
`tests/modules/worker/main.ts --strict-f64`, whose two worker-startup log lines
raced. Native workers write through the shared console descriptor from their
pthread; the fixture does not synchronize those startup writes. No assertion
was changed and the gate was not rerun to hide the failure.

Window cancellation preserves FIFO input, exact rejection reasons and
close-before-abort settlement on both targets. Its coverage exposed and fixed
general pending async-generator lifetime/reentry, structural Promise conversion,
void-array storage and abort-watcher removal bugs. Focused O0/strict-f64/RC runs
passed on desktop and browser; the new compiler fixtures also passed native
O0/strict-f64/RC. Clippy and all 71 host tests passed.

The native `@ferrits/window` API now has checked public IDs, controls, queued/FIFO
promise reads, UTF-16 composition offsets, exact BigInt input IDs and renderer
leases across reentrant native calls. Its scheduler source uses the existing
runtime loop, including poll/check/timer fairness. The next work is capability
reporting, public frame scheduling, monitor/cursor and pen
support and high-level renderer attachment. Native SDK packaging
and verification on the remaining desktop targets are still required before
windowing is complete.
Input parity still includes canonical wheel direction, native logical-key naming,
decorated/transformed embedding geometry and real-IME coverage. Existing desktop
wheel normalization and browser DOM deltas have different direction conventions;
do not treat the current platform-native signs as portable content-scroll deltas.

Window uses a single-consumer event stream, not a partial DOM EventTarget facade.
Source checks found native EventTarget target/currentTarget, callback isolation,
once/reentrancy, options and subclass/typed-payload gaps. Node and DOM also differ
on listeners added during dispatch. Fix the common event implementation and
reuse the browser DOM listener bridge when the standard graphics surfaces need
EventTarget, without inventing a second callback registry or false target identity.
The general external-source hook now exists in `runtime/async.c`; it constrains
poll deadlines and services descriptors, immediates and timers between source
callbacks. Native SDL uses the explicitly configurable window polling interval.
The browser host now separates canvas ownership from renderer selection and
registers raylib input through the existing DOM listener registry. Closing a
renderer removes its listeners and only its runtime-created canvas. The typed
Window binding uses this owner and the existing DOM value/promise bridge without
adding another handle registry or event loop. Fullscreen and pointer-lock requests
now return promises so browser permission failures remain observable.

The generated DOM imports now use a shared checked exception boundary. Each C
caller owns its error slot, and raises a named runtime error after the import
returns. The generator marks wrappers as throwing. Promise rejections share the
same length-delimited packet, with the built-in class tag separate from
the display name. Callback registration rolls back without losing the original
error. The compiled `dom_exceptions.ts` and `dom_catch.ts` fixtures cover catches,
finally blocks, callback failures, nested calls and coroutine rejection. Reuse
this boundary when connecting Window and WebGPU instead of adding graphics-only
error conversion.
DOMException construction, legacy code lookup and native operation/abort
identity now use the Error layout machinery. Typed GPU error scopes also exist.
These paths do not establish full DOMException or WebGPU error coverage.

The typed input fixture exposed a general representation bug: interface reads
were inferred as integers before structural fields were finalized as doubles.
Structural representations now become uniform before the inference fixpoint.
`tests/conformance/structural_number_repr.ts` covers fractions, signed zero,
exceptional values, aliases, generics and captured writes without any window API.

## Decided 2026-09-22: raylib goes, and `ferrits:gfx` is ours

`ferrits:gfx` stops being a binding. raylib, rlgl and raygui are removed with
their generator, their eight `raw` tables, their C wrappers and the OpenGL
renderer under them, and nothing keeps their names alive: no compatibility
module, no `ferrits:gfx/raylib`. What replaces them is a high-level API of this
project's own for games and graphics programming. It stands only on the
standard surfaces below it.

- The platform is `ferrits:window` for windows, input and frames, with the
  standard Gamepad API over SDL3's gamepads, which a game needs and the
  window layer does not deliver yet.
- 2D is Canvas 2D over Skia Graphite. The overhead frame now costs what
  raylib's does: 10.35M instructions against 10.32M, in
  `benchmarks/canvas/README.md`.
- 3D is WebGPU over Dawn, on the device the 2D canvases share, so a scene
  and its HUD are one frame with no copy.
- Sound is the Web Audio API. It does not exist here yet and is built as a
  standard surface, its pinned IDL checked the way WebGPU's and Canvas 2D's
  are, over an SDL3 device.
- Geometry and maths are the Geometry Interfaces and `@ferrits/math`.

The high-level API is where the ergonomics live, and it is measured against
the surfaces under it: a layer that costs more than the calls it makes is a
regression, as the shaped raylib layer was held to its table.

What it holds, and what each part stands on:

| part | stands on | replaces |
| --- | --- | --- |
| window, frame loop, input, gamepads | `ferrits:window`, Gamepad API | `core.rs` |
| 2D drawing, sprites, text, render targets | Canvas 2D, `OffscreenCanvas` | `shapes.rs`, `text.rs`, half of `textures.rs` |
| images: generation, processing, export | `ImageData`, raster canvases | the rest of `textures.rs` |
| 3D: meshes, materials, lights, shadows, cameras, instancing | WebGPU | `models.rs`, `gl.rs` |
| models: glTF 2.0 with skins and animations | WebGPU, `createImageBitmap` | raylib's model loaders |
| sound: effects, streamed music, spatial audio | Web Audio | `audio.rs` |
| immediate-mode widgets | Canvas 2D, text input from `ferrits:window` | `gui.rs` |

Order, each with its gate before the next depends on it:

1. 2D over Canvas 2D, faster than raylib on every kind of 2D work, then the
   frame, input state and window of `ferrits:gfx` over `ferrits:window`,
   checked by the pixel goldens `golden.ts` holds raylib to, ported, and by
   the overhead frame through the new API.
2. The Gamepad API, and user classes extending `Event` and `EventTarget`,
   which the Gamepad API's event and every Web Audio node need.
3. 3D over WebGPU: the renderer, its materials and lights, glTF, skinning.
   Pixel goldens read back from offscreen targets, so they run with no
   display.
4. Web Audio, to its pinned IDL, then sound over it.
5. The widgets.
6. The examples, benchmarks and goldens move; the browser target runs the
   same programs over a page's own WebGPU, Canvas 2D and Web Audio.
7. raylib, rlgl, raygui, `genshim.py` and every `ts_gfx_` helper are
   deleted, and `just ready` passes without them.

**Decided 2026-09-23: the new API is built at its own name.** A window
leases either raylib's OpenGL or a WebGPU surface, never both, so the two
cannot share a program and the raylib layer cannot be replaced a file at a
time. The binding moves to `ferrits:raylib` for the migration:
`lib/@ferrits/raylib/`, its tables `ferrits:raylib/raw/*` generated by the
same `genshim.py`, `examples/raylib/`, `benchmarks/raylib/`, `just raylib`
and [design/raylib.md](../design/raylib.md). `ferrits:gfx` is the new API from
its first line, step 6 ports the examples from one to the other, and step 7
deletes `ferrits:raylib` whole. The runtime's `ts_gfx_` helpers keep their
names until then, since step 7 deletes them too.

**Switching has to be earned, measured.** Said 2026-09-22: raylib is not
removed until the new API is better and faster, and a replacement that is
only as good does not justify the switch. Step 7 therefore waits on two
gates, and both are measured rather than argued:

- *Faster*, per kind of work and not only in total: sprites, shapes,
  rectangles, text, the empty frame, 3D meshes and instanced draws, and
  sound's cost a second of audio. Each is a benchmark pair, the same work
  through raylib and through the new API, compared on instructions retired
  and on frame time, CPU and GPU, on this machine; the new side has to come
  out ahead on each, and a kind where it does not is work to do rather than
  a number to explain.
- *Better*: every capability raylib gives a program has a counterpart, and
  the new API adds what raylib's design cannot: one device shared by 2D, 3D
  and compute, WebGPU's pipelines and compute shaders, Canvas 2D's text
  shaping and compositing, Web Audio's graph, and the same program running
  in a page.

The first reading, `benchmarks/canvas/README.md`: the whole overhead frame
is at parity, 10.35M instructions against raylib's 10.32M, and circles are
ahead, 6.06M against 7.03M; sprites (2.41M to 2.96M against 1.60M),
rectangles (0.70M against 0.32M), text (2.08M against 1.76M) and the empty
frame (0.34M against 0.08M) are not yet.

## Constraints

- One owner for windows, input, the event loop, native surfaces and teardown.
  Existing raylib graphics must use that owner instead of keeping an independent
  window system. No duplicate math library: use `@ferrits/math` directly.
- Native windowing belongs to the platform layer; WebGPU and Canvas 2D consume
  its surfaces. A renderer must not terminate another renderer's platform or
  overwrite its input callbacks.
- Use actual browser WebGPU and Canvas APIs for the browser target. The shared
  TypeScript surface must preserve the standard's observable behavior across
  targets, including Web IDL conversions, errors, promises and lifetimes.
- No backward-compatibility modules or re-export shims are required. Migrate
  consumers to the canonical surfaces when those surfaces exist.
- Platform and device limitations must be explicit. Optional WebGPU features
  are advertised only when implemented and supported; missing mandatory API
  behavior cannot be hidden behind a feature flag and called complete.
- Saladin simulation remains deterministic fixed-point code. Rendering and
  platform events do not bypass its command and tick boundaries.

## Windowing comes first

Choose the backend after reviewing its primary source and target coverage.
SDL3 is selected after comparing GLFW and winit. Continue verifying multi-window lifetime,
Wayland/X11, Windows, macOS, high-DPI coordinates, IME/text input, clipboard,
cursor and pointer modes, drag/drop, focus, resize, display changes and
headless/offscreen execution. A backend that cannot support the required
surface without a second owner is not a successful reuse.

Initial constraints, established before the SDL integration:

- `runtime/vendor/raylib/rcore.c` owns a global `CORE` and unconditionally
  initializes the OpenGL renderer. `runtime/gfx.c` and
  `lib/@ferrits/raylib/window.ts` assume one window.
- `platforms/rcore_desktop_glfw.c` owns the GLFW window, callbacks, current GL
  context, presentation and global GLFW termination. A no-API window cannot
  use that path unchanged. Native handles differ by platform; the X11 accessor
  returns a pointer to the stored XID, not the display/window pair Dawn needs.
- This vendor slice contains X11 and Cocoa, not a complete Wayland/Windows
  backend. That is a dependency/build gap, not an API design to preserve.
- `runtime/browser/ferrits.js` initializes a WebGL2 canvas and owns input
  listeners. `runtime/async.c` already supplies frame scheduling. Extend these
  ownership boundaries instead of adding a second event loop.

Test window creation/destruction, multiple windows, resize/DPI/focus and input
ordering, close while GPU work is pending, headless surfaces and browser canvas
ownership before committing to the public window API. Record the backend
decision and native handle lifetime in the design document.

Deno source was inspected at
`abd22074e47c6a5cd14e9e4e84743f084aa5a575` (2026-09-17). Its raw desktop
backend selects Laufey's winit implementation (`cli/tools/desktop.rs`), while
WebGPU uses wgpu-core/types 29.0.1, not Dawn. `runtime/ops/desktop.rs` caches
one native surface per window; `cli/rt_desktop/lib.rs` translates AppKit,
Win32, Xlib and Wayland handles. `ext/canvas/byow.rs` owns context selection,
resize and explicit presentation, but supports WebGPU/bitmaprenderer rather
than full Canvas 2D. This is a useful ownership reference, not a reason to
copy Deno's backend or assume its native surface meets the requested scope.
Review event-channel overflow and close/surface lifetime behavior independently
before borrowing its design. The
[desktop WebGPU guide](https://docs.deno.com/runtime/desktop/webgpu/)
documents its public flow.

## WebGPU through Dawn

The [versioned coverage ledger](../design/webgpu.md) records the pinned standard
and source coverage. Native `tests/webgpu/buffers.ts`, `compute.ts` and
`lifetimes.ts` pass with RC checking on real Dawn hardware. They exercise buffer
transfers, a storage-buffer compute pipeline and mapping lifetimes. Browser
execution remains pending. Shader diagnostics, explicit layouts, rendering,
presentation, device loss/events, SDK distribution and CTS coverage remain
incomplete; this is not full binding or standards parity.

Use the [WebGPU specification](https://gpuweb.github.io/gpuweb/) as the API
contract and Dawn's current source and headers as the native implementation
contract. Inspect Dawn's existing GLFW integration before writing a bridge.
Pin native dependencies and record supported platform/backend combinations.

Declare the full standard surface, then implement it without placeholder
successes: adapter/device acquisition, features/limits, buffers and mapping,
textures/views/samplers, bind groups/layouts, shaders and compilation messages,
pipeline creation, command encoders and passes, render bundles, queries,
queue submission/copies, canvas configuration/presentation, external textures,
device loss, error scopes and uncaptured errors. Include all standard
descriptor defaults, validation timing and typed-array offsets/lengths.

The bridge must integrate Dawn callbacks with the existing promise/event loop,
retain resources for queued work, handle cancellation and device loss, and
release objects exactly once. Browser image/video sources need the platform
objects and security semantics they depend on; accepting a native handle is
not an implementation of those browser APIs. Identify these dependencies in
the coverage ledger instead of omitting the affected methods.

Completion requires a versioned API ledger plus the
[WebGPU CTS](https://gpuweb.github.io/cts/) against native and browser targets,
with exact pass/fail/unsupported counts and device feature lists. Exercise
software and hardware adapters, validation failures and device loss, not just
a triangle. Binding completeness, compile success and a demo are separate
milestones from conformance.

## Canvas 2D through Skia

Start after the WebGPU completion criteria are met. Read Skia's native drawing,
text and GPU integration sources, including its Dawn backend. Share the
platform surfaces and GPU ownership established above where the APIs allow;
do not open another native window or add another input loop.

Implement the browser Canvas 2D contract: context attributes and state stack,
transforms, paths/Path2D, fills/strokes/clipping and hit tests, gradients and
patterns, images and image data, text/font resolution/shaping/metrics,
compositing/blending, shadows/filters, color spaces and alpha behavior,
smoothing, reset/resize/context loss, pixel readback and export. Include
OffscreenCanvas and the browser source/object dependencies needed by the
standard surface. Skia's canvas API and CanvasKit are useful implementation
references, not evidence of complete HTML Canvas behavior.

Use relevant WPT coverage and browser differential tests. Exact semantic
tests cover state/errors/lifetimes; pixel tests account explicitly for allowed
rasterization and font differences without hiding incorrect operations.
Publish unresolved differences instead of calling a subset full Canvas 2D.

## Saladin adoption

After the foundation meets its gates, migrate the TypeScript renderer and
tools onto the canonical APIs. Preserve mechanics and simulation checksums;
keep rendering capability improvements separate from simulation changes.
Native and browser smoke tests, resource/RC checks and realistic frame-time
measurements accompany migration. None of this plan commits or rewrites the
currently untracked Saladin foundation.
