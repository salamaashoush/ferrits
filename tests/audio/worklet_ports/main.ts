// A worklet node's port and its processor's, typed by the processor's name:
// what each end's listener declares is what the other end sends, a node
// subclass names its processor through `super`, and a message the processor
// sends while rendering arrives before the render's promise settles.

interface Tune {
  frequency: number;
  label: string;
}

class Tuner extends AudioWorkletNode {
  constructor(context: BaseAudioContext) {
    super(context, "tuned");
  }
}

const ctx = new OfflineAudioContext({ numberOfChannels: 1, length: 512, sampleRate: 48000 });
await ctx.audioWorklet.addModule(new URL("./processors.ts", import.meta.url));

const heard: string[] = [];
const tuner = new Tuner(ctx);
tuner.port.onmessage = (e: MessageEvent<string>) => {
  heard.push(e.data);
};
tuner.connect(ctx.destination);
const tune: Tune = { frequency: 440, label: "a" };
tuner.port.postMessage(tune);

const counts: number[] = [];
const counter = new AudioWorkletNode(ctx, "counter", { numberOfInputs: 0 });
counter.port.addEventListener("message", (e: MessageEvent<number>) => {
  counts.push(e.data);
});
counter.port.start();
counter.port.postMessage(2);
counter.port.postMessage(3);

await new Promise<void>((resolve) => setTimeout(resolve, 100));
const rendered = await ctx.startRendering();
await new Promise<void>((resolve) => setTimeout(resolve, 100));
for (const line of heard) console.log(line);
console.log("counts", counts.join(" "));
console.log("sample", rendered.getChannelData(0)[0], rendered.getChannelData(0)[511]);
console.log("worklet_ports: ok");
