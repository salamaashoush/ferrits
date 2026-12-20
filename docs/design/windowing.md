# Shared window ownership

The native platform layer uses SDL3. `runtime/window_sdl.c` owns native windows,
event routing and renderer leases. Raylib's SDL adapter creates its window
through this layer and consumes only that window's events. GLFW is no longer
compiled into the runtime. `@ferrits/window` now provides native controls and a
typed event stream over that owner. The browser binding shares canvas ownership
with raylib, independently of context selection. Remaining windowing capabilities
are not implemented yet; this is not completion
of the [graphics objective](../plans/graphics-foundation.md).

## Backend choice

SDL3 provides per-window text composition, candidate and commit events, caret
placement, native Wayland/X11 support, and Cocoa/Win32 native handles. Its C
interface fits the existing runtime and raylib has an SDL adapter. Current GLFW
source exposes committed character callbacks but no public preedit/composition
surface. Winit has those capabilities but needs a Rust runtime bridge; Deno's
Laufey backend is a useful ownership reference, not a dependency here.

Sources inspected:

- SDL `release-3.4.16`, `fa2c02bb6e21974a89ea9824bc53c9932abe5f9c`.
- GLFW `92dcf4ce74f2e2554a98fea09be7c705c17daa5a`.
- Winit `a98b2b217c901f8776a2bdb4ebc35ea7611998ce`.
- Raylib `2f768eb67052ca7aaa5849282342a1685bf35b20`.
- Dawn `2f4b7a3c5ca386efcef670bd96ebc320be18a392`.

SDL's public headers are vendored unchanged with their license. Native graphics
currently require SDL3 3.4.16 or newer on the linker/runtime library path.
Programs that reach no graphics do not link SDL3. Reproducible SDK packaging and
native cross-target builds remain required; they are not replaced by the host
library assumption. The browser continues using its existing WebGL host and
does not compile or link SDL.

## Lifetime and events

The platform takes its own reference to SDL's video subsystem, and to its
gamepad subsystem only where a window asked for gamepads. Starting that one
enumerates every device udev knows about: 173 million instructions on this
machine against the 28 million a window costs without it, paid by every
program that opens a window whether or not it reads a gamepad. `gamepads: true`
is what asks, and the events it delivers arrive only then. Closing
the last managed window releases that reference, never global `SDL_Quit`, so
another SDL consumer is not shut down. Operations run on the SDL main thread.
The initial platform call must be made on the application's main thread.

A window's owner calls close once. Closing hides it, stops event delivery and
clears its queue. Each renderer acquires a lease before keeping native handles and releases
it after destroying its surface/context. A closed window with live leases stays
physically alive until the last lease is released. Native SDK calls hold leases
across synchronous callbacks too, and destruction/subsystem shutdown waits until
an active SDL pump or nested platform operation returns. Close consumes the owner's
reference; a pointer with no remaining lease cannot be used afterwards. This
internal pointer contract does not leak into the public TypeScript API, which
uses checked, monotonically allocated IDs instead of addresses.

Dawn retains raw native handles, not their owning window. Its unconfigure path
can retain a recycled swapchain, so unconfigure alone cannot release a window
lease. Destroy/release the actual surface first.

Only the owner pumps SDL's global event queue. Events with window IDs route to
that window; application/device events broadcast. Stale window events are not
misclassified as global events. Each window has a growable queue rather than a
fixed-capacity channel that silently drops input. Allocation failure reports an
error instead of claiming successful delivery.

SDL text, composition, candidate, drop and clipboard payloads are temporary.
They are copied while pumping and remain valid until the next poll on that same
window or its close. Polling another window or pumping more SDL events cannot
invalidate them. The core preserves SDL's original event fields and UTF-8
strings. The typed binding converts SDL composition character counts to UTF-16
indices and copies records into independently owned runtime values. Native
pointer/device IDs cross as BigInt rather than lossy doubles.

