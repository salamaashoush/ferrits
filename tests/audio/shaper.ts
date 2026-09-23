// WaveShaperNode: no curve, a clipping curve at each oversampling, the tail
// the 2x and 4x resamplers ring into once the input stops, a curve that
// sounds at zero and so never goes quiet, a stereo input, and the copies the
// attribute makes in both directions.

function dump(label: string, data: Float32Array, from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < data.length; i += step) out.push(data[i]!.toPrecision(8));
  console.log(label, out.join(" "));
}

async function render(label: string, channels: number, setup: (ctx: OfflineAudioContext) => AudioNode): Promise<void> {
  const ctx = new OfflineAudioContext(channels, 1024, 22050);
  setup(ctx).connect(ctx.destination);
  const out = await ctx.startRendering();
  for (let c = 0; c < channels; c++) dump(`${label}[${c}]`, out.getChannelData(c), 3, 29);
}

function tanh(n: number): Float32Array {
  const curve = new Float32Array(n);
  for (let i = 0; i < n; i++) curve[i] = Math.tanh(((i / (n - 1)) * 2 - 1) * 3);
  return curve;
}

function sine(ctx: OfflineAudioContext, frequency: number, level: number): AudioNode {
  const osc = new OscillatorNode(ctx, { frequency });
  const gain = new GainNode(ctx, { gain: level });
  osc.connect(gain);
  osc.start();
  return gain;
}

async function main(): Promise<void> {
  await render("none", 1, (ctx) => sine(ctx, 440, 0.8).connect(new WaveShaperNode(ctx)));
  for (const oversample of ["none", "2x", "4x"] as const) {
    await render(oversample, 1, (ctx) =>
      sine(ctx, 1500, 1.3).connect(new WaveShaperNode(ctx, { curve: tanh(33), oversample })));
  }
  for (const oversample of ["2x", "4x"] as const) {
    await render(`tail-${oversample}`, 1, (ctx) => {
      const click = new ConstantSourceNode(ctx);
      click.start(0);
      click.stop(0.01);
      return click.connect(new WaveShaperNode(ctx, { curve: new Float32Array([-1, 0, 0.25, 1]), oversample }));
    });
  }
  await render("dc", 1, (ctx) => new WaveShaperNode(ctx, { curve: [0.5, 0.25, 0.5] }));
  await render("stereo", 2, (ctx) => {
    const merger = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
    sine(ctx, 300, 0.9).connect(merger, 0, 0);
    sine(ctx, 700, 1.1).connect(merger, 0, 1);
    return merger.connect(new WaveShaperNode(ctx, { curve: tanh(8), oversample: "2x" }));
  });
  await render("switch", 1, (ctx) => {
    const shaper = new WaveShaperNode(ctx, { curve: tanh(16), oversample: "4x" });
    sine(ctx, 2500, 1).connect(shaper);
    void ctx.suspend(256 / 22050).then(() => {
      shaper.oversample = "2x";
      shaper.curve = new Float32Array([1, -1]);
      void ctx.resume();
    });
    return shaper;
  });

  // Read through a parameter, since a read straight after a store is
  // narrowed to what was stored and this getter answers `null` for an empty
  // array.
  const curveOf = (node: WaveShaperNode): Float32Array | null => node.curve;
  const ctx = new OfflineAudioContext(1, 128, 22050);
  const shaper = ctx.createWaveShaper();
  console.log("defaults", shaper.curve, shaper.oversample, shaper.channelCount, shaper.channelCountMode);
  const curve = new Float32Array([0, 1, 2]);
  shaper.curve = curve;
  curve[0] = 9;
  const read = curveOf(shaper)!;
  read[1] = 9;
  console.log("copies", Array.from(curveOf(shaper)!).join(","), curveOf(shaper) === curveOf(shaper));
  shaper.curve = new Float32Array(0);
  console.log("empty", curveOf(shaper));
  try {
    shaper.curve = new Float32Array([1]);
  } catch (e) {
    console.log("short", (e as DOMException).name);
  }
  try {
    new WaveShaperNode(ctx, { curve: [1] });
  } catch (e) {
    console.log("short option", (e as DOMException).name);
  }
  shaper.oversample = "4x";
  shaper.oversample = ("8x" as string) as typeof shaper.oversample;
  console.log("oversample", shaper.oversample);
  console.log("shaper: ok");
}

void main();
