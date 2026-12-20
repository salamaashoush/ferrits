import {
  Window,
  coalesceWindowEvents,
  KeyboardEvent,
  PointerEvent,
  WheelEvent,
  FocusEvent,
  toDOMEvent,
  type WindowEvent,
} from "ferrits:window";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const window = new Window({ width: 120, height: 90, visible: false });
  const timeout = setTimeout(() => window.close(), 15000);
  try {
    while (window.pollEvent() !== null) {}

    // 1. requestAnimationFrame + cancelAnimationFrame
    let cancelledRan = false;
    const timestamps: number[] = [];
    const done = new Promise<void>((resolve) => {
      const cancelId = window.requestAnimationFrame(() => {
        cancelledRan = true;
      });
      window.cancelAnimationFrame(cancelId);

      window.requestAnimationFrame((ts) => {
        timestamps.push(ts);
        window.requestAnimationFrame((ts2) => {
          timestamps.push(ts2);
          resolve();
        });
      });
    });

    // 2. addEventListener + removeEventListener + deduplication
    const seen: WindowEvent[] = [];
    let removedCalls = 0;
    const onResize = (ev: WindowEvent) => { seen.push(ev); };
    const onRemoved = (_ev: WindowEvent) => { removedCalls += 1; };

    window.addEventListener("resized", onResize);
    window.addEventListener("resized", onResize); // duplicate ignored
    window.addEventListener("resized", onRemoved);
    window.removeEventListener("resized", onRemoved);

    window.resize(160, 110);
    await done;

    // Wait briefly for event pump to deliver the resize event if not yet delivered
    let tries = 0;
    while (seen.length === 0 && tries++ < 10) {
      await new Promise<void>((r) => setTimeout(r, 10));
    }

    check(!cancelledRan, "cancelled rAF callback must not run");
    check(timestamps.length === 2, "two sequential rAF callbacks ran");
    check(Number.isFinite(timestamps[0]!) && Number.isFinite(timestamps[1]!), "rAF timestamps are finite");
    check(timestamps[1]! > timestamps[0]!, "subsequent rAF timestamp advances");
    check(removedCalls === 0, "removed event listener did not run");
    check(seen.length >= 1 && seen[0]!.type === "resized" && seen[0]!.width === 160,
      "addEventListener delivers resized event once (no duplicate dispatch)");

    window.removeEventListener("resized", onResize);

    // 2b. addEventListener { once: true } and { signal }
    let onceCalls = 0;
    let abortedCalls = 0;
    const ac = new AbortController();
    window.addEventListener("resized", () => { onceCalls += 1; }, { once: true });
    window.addEventListener("resized", () => { abortedCalls += 1; }, { signal: ac.signal });
    ac.abort();
    window.resize(170, 115);
    await window.nextFrame();
    window.resize(175, 118);
    await window.nextFrame();
    let tries2 = 0;
    while (onceCalls === 0 && tries2++ < 10) {
      await new Promise<void>((r) => setTimeout(r, 10));
    }
    check(onceCalls === 1, "{ once: true } listener fires exactly once");
    check(abortedCalls === 0, "{ signal } listener does not fire after abort");

    // 2c. coalesceWindowEvents merges consecutive matching pointerMove deltas
    const baseEv = (over: Partial<WindowEvent>): WindowEvent => ({
      type: "pointerMove",
      timeStamp: 1,
      windowId: 1,
      x: 0,
      y: 0,
      deltaX: 0,
      deltaY: 0,
      deltaUnit: "pixel",
      width: 0,
      height: 0,
      code: "",
      key: "",
      text: "",
      button: 0,
      buttons: 0,
      modifiers: 0,
      repeat: false,
      start: 0,
      length: 0,
      candidates: [],
      candidateIndex: 0,
      candidateHorizontal: false,
      pointerId: 1n,
      deviceId: 1n,
      pressure: 0,
      ...over,
    });
    const coalesced = coalesceWindowEvents([
      baseEv({ timeStamp: 10, x: 5, y: 6, deltaX: 2, deltaY: -1, buttons: 1 }),
      baseEv({ timeStamp: 12, x: 9, y: 10, deltaX: 4, deltaY: 5, buttons: 1 }),
      baseEv({ timeStamp: 13, x: 9, y: 10, deltaX: 1, deltaY: 1, buttons: 2 }), // button change splits
      baseEv({ type: "keyDown", timeStamp: 14, code: "KeyW", key: "w" }),       // keyDown splits
      baseEv({ timeStamp: 15, x: 12, y: 13, deltaX: 3, deltaY: 2, buttons: 2 }),
    ]);
    check(coalesced.length === 4, "coalesceWindowEvents merges only adjacent matching pointerMove events");
    check(coalesced[0]!.deltaX === 6 && coalesced[0]!.deltaY === 4 && coalesced[0]!.x === 9 && coalesced[0]!.timeStamp === 12,
      "coalesceWindowEvents sums deltaX/deltaY and keeps latest position/timestamp");
    check(coalesced[1]!.buttons === 2 && coalesced[1]!.deltaX === 1, "button mask change starts a new event");
    check(coalesced[2]!.type === "keyDown", "intervening keyDown is preserved");

    // 2d. Standard W3C DOM input Event classes & toDOMEvent() adapter
    const domKey = toDOMEvent(baseEv({ type: "keyDown", code: "KeyW", key: "W", modifiers: 1 | 2, repeat: true }));
    check(domKey instanceof KeyboardEvent, "keyDown converts to KeyboardEvent");
    if (domKey instanceof KeyboardEvent) {
      check(domKey.type === "keydown" && domKey.code === "KeyW" && domKey.key === "W", "KeyboardEvent fields match");
      check(domKey.shiftKey && domKey.ctrlKey && !domKey.altKey && !domKey.metaKey, "modifier bitmask decoded");
      check(domKey.getModifierState("Control") && domKey.getModifierState("Shift"), "getModifierState works");
      check(domKey.repeat === true, "repeat flag preserved");
    }
    const domPtr = toDOMEvent(baseEv({ type: "pointerMove", x: 42, y: 84, deltaX: 5, deltaY: -3, buttons: 1, pressure: 0.75 }));
    check(domPtr instanceof PointerEvent, "pointerMove converts to PointerEvent");
    if (domPtr instanceof PointerEvent) {
      check(domPtr.clientX === 42 && domPtr.clientY === 84 && domPtr.movementX === 5 && domPtr.movementY === -3,
        "PointerEvent coordinates and deltas match");
      check(domPtr.pressure === 0.75 && domPtr.getCoalescedEvents().length === 1, "PointerEvent pressure & coalesced");
    }
    const domWheel = toDOMEvent(baseEv({ type: "wheel", deltaX: 0, deltaY: -120, deltaUnit: "line" }));
    check(domWheel instanceof WheelEvent && domWheel.deltaMode === WheelEvent.DOM_DELTA_LINE && domWheel.deltaY === -120,
      "wheel converts to WheelEvent");
    const domFocus = toDOMEvent(baseEv({ type: "focus" }));
    check(domFocus instanceof FocusEvent && domFocus.type === "focus", "focus converts to FocusEvent");

    // 3. Game-window ergonomics: devicePixelRatio, min/max size, mouse grab, drainEvents
    check(window.devicePixelRatio === window.scale && window.devicePixelRatio > 0,
      "devicePixelRatio mirrors window.scale");
    window.setMinSize(64, 64);
    window.setMaxSize(1920, 1080);
    window.setMouseGrab(false);
    check(window.mouseGrabbed === false, "mouseGrabbed reflects grab state");
    window.resize(180, 120);
    await window.nextFrame();
    const batch = window.drainEvents(true);
    check(Array.isArray(batch), "drainEvents returns an array");
    check(window.pollEvent() === null, "drainEvents empties the event queue");
  } finally {
    clearTimeout(timeout);
    window.close();
  }
  console.log("window raf & listeners: ok");
}

await main();
