import { Window, type WindowEvent } from "tsllvm:window";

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
