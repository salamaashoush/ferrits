# @ferrits/window

Desktop and browser window controls with a single-consumer event stream, using
the shared SDL/canvas owner and the runtime's existing event loop. WASI without
a browser is refused by name. This is not a DOM `Window` or `EventTarget`
implementation.

```ts
import { Window } from "ferrits:window";

const window = new Window({ width: 960, height: 640, title: "Salama" });
try {
  for await (const event of window.events()) {
    if (event.type === "closeRequest" || event.type === "quitRequest") {
      window.close();
    }
  }
} finally {
  window.close();
}
```

`pollEvent()` returns one queued event or null without waiting. `nextEvent()`
returns a promise for the next event; concurrent reads consume events in FIFO
order. Polling while reads are pending throws instead of stealing their input.
The iterator uses the same queue, not a second listener registry. Close requests
are notifications, not automatic destruction. `close()` is idempotent and ends
pending reads with null; a closed handle is never reused for another window.

`nextEvent(signal)` and `events(signal)` accept an optional `AbortSignal`.
Aborting rejects a pending read with the signal's reason and removes it from the
FIFO without consuming an event. An already-aborted signal rejects even when the
window is closed. Otherwise, whichever happens first, delivery, abort or close,
settles that read. Aborting an iterator does not close the window.

`nextFrame(signal?)` returns a `WindowFrame` or null on close; `frames(signal?)`
iterates those frames. A frame carries a `timeStamp` in the same milliseconds as
`performance.now()` and a `source` of `"animationFrame"` or `"deadline"`.
Concurrent waits on one window share a frame and timestamp, independently of the
input queue. A cancelled reader does not cancel the remaining readers. Close
settles all pending frame reads with null, and pre-aborted signals still reject.
Frame waits respect `ref()`/`unref()` rather than keeping an unreferenced window
alive on their own.

Browser frames come from the page's animation-frame provider and may pause in a
background tab. Native frames use fractional deadlines at the current display's
refresh rate, falling back to 60 Hz when SDL reports no rate. Missed deadlines
do not accumulate catch-up frames. Deadline pacing is not vblank synchronization
and does not guarantee tear-free presentation. Rendering and buffer presentation
remain the renderer's work.

Cancellation first invalidates delivery, then releases the platform request. If
physical browser cancellation fails while aborting, the failure is reported on
stderr without replacing the signal's reason or interrupting other readers.
An explicit close reports its cleanup error after settling reads and closing.

Windows keep the loop alive by default. `unref()` lets the process exit
when nothing else needs the loop; `ref()` restores that reference. Closing hides
the window immediately. Native resources remain alive while an in-flight native
call or a renderer owns a lease, including across synchronous SDL callbacks.

The constructor supports visibility, resize/decorations, high DPI, focusability,
transparency and always-on-top requests. Width and height must be positive
integers. Controls expose logical/pixel size, scale, position, title and state;
resize, visibility, focus requests, minimize/maximize/restore, fullscreen,
decorations, opacity, relative pointer mode, text-input caret placement and
clipboard access. Unsupported platform operations report SDL's error. A focus
request is not a promise that the operating system will grant focus.

`setFullscreen()` and `setPointerLock()` return promises. Browser permission
failures reject them; native requests resolve when SDL accepts the operation.
Observe the window's state/events for the transition itself. Clipboard access
also returns promises and follows the platform's permission rules.

In a browser, the first window uses the embedding canvas when available;
additional windows create independent canvases. No rendering context is selected
by window creation. Close removes only runtime-created canvases. Native
decoration/transparency constructor settings are presentation hints; a page has
no OS window frame and the renderer controls canvas alpha. Always-on-top creation,
minimize/maximize/restore, changing decorations, native positioning and
always-on-top controls throw `NotSupportedError`. Browser x/y are viewport
coordinates of the canvas. Resize, visibility, opacity, focus and text input act
on the owned canvas. These operations do not manipulate the browser's own window.

Native event polling uses `eventIntervalMs`, default 8 ms, as its idle polling
deadline. The interval is explicit and configurable; sockets, timers and
microtasks continue to run between polls. A busy callback can delay any event
loop, so this is not a real-time latency guarantee or a display/vsync scheduler.
Browser input is event-driven and does not poll at this interval.

The event record currently covers window state, keyboard, text/composition,
IME candidates, mouse, wheel, touch, clipboard notifications and file/text drop.
Fields have meaning for their event kind. Coordinates are logical window pixels;
native wheel deltas have `deltaUnit: "step"`, while pointer/touch movement uses
`"pixel"`. No guessed pixel-to-wheel conversion is applied. Mouse buttons use
zero-based button numbers and the DOM bit order in the button mask.
Browser wheel units remain `pixel`, `line` or `page`. Browser positions and
relative motion map the canvas bounding rectangle into logical coordinates;
arbitrary CSS rotation/perspective and decorated embedding layouts are not
covered by this mapping. Browser pen events carry pressure and pointer IDs;
advanced pen fields and native pen translation remain incomplete.
Wheel direction currently follows each backend: normalized SDL wheel direction
on desktop and DOM scrolling direction in the browser. Canonical cross-backend
wheel direction remains input-parity work.

Physical keyboard `code` strings follow UI Events names, including browser media
extensions. SDL keys without a corresponding named browser code are
`Unidentified`; `key` is SDL's layout-dependent display label, not a promise of
DOM `KeyboardEvent.key` semantics. Committed input is in `text`. Keyboard modifier
bits are Shift 1, Control 2, Alt 4, Meta 8, CapsLock 16 and NumLock 32.
Composition `start` and `length` are UTF-16 offsets suitable for string slicing;
unknown positions remain -1. Candidate strings, selection and orientation are
preserved. Pointer/device identifiers are BigInt so native 64-bit IDs stay exact.
Event timestamps are mapped to the process-relative performance clock.

Browser text input uses one owned textarea, with its caret placement following
the canvas while enabled. Composition updates are separate from committed text;
unknown preedit offsets stay -1 and candidate lists stay empty because the page
does not receive those OS details. The input bridge has synthetic composition
coverage, not a complete real-IME/partial-commit interoperability matrix. It is
a text-input stream, not an editor replacement/deletion protocol. Browser file
drops copy bytes into unique `/drop/<window>/<drop>/<index>/...` paths in the
runtime's virtual filesystem; failures emit `dropError` followed by `dropComplete`.

The implementation still needs capability reporting,
monitor/cursor APIs, complete pen and advanced platform events,
renderer attachment and native SDK packaging. The
graphics plan tracks these requirements before full windowing is considered
complete or the Dawn/Skia APIs are claimed complete.
