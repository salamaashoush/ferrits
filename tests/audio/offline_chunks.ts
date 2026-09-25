// Rendering an offline context a piece at a time, which Web Audio 1.1 added
// and no Chrome has yet: every piece is a whole number of quanta, the pieces
// put together are the render done in one call, a context with no length
// renders for as long as it is asked, and `close()` stops it.
// oracle: none

let failed = 0;
function check(name: string, ok: boolean): void {
  console.log(name, ok);
  if (!ok) failed++;
}

async function refusal(p: Promise<unknown>): Promise<string> {
  try {
    await p;
    return "resolved";
  } catch (e) {
    return (e as DOMException).name;
  }
}

// A graph whose every quantum differs from the last: an automated
// oscillator through a filter, so a piece rendered from the wrong frame
// shows.
function graph(ctx: OfflineAudioContext): void {
  const osc = new OscillatorNode(ctx, { type: "sawtooth", frequency: 220 });
  osc.frequency.linearRampToValueAtTime(880, 0.05);
  const filter = new BiquadFilterNode(ctx, { frequency: 1200, Q: 4 });
  const gain = new GainNode(ctx, { gain: 0 });
  gain.gain.setTargetAtTime(0.8, 0.002, 0.01);
  osc.connect(filter).connect(gain).connect(ctx.destination);
  osc.start(0.001);
}

function joined(buffers: AudioBuffer[], channel: number): Float32Array {
  let total = 0;
  for (const b of buffers) total += b.length;
  const out = new Float32Array(total);
  let at = 0;
  for (const b of buffers) {
    out.set(b.getChannelData(channel), at);
    at += b.length;
  }
  return out;
}

function same(a: Float32Array, b: Float32Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

const RATE = 48000;
const LENGTH = 3000;

const whole = new OfflineAudioContext({ numberOfChannels: 2, length: LENGTH, sampleRate: RATE });
graph(whole);
const reference = await whole.startRendering();
check("one call renders the length", reference.length === LENGTH && whole.length === LENGTH);

// A length and pieces of 300 frames: 384, 384, 384, 384, 384, 384, 384,
// and what is left of the length, 312, which is not rounded past it.
const pieces = new OfflineAudioContext({ numberOfChannels: 2, length: LENGTH, sampleRate: RATE });
graph(pieces);
let completes = 0;
pieces.oncomplete = () => completes++;
const got: AudioBuffer[] = [];
while (pieces.state !== "closed") got.push(await pieces.startRendering(300));
check("pieces round up to quanta", got.slice(0, -1).every((b) => b.length === 384));
check("the last piece stops at the length", got[got.length - 1]?.length === LENGTH - 7 * 384);
check("pieces are the whole render", same(joined(got, 0), reference.getChannelData(0)) && same(joined(got, 1), reference.getChannelData(1)));
check("complete fires for each piece", completes === got.length);
check("rendering past the length is refused", await refusal(pieces.startRendering(128)) === "InvalidStateError");

// Calls made together queue, each piece after the one before it.
const queued = new OfflineAudioContext({ numberOfChannels: 2, length: LENGTH, sampleRate: RATE });
graph(queued);
const together = await Promise.all([queued.startRendering(1000), queued.startRendering(1000), queued.startRendering()]);
check("queued pieces are the whole render", same(joined(together, 1), reference.getChannelData(1)));
check("queued lengths", together.map((b) => b.length).join(",") === "1024,1024,952");

// No length: a quantum at a time unless told otherwise, never closed by
// rendering, and no `complete` event.
const open = new OfflineAudioContext({ numberOfChannels: 2, sampleRate: RATE });
check("no length is null", open.length === null);
graph(open);
let openCompletes = 0;
open.addEventListener("complete", () => openCompletes++);
const first = await open.startRendering();
check("a quantum by default", first.length === open.renderQuantumSize);
const rest: AudioBuffer[] = [first];
rest.push(await open.startRendering(1000));
rest.push(await open.startRendering(2000));
check("pieces without a length", rest.map((b) => b.length).join(",") === "128,1024,2048");
check("still running", open.state === "running");
check("same samples as a length", same(joined(rest, 0).subarray(0, LENGTH), reference.getChannelData(0)));
check("no complete without a length", openCompletes === 0);
check("an empty piece is refused", await refusal(open.startRendering(0)) === "NotSupportedError");
check("time follows the pieces", open.currentTime === 3200 / RATE);

// A suspension the program scheduled lands in whichever piece reaches it.
const halted = new OfflineAudioContext({ numberOfChannels: 1, sampleRate: RATE });
graph(halted);
let suspendedAt = -1;
halted.suspend(640 / RATE).then(() => {
  suspendedAt = halted.currentTime * RATE;
  halted.resume();
});
const across = await halted.startRendering(1024);
check("suspended mid-piece", suspendedAt === 640 && across.length === 1024);
check("piece unchanged by the suspension", same(across.getChannelData(0), reference.getChannelData(0).subarray(0, 1024)));

// `close()` stops the render and refuses what was still asked of it.
const closing = new OfflineAudioContext({ numberOfChannels: 1, sampleRate: RATE });
graph(closing);
const done = await closing.startRendering(256);
const pending = closing.startRendering(1 << 20);
const later = closing.suspend(30);
const states: string[] = [];
closing.onstatechange = () => states.push(closing.state);
await closing.close();
check("closed", closing.state === "closed" && done.length === 256);
check("an unrendered piece is refused", await refusal(pending) === "InvalidStateError");
check("an unreached suspension is refused", await refusal(later) === "InvalidStateError");
check("closing twice is refused", await refusal(closing.close()) === "InvalidStateError");
check("rendering after close is refused", await refusal(closing.startRendering()) === "InvalidStateError");
await new Promise((r) => setImmediate(r));
check("statechange to closed", states.join(",") === "closed");

// A context that never rendered closes at once, and one that rendered its
// length is already closed.
const idle = new OfflineAudioContext({ numberOfChannels: 1, length: 128, sampleRate: RATE });
await idle.close();
check("idle closes", idle.state === "closed");
check("finished is closed", await refusal(pieces.close()) === "InvalidStateError");

console.log(failed === 0 ? "offline chunks: ok" : `offline chunks: ${failed} failed`);
