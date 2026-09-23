// Channel routing and delay: a splitter and a merger moving channels about,
// the stereo panner over a mono and a stereo input at a fixed and an
// automated pan, the delay at k-rate and a-rate, a feedback loop through a
// delay, and a cycle with no delay in it, which Chrome delays by a quantum
// rather than muting.
// tolerance: 1e-6

function dump(label: string, buffer: AudioBuffer, step: number): void {
  for (let c = 0; c < buffer.numberOfChannels; c++) {
    const data = buffer.getChannelData(c);
    const out: string[] = [];
    for (let i = 3; i < data.length; i += step) out.push(data[i]!.toPrecision(9));
    console.log(label + "[" + c + "]", out.join(" "));
  }
}

async function render(label: string, channels: number, setup: (ctx: OfflineAudioContext) => void): Promise<void> {
  const ctx = new OfflineAudioContext(channels, 1024, 16000);
  setup(ctx);
  dump(label, await ctx.startRendering(), 29);
}

function tone(ctx: BaseAudioContext, frequency: number): OscillatorNode {
  const osc = new OscillatorNode(ctx, { frequency });
  osc.start();
  return osc;
}

async function main(): Promise<void> {
  await render("swap", 2, (ctx) => {
    const merger = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
    const split = new ChannelSplitterNode(ctx, { numberOfOutputs: 2 });
    merger.connect(split);
    tone(ctx, 300).connect(merger, 0, 0);
    tone(ctx, 700).connect(merger, 0, 1);
    const out = ctx.createChannelMerger(2);
    split.connect(out, 0, 1);
    split.connect(out, 1, 0);
    out.connect(ctx.destination);
  });
  await render("pan-mono", 2, (ctx) => {
    const pan = new StereoPannerNode(ctx, { pan: -0.4 });
    tone(ctx, 440).connect(pan).connect(ctx.destination);
  });
  await render("pan-stereo", 2, (ctx) => {
    const merger = ctx.createChannelMerger(2);
    tone(ctx, 200).connect(merger, 0, 0);
    tone(ctx, 900).connect(merger, 0, 1);
    const pan = ctx.createStereoPanner();
    pan.pan.setValueAtTime(-1, 0);
    pan.pan.linearRampToValueAtTime(1, 0.06);
    merger.connect(pan).connect(ctx.destination);
  });
  await render("delay-k", 1, (ctx) => {
    const delay = new DelayNode(ctx, { maxDelayTime: 0.1, delayTime: 0.0033 });
    delay.delayTime.automationRate = "k-rate";
    tone(ctx, 500).connect(delay).connect(ctx.destination);
  });
  await render("delay-a", 1, (ctx) => {
    const delay = ctx.createDelay(0.05);
    delay.delayTime.setValueAtTime(0.001, 0);
    delay.delayTime.linearRampToValueAtTime(0.02, 0.06);
    tone(ctx, 350).connect(delay).connect(ctx.destination);
  });
  await render("feedback", 1, (ctx) => {
    const delay = new DelayNode(ctx, { delayTime: 0.004 });
    const decay = new GainNode(ctx, { gain: 0.5 });
    const src = new ConstantSourceNode(ctx);
    src.start(0);
    src.stop(0.002);
    src.connect(delay);
    delay.connect(decay).connect(delay);
    delay.connect(ctx.destination);
  });
  await render("cycle", 1, (ctx) => {
    const a = new GainNode(ctx, { gain: 0.5 });
    const b = new GainNode(ctx, { gain: 0.5 });
    const src = new ConstantSourceNode(ctx);
    src.start(0);
    src.stop(0.001);
    src.connect(a);
    a.connect(b).connect(a);
    a.connect(ctx.destination);
  });
  console.log("routing: ok");
}

void main();
