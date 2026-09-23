// An AudioContext on the machine's own device, or on the null sink where there
// is none: it starts, plays, suspends with its clock held, resumes and closes.
// oracle: none

const ctx = new AudioContext({ latencyHint: "interactive" });
console.log("created", ctx.state, ctx.sampleRate > 0, ctx.baseLatency > 0);
ctx.onstatechange = () => console.log("statechange", ctx.state);
const osc = new OscillatorNode(ctx, { frequency: 440 });
const gain = new GainNode(ctx, { gain: 0 });
gain.gain.linearRampToValueAtTime(0.1, 0.05);
gain.gain.setTargetAtTime(0, 0.3, 0.05);
osc.connect(gain).connect(ctx.destination);
osc.start();
osc.stop(0.5);
osc.onended = async () => {
  console.log("ended after", ctx.currentTime >= 0.5, ctx.currentTime < 1.0);
  await ctx.suspend();
  const t = ctx.currentTime;
  await new Promise((r) => setTimeout(r, 100));
  console.log("suspended holds time", ctx.currentTime === t, ctx.state);
  await ctx.resume();
  console.log("resumed", ctx.state);
  await ctx.close();
  console.log("closed", ctx.state);
  await new Promise((r) => setTimeout(r, 10));
  console.log("realtime: ok");
};
