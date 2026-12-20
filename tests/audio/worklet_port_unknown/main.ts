// ferrits-refuses: which processor this port talks to is not known here
// A node reached through an array names no processor, and what its port
// carries is the processor's: a message copied as the wrong type is memory
// the other thread reads as something else, so the read is refused.

const ctx = new OfflineAudioContext({ numberOfChannels: 1, length: 128, sampleRate: 48000 });
await ctx.audioWorklet.addModule(new URL("./processors.ts", import.meta.url));
const nodes = [new AudioWorkletNode(ctx, "tuned")];
nodes[0]!.port.postMessage({ frequency: 440 });
