// The four basic shapes, custom waves with and without normalisation, a sweep,
// a-rate detune, a wave slow enough for the Lagrange interpolators, a negative
// frequency and a start between frames.
// tolerance: 1e-6

function dump(label: string, data: Float32Array, from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < data.length; i += step) out.push(data[i]!.toPrecision(9));
  console.log(label, out.join(" "));
}

async function render(label: string, setup: (ctx: OfflineAudioContext) => AudioNode): Promise<void> {
  const ctx = new OfflineAudioContext(1, 4096, 44100);
  setup(ctx).connect(ctx.destination);
  const buffer = await ctx.startRendering();
  dump(label, buffer.getChannelData(0), 3, 61);
}

async function main(): Promise<void> {
  for (const type of ["sine", "square", "sawtooth", "triangle"] as const) {
    await render(type, (ctx) => {
      const osc = new OscillatorNode(ctx, { type, frequency: 440 });
      osc.start(0.001);
      osc.stop(0.08);
      return osc;
    });
  }
  await render("custom", (ctx) => {
    const wave = ctx.createPeriodicWave([0, 0.5, 0, 0.25], [0, 0.3, 0.1, 0]);
    const osc = ctx.createOscillator();
    osc.setPeriodicWave(wave);
    osc.frequency.value = 330;
    osc.start();
    return osc;
  });
  await render("custom-raw", (ctx) => {
    const wave = new PeriodicWave(ctx, { real: [0, 1], imag: [0, 1], disableNormalization: true });
    const osc = new OscillatorNode(ctx, { periodicWave: wave, frequency: 220 });
    osc.start();
    return osc;
  });
  await render("sweep", (ctx) => {
    const osc = new OscillatorNode(ctx, { type: "sawtooth" });
    osc.frequency.setValueAtTime(100, 0);
    osc.frequency.exponentialRampToValueAtTime(8000, 0.09);
    osc.start();
    return osc;
  });
  await render("detune", (ctx) => {
    const osc = new OscillatorNode(ctx, { type: "square", frequency: 440, detune: -700 });
    osc.detune.linearRampToValueAtTime(700, 0.09);
    osc.start();
    return osc;
  });
  await render("low", (ctx) => {
    const osc = new OscillatorNode(ctx, { type: "triangle", frequency: 2 });
    osc.start();
    return osc;
  });
  await render("negative", (ctx) => {
    const osc = new OscillatorNode(ctx, { type: "sawtooth", frequency: -300 });
    osc.start(0.0123);
    return osc;
  });
  console.log("oscillators: ok");
}

void main();
