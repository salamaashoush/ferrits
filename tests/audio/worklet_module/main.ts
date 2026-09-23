// A worklet module is a file the compiler compiled as an entry point of its
// own, run on the context's rendering thread. Adding it resolves once its top
// level has run, adding it again runs nothing, and a module whose top level
// throws rejects. The graph renders on that thread from then on, and what it
// renders is what it would have rendered without one.
// oracle: none

async function render(worklet: boolean): Promise<Float32Array> {
  const ctx = new OfflineAudioContext({ numberOfChannels: 2, length: 30000, sampleRate: 44100 });
  const osc = new OscillatorNode(ctx, { frequency: 440, type: "sawtooth" });
  const filter = new BiquadFilterNode(ctx, { frequency: 1200, Q: 3 });
  const gain = new GainNode(ctx);
  gain.gain.setValueAtTime(0, 0);
  gain.gain.linearRampToValueAtTime(1, 0.3);
  osc.connect(filter).connect(gain).connect(ctx.destination);
  osc.start();
  if (worklet) {
    await ctx.audioWorklet.addModule(new URL("./processor.ts", import.meta.url));
    await ctx.audioWorklet.addModule(new URL("./processor.ts", import.meta.url));
    let why = "";
    try {
      await ctx.audioWorklet.addModule(new URL("./throws.ts", import.meta.url));
    } catch (e) {
      why = (e as DOMException).name;
    }
    console.log("a module that throws rejects with", why);
  }
  ctx.suspend(0.2).then(() => ctx.resume());
  const b = await ctx.startRendering();
  const out = new Float32Array(b.length * 2);
  out.set(b.getChannelData(0), 0);
  out.set(b.getChannelData(1), b.length);
  return out;
}

const plain = await render(false);
const hosted = await render(true);
let same = plain.length === hosted.length;
for (let i = 0; i < plain.length && same; i++) if (plain[i] !== hosted[i]) same = false;
console.log("rendered on the worklet's thread, bit for bit the same:", same);
console.log(same ? "worklet_module: ok" : "worklet_module: differs");
