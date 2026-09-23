// `processorOptions`: copied when the node is made, the way a message is, and
// handed to the processor's constructor; the copy the processor changes is
// its own. What is not an object is refused with the page's message.

interface Voice {
  name: string;
  gain: number;
  table: number[];
  tags: Record<string, number>;
}

const ctx = new OfflineAudioContext({ numberOfChannels: 1, length: 256, sampleRate: 48000 });
await ctx.audioWorklet.addModule(new URL("./processors.ts", import.meta.url));

const heard: string[] = [];
const voice: Voice = { name: "alto", gain: 0.25, table: [1, 2, 3], tags: { low: 110, high: 880 } };
const voiced = new AudioWorkletNode(ctx, "voiced", { processorOptions: voice });
voiced.port.onmessage = (e: MessageEvent<string>) => {
  heard.push(e.data);
};

const listed = new AudioWorkletNode(ctx, "listed", { processorOptions: [1, "two", { three: 3 }] });
listed.port.onmessage = (e: MessageEvent<string>) => {
  heard.push(e.data);
};
const bare = new AudioWorkletNode(ctx, "listed");
bare.port.onmessage = (e: MessageEvent<string>) => {
  heard.push(e.data);
};

for (const refused of [5, null, "x"]) {
  try {
    new AudioWorkletNode(ctx, "listed", { processorOptions: refused as unknown });
    console.log("made");
  } catch (e) {
    const error = e as Error;
    console.log(error.name, error.message);
  }
}
try {
  new AudioWorkletNode(ctx, "listed", { processorOptions: { speak: () => 1 } as unknown });
  console.log("made");
} catch (e) {
  console.log((e as Error).name);
}

await new Promise<void>((resolve) => setTimeout(resolve, 100));
await ctx.startRendering();
await new Promise<void>((resolve) => setTimeout(resolve, 100));
for (const line of heard.sort()) console.log(line);
console.log("the main thread's table is still", voice.table.join(","));
console.log("worklet_options: ok");
