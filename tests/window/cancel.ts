import { Window, type WindowEvent } from "ferrits:window";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function rejected(promise: Promise<WindowEvent | null>, reason: Error): Promise<void> {
  let caught = false;
  try { await promise; }
  catch (error) { caught = error === reason; }
  check(caught, "cancellation must preserve the signal's reason");
}

const window = new Window({ width: 100, height: 80, visible: false, highDpi: false });
const timeout = setTimeout(() => window.close(), 5000);
try {
  while (window.pollEvent() !== null) {}
  const reason = new Error("Salama cancelled the read");
  const before = AbortSignal.abort(reason);
  await rejected(window.nextEvent(before), reason);
  window.pollEvent();

  for (const order of [[1, 0, 2], [2, 1, 0], [0, 2, 1]]) {
    const controllers = [new AbortController(), new AbortController(), new AbortController()];
    const reads = controllers.map(controller => window.nextEvent(controller.signal));
    for (const index of order) {
      controllers[index]!.abort(reason);
      await rejected(reads[index]!, reason);
    }
    window.pollEvent();
  }

  const head = new AbortController();
  const tail = new AbortController();
  const cancelledHead = window.nextEvent(head.signal);
  const survivor = window.nextEvent();
  const cancelledTail = window.nextEvent(tail.signal);
  head.abort(reason);
  tail.abort(reason);
  await rejected(cancelledHead, reason);
  await rejected(cancelledTail, reason);
  window.resize(121, 91);
  const event = await survivor;
  check(event !== null && event.type === "resized" && event.width === 121, "cancelled reads must not consume input");
  while (window.pollEvent() !== null) {}

  const shared = new AbortController();
  const order: number[] = [];
  const pending: Promise<void>[] = [];
  for (let i = 0; i < 64; i++) {
    const index = i;
    pending.push(rejected(window.nextEvent(shared.signal), reason).then(() => { order.push(index); }));
  }
  shared.abort(reason);
  await Promise.all(pending);
  check(order.length === 64, "every shared-signal read rejected");
  for (let i = 0; i < order.length; i++) check(order[i] === i, "abort preserves reader registration order");

  const iterController = new AbortController();
  const iterator = window.events(iterController.signal);
  const step = iterator.next();
  iterController.abort(reason);
  let stopped = false;
  try { await step; } catch (error) { stopped = error === reason; }
  check(stopped, "event iterator cancellation");

  const closed = new AbortController();
  const closing = window.nextEvent(closed.signal);
  window.close();
  closed.abort(reason);
  check(await closing === null, "close wins before later abort");
  check(await window.nextEvent() === null, "closed read ends normally");
  await rejected(window.nextEvent(before), reason);
} finally {
  clearTimeout(timeout);
  window.close();
}
console.log("window cancellation: ok");
