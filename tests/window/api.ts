import { strictEqual, ok } from "node:assert";
import { Window } from "ferrits:window";

function drain(window: Window): void {
  while (window.pollEvent() !== null) {}
}

async function run(): Promise<void> {
  const first = new Window({ width: 80, height: 60, visible: false, title: "salama first", eventIntervalMs: 1 });
  const second = new Window({ width: 50, height: 40, visible: false, title: "salama second" });
  try {
    ok(first.id !== second.id);
    strictEqual(first.closed, false);
    strictEqual(first.visible, false);
    strictEqual(first.width, 80);
    strictEqual(first.height, 60);
    strictEqual(second.width, 50);
    strictEqual(second.height, 40);
    ok(first.pixelWidth > 0 && first.pixelHeight > 0 && first.scale > 0);
    strictEqual(first.title, "salama first");
    first.title = "salama renamed";
    strictEqual(first.title, "salama renamed");
    first.startTextInput(1, 2, 30, 15, 3);
    first.stopTextInput();
    await first.writeClipboard("salama clipboard");
    strictEqual(await second.readClipboard(), "salama clipboard");
    drain(first);
    drain(second);

    let timerFired = false;
    setTimeout(() => { timerFired = true; first.resize(93, 71); }, 2);
    let sawResize = false;
    for await (const event of first.events()) {
      strictEqual(event.windowId, first.id);
      if (event.type === "resized") {
        strictEqual(event.width, 93);
        strictEqual(event.height, 71);
        sawResize = true;
        break;
      }
    }
    strictEqual(sawResize, true);
    strictEqual(timerFired, true);
    strictEqual(first.width, 93);
    strictEqual(second.width, 50);
    strictEqual(second.pollEvent(), null);
    drain(first);
    const a = first.nextEvent();
    const b = first.nextEvent();
    let overtakingRejected = false;
    try { first.pollEvent(); } catch (error) { overtakingRejected = error instanceof Error; }
    strictEqual(overtakingRejected, true);
    setTimeout(() => first.close(), 2);
    strictEqual(await a, null);
    strictEqual(await b, null);
    strictEqual(first.closed, true);
    strictEqual(first.pollEvent(), null);
    strictEqual(await first.nextEvent(), null);
    first.close();
    let closedRejected = false;
    try { console.log(first.width); } catch (error) { closedRejected = error instanceof Error; }
    strictEqual(closedRejected, true);
    strictEqual(second.closed, false);
    second.resize(65, 45);
    strictEqual(second.width, 65);
  } finally {
    first.close();
    second.close();
  }
  for (const value of [0, -1, 1.5, NaN, Infinity]) {
    let rejected = false;
    try { new Window({ width: value, visible: false }); }
    catch (error) { rejected = error instanceof RangeError; }
    strictEqual(rejected, true);
  }
  console.log("typed window API verified");
}

run();
