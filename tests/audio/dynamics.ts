// DynamicsCompressorNode: the default curve over a loud chord, a hard knee
// with a fast attack, automation of the threshold, a mono input spread to
// both channels, `reduction` after each render, and the channel limits.
// tolerance: 1e-5

function dump(label: string, data: Float32Array, from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < data.length; i += step) out.push(data[i]!.toPrecision(8));
  console.log(label, out.join(" "));
}

async function render(label: string, channels: number,
  setup: (ctx: OfflineAudioContext) => DynamicsCompressorNode): Promise<void> {
  const ctx = new OfflineAudioContext(2, 4096, 22050);
  const merger = new ChannelMergerNode(ctx, { numberOfInputs: channels });
  for (let c = 0; c < channels; c++) {
    const osc = new OscillatorNode(ctx, { frequency: 220 * (c + 1), type: c === 0 ? "sawtooth" : "square" });
    const gain = new GainNode(ctx, { gain: 0.9 });
    gain.gain.setValueAtTime(0.9, 0);
    gain.gain.linearRampToValueAtTime(0.05, 0.1);
    osc.connect(gain).connect(merger, 0, c);
    osc.start();
  }
  const compressor = setup(ctx);
  merger.connect(compressor).connect(ctx.destination);
  const out = await ctx.startRendering();
  dump(`${label}[0]`, out.getChannelData(0), 7, 97);
  dump(`${label}[1]`, out.getChannelData(1), 7, 97);
  console.log(`${label} reduction`, compressor.reduction.toPrecision(7));
}

async function main(): Promise<void> {
  await render("default", 2, (ctx) => new DynamicsCompressorNode(ctx));
  await render("hard", 2, (ctx) =>
    new DynamicsCompressorNode(ctx, { threshold: -40, knee: 0, ratio: 20, attack: 0, release: 0.05 }));
  await render("automated", 2, (ctx) => {
    const node = new DynamicsCompressorNode(ctx, { knee: 10 });
    node.threshold.setValueAtTime(-10, 0);
    node.threshold.linearRampToValueAtTime(-50, 0.15);
    return node;
  });
  await render("mono", 1, (ctx) => new DynamicsCompressorNode(ctx, { ratio: 4, attack: 0.02 }));

  const ctx = new OfflineAudioContext(1, 128, 22050);
  const node = ctx.createDynamicsCompressor();
  console.log("defaults", node.threshold.value, node.knee.value, node.ratio.value,
    node.attack.value.toPrecision(6), node.release.value, node.reduction);
  console.log("ranges", node.threshold.minValue, node.threshold.maxValue, node.knee.maxValue, node.ratio.minValue,
    node.ratio.maxValue, node.attack.maxValue, node.release.maxValue);
  console.log("channels", node.channelCount, node.channelCountMode, node.channelInterpretation);
  for (const attempt of [() => { node.channelCount = 3; }, () => { node.channelCountMode = "max"; },
    () => { node.threshold.automationRate = "a-rate"; }]) {
    try {
      attempt();
      console.log("allowed");
    } catch (e) {
      console.log("threw", (e as DOMException).name);
    }
  }
  console.log("dynamics: ok");
}

void main();