Raylib still has one global rendering context. Moving its platform ownership
does not make its renderer multi-window. The SDL adapter now drains only its
window's queue, decodes every committed codepoint that fits raylib's own character
queue, and releases its GL context before closing its managed window.

`tests/window/native.c`, driven by `crates/ferrits/tests/window_platform.rs`,
checks routing, queue growth, copied payload lifetime, subsystem ownership,
initialization failure and deferred destruction, including ASan/UBSan runs.
The existing native pixel golden also runs through the shared owner. These
checks do not establish desktop/browser API parity or Dawn/Skia integration.

`runtime/window_api.c` owns typed clients and FIFO promise readers, not another
SDL event pump. Its source is registered with the generic per-loop source API
in `runtime/async.c`. Readiness/deadlines, ref/unref, microtask ordering and
poll/check/timer fairness remain in the existing scheduler. Native SDL polling
uses the explicit per-window interval described in the package README.

Pending reads accept an optional `AbortSignal`. Cancellation removes the reader
from the FIFO and rejects with the original reason, leaving queued input for the
remaining readers. Pre-aborted signals reject before the closed-window null
result; after registration, the first settlement wins. The iterator forwards
its signal without taking ownership of the window. Close detaches and settles
all readers before releasing their signal references. Delivery likewise defers
release until the client traversal ends, because a native signal-view finalizer
can re-enter the window API. `tests/window/cancel.ts` covers native and browser
cancellation; `cancel_finalizer.c` covers close, abort and window replacement
from native cleanup callbacks under RC checks and sanitizers.

`nextFrame` and `frames` use the renderer-neutral one-shot provider in
`runtime/frame.c`. It registers with the existing loop source API, sharing the
same primitive with raylib's `frameGap`; neither starts a second event loop or
pumps synchronously inside a wait request. Frame readers form a batch, not an
input consumer: all pending readers receive the same timestamp. The provider
handle is consumed before its delivery callback, with context release deferred
until the callback returns. Close settles pending readers before releasing
signals whose finalizers can re-enter window ownership.

