// `AudioWorkletNode` and the processors behind it, rendered on the worklet's
// thread and held to Chrome's page: a parameter that is one value for a
// quantum and one a frame, the arrays a processor is handed, a source that
// ends itself, the options a constructor is told, and the errors each half
// throws.

const ctx = new OfflineAudioContext({ numberOfChannels: 4, length: 1024, sampleRate: 48000 });

function tell(what: string, make: () => AudioWorkletNode): void {
  try {
    make();
    console.log(what, "made");
  } catch (e) {
    const d = e as DOMException;
    console.log(what, d.name, d.message);
  }
}

tell("before any module", () => new AudioWorkletNode(ctx, "gain"));
await ctx.audioWorklet.addModule(new URL("./processors.ts", import.meta.url));
await ctx.audioWorklet.addModule(new URL("./throws.ts", import.meta.url));
console.log("a module whose top level throws still resolves");
tell("no ports", () => new AudioWorkletNode(ctx, "gain", { numberOfInputs: 0, numberOfOutputs: 0 }));
tell("counts for two outputs", () => new AudioWorkletNode(ctx, "gain", { outputChannelCount: [1, 2] }));
tell("no channels", () => new AudioWorkletNode(ctx, "gain", { outputChannelCount: [0] }));
tell("channelCount 33", () => new AudioWorkletNode(ctx, "gain", { channelCount: 33 }));
tell("unregistered", () => new AudioWorkletNode(ctx, "nope"));

const merger = new ChannelMergerNode(ctx, { numberOfInputs: 4 });
merger.connect(ctx.destination);

const source = new ConstantSourceNode(ctx, { offset: 0.25 });
const gain = new AudioWorkletNode(ctx, "gain");
const g = gain.parameters.get("gain")!;
const bias = gain.parameters.get("bias")!;
console.log("parameters", gain.parameters.size, [...gain.parameters.keys()].join(","));
for (const [name, p] of gain.parameters) {
  console.log(name, p.defaultValue, p.minValue, p.maxValue, p.automationRate, p.value);
}
console.log("node", gain.numberOfInputs, gain.numberOfOutputs, gain.channelCount, gain.channelCountMode,
  gain.channelInterpretation);
g.setValueAtTime(0.5, 0);
g.linearRampToValueAtTime(1, 256 / 48000);
bias.setValueAtTime(0.125, 512 / 48000);
source.connect(gain).connect(merger, 0, 0);

const stereo = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
source.connect(stereo, 0, 0);
source.connect(stereo, 0, 1);
const shape = new AudioWorkletNode(ctx, "shape", { numberOfInputs: 2, numberOfOutputs: 2, outputChannelCount: [1, 3] });
stereo.connect(shape, 0, 0);
shape.connect(merger, 0, 1);

const sine = new AudioWorkletNode(ctx, "sine", { numberOfInputs: 0 });
sine.connect(merger, 0, 2);

const told = new AudioWorkletNode(ctx, "told", {
  channelCount: 1,
  channelCountMode: "explicit",
  outputChannelCount: [1],
  parameterData: { level: 0.75, extra: 3 },
});
told.connect(merger, 0, 3);
console.log("level", told.parameters.get("level")!.value);

const errors: string[] = [];
const boom = new AudioWorkletNode(ctx, "boom");
boom.onprocessorerror = (e: ErrorEvent) => {
  errors.push(`boom ${e.type} ${e.message}`);
};
boom.connect(ctx.destination);
const broken = new AudioWorkletNode(ctx, "broken");
broken.onprocessorerror = (e: ErrorEvent) => {
  errors.push(`broken ${e.message} ${JSON.stringify(e.filename)} ${e.lineno} ${e.colno} ${e.error}`);
};

source.start();
const rendered = await ctx.startRendering();
await new Promise<void>((resolve) => setTimeout(resolve, 50));
for (const line of errors.sort()) console.log(line);
const at = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 127, 128, 129, 130, 255, 256, 300, 383, 384, 511, 512, 600, 1023];
for (let c = 0; c < 4; c++) {
  const data = rendered.getChannelData(c);
  console.log(`channel ${c}`, at.map((i) => data[i]!).join(" "));
}
console.log("worklet_processor: ok");
