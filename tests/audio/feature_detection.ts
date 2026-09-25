// What a page learns by probing a context for members it may not have: a
// member the context lacks reads `undefined` through a view declaring it
// optional, and a method cast to take an argument it ignores is still the
// method called on its context.

const ctx = new OfflineAudioContext({ sampleRate: 48000, length: 256 });
console.log("outputLatency", typeof (ctx as unknown as { outputLatency?: unknown }).outputLatency);
console.log("sinkId", typeof (ctx as unknown as { sinkId?: unknown }).sinkId);
console.log("length", ctx.length);
const gain = (ctx.createGain as (unused?: number) => GainNode)(5);
console.log("created on its context", gain.context === ctx, gain.gain.value);
const rendered = await ctx.startRendering();
console.log("rendered", rendered.length);
console.log("feature detection: ok");
