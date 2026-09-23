// Every automation event, and the cancellations, on a ConstantSourceNode's
// offset: the timeline is Chrome's, rounding for rounding, so the tolerance
// is the last digit a float prints.
// tolerance: 1e-6

// Every automation event type on a constant source, sampled across quanta.
function dump(label: string, data: Float32Array, step: number): void {
  const out: string[] = [];
  for (let i = 0; i < data.length; i += step) out.push(data[i]!.toPrecision(7));
  console.log(label, out.join(" "));
}

async function run(label: string, setup: (p: AudioParam, ctx: OfflineAudioContext) => void): Promise<void> {
  const ctx = new OfflineAudioContext(1, 2048, 8000);
  const src = new ConstantSourceNode(ctx, { offset: 0 });
  setup(src.offset, ctx);
  src.connect(ctx.destination);
  src.start();
  const buffer = await ctx.startRendering();
  dump(label, buffer.getChannelData(0), 37);
}

async function main(): Promise<void> {
  await run("setValue", (p) => { p.setValueAtTime(0.5, 0.01); p.setValueAtTime(-0.25, 0.1333); });
  await run("linear", (p) => { p.setValueAtTime(0, 0); p.linearRampToValueAtTime(1, 0.2); p.linearRampToValueAtTime(-1, 0.21); });
  await run("exponential", (p) => { p.setValueAtTime(0.01, 0.02); p.exponentialRampToValueAtTime(1, 0.2); });
  await run("target", (p) => { p.setValueAtTime(1, 0); p.setTargetAtTime(0.1, 0.05, 0.03); });
  await run("target-then-ramp", (p) => { p.setValueAtTime(1, 0); p.setTargetAtTime(0, 0.01, 0.05); p.linearRampToValueAtTime(0.5, 0.2); });
  await run("curve", (p) => { p.setValueCurveAtTime(new Float32Array([0, 1, 0.25, -0.5, 1]), 0.03, 0.15); });
  await run("cancel", (p) => { p.setValueAtTime(0, 0); p.linearRampToValueAtTime(1, 0.2); p.cancelScheduledValues(0.1); });
  await run("hold-linear", (p) => { p.setValueAtTime(0, 0); p.linearRampToValueAtTime(1, 0.2); p.cancelAndHoldAtTime(0.1); });
  await run("hold-target", (p) => { p.setValueAtTime(1, 0); p.setTargetAtTime(0, 0.01, 0.05); p.cancelAndHoldAtTime(0.08); });
  await run("hold-curve", (p) => { p.setValueCurveAtTime([0, 1, 0, 1], 0, 0.2); p.cancelAndHoldAtTime(0.13); });
  await run("ramp-no-start", (p) => { p.linearRampToValueAtTime(1, 0.1); });
  await run("value-setter", (p) => { p.value = 0.75; });
  await run("k-rate", (p) => { p.automationRate = "k-rate"; p.setValueAtTime(0, 0); p.linearRampToValueAtTime(1, 0.25); });
  console.log("automation: ok");
}

void main();

