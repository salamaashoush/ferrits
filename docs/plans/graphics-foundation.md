# Shared graphics foundation

Status: requested next objective, not implemented. Numeric optimization is
paused at the [2026-09-20 checkpoint](../checkpoints/numeric-2026-09-20/README.md),
with remaining strict performance failures recorded there. It is not a
prerequisite to keep optimizing before starting this work.

Build one reusable windowing layer, then browser-compatible WebGPU backed by
Dawn on desktop, then browser-compatible Canvas 2D backed by Skia. These are
the graphics foundation for the Saladin TypeScript rewrite, not game-specific
helpers. Binding native entry points alone does not establish browser parity.

## Constraints

- One owner for windows, input, the event loop, native surfaces and teardown.
  Existing raylib graphics must use that owner instead of keeping an independent
  window system. No duplicate math library: use `@tsllvm/math` directly.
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
GLFW is a reuse candidate because raylib already includes it; it is not a
requirement. Compare it with winit and SDL3 against multi-window lifetime,
Wayland/X11, Windows, macOS, high-DPI coordinates, IME/text input, clipboard,
cursor and pointer modes, drag/drop, focus, resize, display changes and
headless/offscreen execution. A backend that cannot support the required
surface without a second owner is not a successful reuse.

Current local constraints, established from the vendored raylib sources:

- `runtime/vendor/raylib/rcore.c` owns a global `CORE` and unconditionally
  initializes the OpenGL renderer. `runtime/gfx.c` and
  `lib/@tsllvm/gfx/window.ts` assume one window.
- `platforms/rcore_desktop_glfw.c` owns the GLFW window, callbacks, current GL
  context, presentation and global GLFW termination. A no-API window cannot
  use that path unchanged. Native handles differ by platform; the X11 accessor
  returns a pointer to the stored XID, not the display/window pair Dawn needs.
- This vendor slice contains X11 and Cocoa, not a complete Wayland/Windows
  backend. That is a dependency/build gap, not an API design to preserve.
- `runtime/browser/tsllvm.js` initializes a WebGL2 canvas and owns input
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