Native scheduling follows SDL's current display mode, retaining its rational
refresh rate and using 60 Hz only when no rate is reported. Deadlines use the
process performance clock and skip missed intervals without a catch-up burst.
This is not a presentation/vblank guarantee. Browser delivery uses the actual
[animation-frame provider](https://html.spec.whatwg.org/multipage/imagebitmap-and-animations.html#animation-frames)
and its timestamp mapped to that same process clock. DOM callbacks, window
frames, caret tracking and raylib waits share the host frame registry, with
separate ownership metadata so internal frames are never treated as DOM closures.
Cancel-and-replace compares the registration token, not merely its reusable key.

Frame cancellation invalidates logical delivery even when physical cancellation
fails. A direct close can throw the preserved cleanup error after teardown;
abort cleanup instead reports it nonfatally, so one failed platform call cannot
interrupt other abort algorithms or change their rejection reasons.
`tests/window/frames.ts`, `frame_unref.ts` and
`tests/browser/frame_cancel_failure.ts` cover both target implementations and
the injected failure path. `runtime/tests/frame_source_test.c` checks the
provider's lifetime, liveness, fractional deadlines and timer coexistence.

`tests/window/api.ts`, `events.ts` and `reentrant.ts` exercise the actual typed
binding through the compiler, including RC and sanitizer builds. The FFI
fixtures produce real SDL queue events and callbacks; no test-only hooks are
added to the production API. `runtime/tests/loop_source_test.c` separately
checks source lifetime, zero-delay fairness and timer/descriptor coexistence.

## Gamepads

`navigator.getGamepads()` is the Gamepad API over SDL3's gamepads, and
`tests/window/gamepads.ts` is the program the canvas group runs over whatever
pads the machine has. The pinned IDL is `runtime/vendor/w3c/gamepad.idl`,
and the canvas group holds `ferrits:window/gamepad` to every member of it.

The standard's model is a snapshot per question: `getGamepads()` updates what
it answers, and a `Gamepad` is one object for as long as its pad stays
connected. `runtime/window_gamepad.c` therefore reads state when asked
rather than on every SDL event, into a `Float64Array` the library owns, so a
poll is one call per slot and no allocation unless an axis moved. Asking
starts SDL's gamepad subsystem, which is the 173 million instructions above,
so a program that never asks never pays them.

SDL knows the layout of every pad it calls a gamepad, so every pad is
`"standard"`: four axes, seventeen buttons in the standard's order, the
triggers as buttons six and seven with a value and pressed past Chrome's
30/255, and an eighteenth for a touchpad. The `id` is Chrome's spelling,
since that is what a program matching on pad names was written against. There
are four slots, as in Chrome.

`gamepadconnected` and `gamepaddisconnected` fire on `Window`, and a program
here has no global `window` because node has none; the IDL's
`WindowEventHandlers` partial is left out of the coverage for that reason.
A pad's arrival is still observable: it takes the lowest free index in the
next `getGamepads()`, and the window's own event stream carries SDL's device
events when `gamepads: true` asked for them.

## Browser ownership

`Host.openCanvas` owns a canvas without selecting a rendering context.
`canvasContext` selects the context on first successful acquisition; incompatible
later requests return null, as the browser does. Raylib acquires WebGL2 through
this owner. An embedding-provided canvas survives close; only canvases created
by the host are removed. An active canvas cannot belong to two hosts or owners.

Input listeners use the existing DOM registration map, tagged with their owner
and removal options. Closing removes only that owner's listeners, including
listeners on the document and page window. Late file reads cannot deliver drop
events into a closed or replacement renderer. Host shutdown closes all owners
before releasing ordinary DOM callbacks. Referenced owners keep an idle page
callable; an unreferenced owner's internal listeners do not keep it alive.
Pending fullscreen and pointer-lock transitions retain the canvas claim until
they settle. Close exits only this canvas's modes; a late grant is released
before another owner can acquire that canvas. Cleanup-only transition listeners
may outlive module exit, but cannot call Wasm or keep the module alive.
Shared-window mode entry refuses an already occupied document mode rather
than stacking fullscreen canvases. The ordinary DOM API remains unchanged.
Promise-returning transitions use their own completion; void-returning
pointer-lock operations use the document's change/error events. The
[Pointer Lock](https://w3c.github.io/pointerlock/) and
[Fullscreen](https://fullscreen.spec.whatwg.org/) specifications define those
browser transitions and retargeting through shadow roots.

`tests/browser/host.mjs` exercises ownership without Wasm, and
`tests/browser/window_lifecycle.ts` exercises repeated raylib open/close and real
DOM input in a browser.

The typed browser binding uses the same C client IDs, pending-reader FIFO and
loop source as native windows. Browser delivery arms that source in a coalesced
microtask, never from inside an active Wasm import; this keeps JSPI stack restoration
outside nested platform calls. A drained browser source disarms until another
event arrives. Canvas handles use the existing DOM value table, and errors and
clipboard promises use its checked import/promise boundary.

One event import transfers fixed numeric/ID slots plus the existing packed
string-list format; C builds the same record on both targets. Browser pointer
IDs retain their signed values. Resize observation uses device-pixel boxes where
available and a live DPR watch; unchanged backing dimensions are not reassigned.
Text input owns one textarea and uses the existing frame registry to keep its
caret geometry current. Its internal frames do not keep an unreferenced window
alive. Composition commits are drained once, separately from preedit updates.
[Input Events](https://www.w3.org/TR/input-events-2/) and
[Pointer Events](https://www.w3.org/TR/pointerevents/) supply the browser event
contracts; real IME interoperability and advanced input still need broader testing.

`tests/browser/window.ts`, `window_unref.ts`, `window_gfx.ts` and `window_jspi.ts`
exercise compiled controls, event payloads, queued reads, exit, renderer coexistence
and nested-pump delivery. Host tests additionally cover composition sequences,
mouse-button chords, coordinate scaling, DPI changes and owned-resource teardown.
