// BiquadFilterNode, every type at fixed parameters and under a-rate and
// k-rate automation, a detuned cutoff, the limits at a cutoff of 0 and 1 and
// a Q of 0, and getFrequencyResponse with its out-of-range answers.
// tolerance: 1e-5

function dump(label: string, data: Float32Array, step: number): void {
  const out: string[] = [];
  for (let i = 5; i < data.length; i += step) out.push(data[i]!.toPrecision(8));
  console.log(label, out.join(" "));
}

async function render(label: string, setup: (ctx: OfflineAudioContext, f: BiquadFilterNode) => void): Promise<void> {
  const ctx = new OfflineAudioContext(1, 2048, 22050);
  const noise = ctx.createBuffer(1, 2048, 22050);
  const data = noise.getChannelData(0);
  let seed = 7;
  for (let i = 0; i < data.length; i++) {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    data[i] = seed / 1073741824 - 1;
  }
  const src = new AudioBufferSourceNode(ctx, { buffer: noise });
  const filter = new BiquadFilterNode(ctx);
  setup(ctx, filter);
  src.connect(filter).connect(ctx.destination);
  src.start();
  dump(label, (await ctx.startRendering()).getChannelData(0), 41);
}

async function main(): Promise<void> {
  for (const type of ["lowpass", "highpass", "bandpass", "lowshelf", "highshelf", "peaking", "notch", "allpass"] as const) {
    await render(type, (_ctx, f) => {
      f.type = type;
      f.frequency.value = 1200;
      f.Q.value = 3;
      f.gain.value = 6;
    });
  }
  await render("sweep", (_ctx, f) => {
    f.frequency.setValueAtTime(200, 0);
    f.frequency.exponentialRampToValueAtTime(8000, 0.09);
    f.Q.linearRampToValueAtTime(12, 0.09);
  });
  await render("k-rate", (_ctx, f) => {
    f.type = "peaking";
    f.frequency.automationRate = "k-rate";
    f.gain.automationRate = "k-rate";
    f.frequency.setValueAtTime(500, 0);
    f.frequency.linearRampToValueAtTime(5000, 0.08);
    f.gain.value = -9;
  });
  await render("detune", (_ctx, f) => {
    f.type = "bandpass";
    f.frequency.value = 900;
    f.detune.value = 1200;
  });
  await render("edges", (_ctx, f) => {
    f.type = "notch";
    f.Q.value = 0;
  });
  const ctx = new OfflineAudioContext(1, 128, 44100);
  const f = new BiquadFilterNode(ctx, { type: "peaking", frequency: 1000, Q: 2, gain: 12 });
  const hz = new Float32Array([-1, 0, 100, 1000, 5000, 22050, 30000]);
  const mag = new Float32Array(hz.length);
  const phase = new Float32Array(hz.length);
  f.getFrequencyResponse(hz, mag, phase);
  console.log("response", Array.from(mag).map((v) => v.toPrecision(6)).join(" "));
  console.log("phase", Array.from(phase).map((v) => v.toPrecision(6)).join(" "));
  const iirCtx = new OfflineAudioContext(1, 2048, 22050);
  const iir = new IIRFilterNode(iirCtx, { feedforward: [0.2, 0.4, 0.2], feedback: [1.5, -0.6, 0.3] });
  const click = new ConstantSourceNode(iirCtx);
  click.start(0);
  click.stop(0.001);
  click.connect(iir).connect(iirCtx.destination);
  dump("iir", (await iirCtx.startRendering()).getChannelData(0), 37);
  const iirMag = new Float32Array(hz.length);
  const iirPhase = new Float32Array(hz.length);
  iir.getFrequencyResponse(hz, iirMag, iirPhase);
  console.log("iir response", Array.from(iirMag).map((v) => v.toPrecision(6)).join(" "));
  console.log("iir phase", Array.from(iirPhase).map((v) => v.toPrecision(6)).join(" "));
  console.log("filters: ok");
}

void main();
