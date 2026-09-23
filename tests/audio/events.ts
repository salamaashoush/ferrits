// What a program sees besides samples: ended, statechange and complete in the
// page's order, every exception the standard names by the name it names, and
// an offline suspend that edits the graph and resumes.

function attempt(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "ok");
  } catch (e) {
    console.log(label, e instanceof DOMException ? e.name : e instanceof RangeError ? "RangeError" : e instanceof TypeError ? "TypeError" : "other");
  }
}

async function main(): Promise<void> {
  const ctx = new OfflineAudioContext(2, 4096, 16000);
  const log: string[] = [];
  ctx.onstatechange = () => log.push("state " + ctx.state);
  ctx.oncomplete = (e) => log.push("complete " + e.renderedBuffer.length);
  const a = new OscillatorNode(ctx);
  a.onended = () => log.push("a ended");
  a.connect(ctx.destination);
  a.start(0.01);
  a.stop(0.05);
  const b = new ConstantSourceNode(ctx);
  b.addEventListener("ended", () => log.push("b ended"));
  b.start(0);
  b.stop(0.02);
  const buf = ctx.createBuffer(1, 100, 16000);
  const early = buf.getChannelData(0);
  early[3] = 0.5;
  const src = new AudioBufferSourceNode(ctx, { buffer: buf });
  src.onended = () => log.push("src ended");
  src.connect(ctx.destination);
  src.start(0.1);
  console.log("detached after start", early.length, buf.getChannelData(0)[3]);
  buf.getChannelData(0)[3] = 0.25;
  console.log("copy on write", buf.getChannelData(0)[3]);

  attempt("start twice", () => a.start());
  attempt("stop before start", () => new OscillatorNode(ctx).stop());
  attempt("negative start", () => new OscillatorNode(ctx).start(-1));
  attempt("custom type", () => { a.type = "custom"; });
  attempt("buffer twice", () => { src.buffer = ctx.createBuffer(1, 10, 16000); });
  attempt("channel 0", () => { new GainNode(ctx).channelCount = 0; });
  attempt("channel 33", () => { new GainNode(ctx, { channelCount: 33 }); });
  attempt("destination count", () => { ctx.destination.channelCount = 1; });
  attempt("buffer channel", () => ctx.createBuffer(1, 10, 16000).getChannelData(1));
  attempt("buffer rate", () => ctx.createBuffer(1, 10, 100));
  attempt("buffer zero", () => ctx.createBuffer(0, 10, 16000));
  attempt("exp to zero", () => new GainNode(ctx).gain.exponentialRampToValueAtTime(0, 1));
  attempt("curve short", () => new GainNode(ctx).gain.setValueCurveAtTime([1], 0, 1));
  attempt("curve overlap", () => {
    const g = new GainNode(ctx).gain;
    g.setValueCurveAtTime([1, 2], 0.1, 1);
    g.setValueAtTime(1, 0.5);
  });
  attempt("nan value", () => new GainNode(ctx).gain.setValueAtTime(NaN, 0));
  attempt("negative time", () => new GainNode(ctx).gain.setValueAtTime(1, -1));
  attempt("k-rate fixed", () => { new AudioBufferSourceNode(ctx).playbackRate.automationRate = "a-rate"; });
  attempt("connect out range", () => { a.connect(ctx.destination, 1); });
  attempt("disconnect missing", () => { new GainNode(ctx).disconnect(ctx.destination); });
  attempt("periodic mismatch", () => ctx.createPeriodicWave([0, 1], [0]));
  attempt("wave short", () => ctx.createPeriodicWave([0], [0]));
  attempt("suspend past end", () => { void ctx.suspend(10).catch((e: DOMException) => log.push("suspend rejected " + e.name)); });

  const suspended = ctx.suspend(0.128).then(() => {
    log.push("suspended at " + ctx.currentTime.toFixed(4) + " " + ctx.state);
    const late = new ConstantSourceNode(ctx, { offset: 0.25 });
    late.connect(ctx.destination);
    late.start(0.15);
    late.stop(0.16);
    void ctx.resume();
  });
  const rendering = ctx.startRendering();
  void ctx.startRendering().catch((e: DOMException) => { log.push("second start " + e.name); return null; });
  const done = await rendering;
  await suspended;
  await new Promise((r) => setTimeout(r, 10));
  for (const line of log) console.log(line);
  const data = done.getChannelData(0);
  console.log("samples", data[165]!.toFixed(6), data[400]!.toFixed(6), data[1605]!.toFixed(6), data[2405]!.toFixed(6));
  console.log("state", ctx.state, "time", ctx.currentTime.toFixed(4));
  console.log("events: ok");
}

const ctx0 = new OfflineAudioContext(1, 128, 8000);
void ctx0.startRendering().then(() => main());
