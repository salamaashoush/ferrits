import { document } from "ferrits:dom";
import { Window, type WindowFrame, type WindowEvent } from "ferrits:window";

const script = document.createElement("script");
script.textContent = `(() => {
  const request = globalThis.requestAnimationFrame;
  const cancel = globalThis.cancelAnimationFrame;
  const callbacks = new Map();
  globalThis.requestAnimationFrame = callback => {
    const id = request.call(globalThis, callback);
    callbacks.set(id, callback);
    return id;
  };
  globalThis.cancelAnimationFrame = id => {
    globalThis.cancelAnimationFrame = cancel;
    globalThis.requestAnimationFrame = request;
    const callback = callbacks.get(id);
    cancel.call(globalThis, id);
    if (callback) queueMicrotask(() => callback(performance.now()));
    throw new Error("Salama physical frame cancellation failure");
  };
  document.documentElement.setAttribute("data-frame-cancel-fault", "armed");
})();`;
document.head!.appendChild(script);
if (document.documentElement!.getAttribute("data-frame-cancel-fault") !== "armed")
  throw new Error("frame cancellation fault was not installed");

const first = new Window({ width: 80, height: 60, visible: false });
const second = new Window({ width: 80, height: 60, visible: false });
const reason = new Error("Salama cancelled every reader");
const controller = new AbortController();
const one = first.nextFrame(controller.signal);
const two = second.nextFrame(controller.signal);
const input = first.nextEvent(controller.signal);
controller.abort(reason);

async function frameRejected(promise: Promise<WindowFrame | null>): Promise<void> {
  let caught = false;
  try { await promise; } catch (error) { caught = error === reason; }
  if (!caught) throw new Error("frame reader lost its abort reason");
}

async function eventRejected(promise: Promise<WindowEvent | null>): Promise<void> {
  let caught = false;
  try { await promise; } catch (error) { caught = error === reason; }
  if (!caught) throw new Error("event reader was skipped by frame cleanup failure");
}

try {
  await frameRejected(one);
  await frameRejected(two);
  await eventRejected(input);
  if (await first.nextFrame() === null) throw new Error("replacement frame did not arrive");
  console.log("frame cancellation failure: readers settled");
} finally {
  first.close();
  second.close();
}
