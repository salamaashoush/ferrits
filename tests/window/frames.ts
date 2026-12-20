import { Window, type WindowFrame } from "ferrits:window";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function rejected(promise: Promise<WindowFrame | null>, reason: Error): Promise<void> {
  let caught = false;
  try { await promise; } catch (error) { caught = error === reason; }
  check(caught, "frame cancellation preserves the signal reason");
}

const window = new Window({ width: 100, height: 80, visible: false });
const peer = new Window({ width: 90, height: 70, visible: false });
const timeout = setTimeout(() => { window.close(); peer.close(); }, 30000);
try {
  while (window.pollEvent() !== null) {}
  const first = window.nextFrame();
  const second = window.nextFrame();
  let synchronous = true;
  const deferred = first.then(() => check(!synchronous, "frame delivery is asynchronous"));
  synchronous = false;
  const input = window.nextEvent();
  window.resize(121, 91);
  const event = await input;
  check(event !== null && event.type === "resized" && event.width === 121, "frame waits do not consume input");
  const firstFrame = await first;
  const secondFrame = await second;
  await deferred;
  check(firstFrame !== null && secondFrame !== null, "frame batch completes");
  if (firstFrame !== null && secondFrame !== null) {
    check(Number.isFinite(firstFrame.timeStamp), "frame timestamp is finite");
    check(firstFrame.timeStamp === secondFrame.timeStamp, "one window batch shares its timestamp");
    check(firstFrame.source === "deadline" || firstFrame.source === "animationFrame", "frame pacing source is explicit");
    const next = await window.nextFrame();
    check(next !== null && next.timeStamp > firstFrame.timeStamp, "requests after delivery use a later frame");
  }

  const reason = new Error("Salama cancelled the frame");
  const aborted = AbortSignal.abort(reason);
  await rejected(window.nextFrame(aborted), reason);
  const head = new AbortController();
  const tail = new AbortController();
  const cancelledHead = window.nextFrame(head.signal);
  const survivor = window.nextFrame();
  const cancelledTail = window.nextFrame(tail.signal);
  head.abort(reason);
  tail.abort(reason);
  await rejected(cancelledHead, reason);
  await rejected(cancelledTail, reason);
  check(await survivor !== null, "cancelling peer readers preserves a surviving frame wait");

  const shared = new AbortController();
  const cancelled: Promise<void>[] = [];
  for (let i = 0; i < 32; i++) cancelled.push(rejected(window.nextFrame(shared.signal), reason));
  shared.abort(reason);
  await Promise.all(cancelled);
  check(await window.nextFrame() !== null, "all-cancelled batch can be replaced");

  const iteration = new AbortController();
  const step = window.frames(iteration.signal).next();
  iteration.abort(reason);
  let caught = false;
  try { await step; } catch (error) { caught = error === reason; }
  check(caught, "frame iterator cancellation");

  const closing = window.nextFrame();
  const peerFrame = peer.nextFrame();
  window.close();
  check(await closing === null, "close settles pending frame reads");
  check(await window.nextFrame() === null, "closed frame stream ends");
  await rejected(window.nextFrame(aborted), reason);
  check(await peerFrame !== null, "closing one owner preserves the peer frame");

  const beforeAbort = new AbortController();
  const completed = peer.nextFrame(beforeAbort.signal);
  const value = await completed;
  beforeAbort.abort(reason);
  check(value !== null && await completed === value, "delivery wins before later cancellation");
  let frames = 0;
  for await (const frame of peer.frames()) {
    check(Number.isFinite(frame.timeStamp), "iterator delivers a timestamp");
    if (++frames === 2) peer.close();
  }
  check(frames === 2, "close ends the frame iterator");
} finally {
  clearTimeout(timeout);
  window.close();
  peer.close();
}
console.log("window frames: ok");
