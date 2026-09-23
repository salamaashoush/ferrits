// AudioBufferSourceNode: a start between frames, playbackRate, a buffer at
// another rate, loop points, a grain with detune; and the channel mixing
// around it, up, down, summed, discrete, and into a parameter.
// tolerance: 1e-6

function dump(label: string, buffer: AudioBuffer, step: number): void {
  for (let c = 0; c < buffer.numberOfChannels; c++) {
    const data = buffer.getChannelData(c);
    const out: string[] = [];
    for (let i = 1; i < data.length; i += step) out.push(data[i]!.toPrecision(9));
    console.log(label + "[" + c + "]", out.join(" "));
  }
}

function ramp(ctx: BaseAudioContext, channels: number, length: number, rate: number): AudioBuffer {
  const buffer = ctx.createBuffer(channels, length, rate);
  for (let c = 0; c < channels; c++) {
    const data = buffer.getChannelData(c);
    for (let i = 0; i < length; i++) data[i] = Math.sin(i * 0.05 * (c + 1)) * (1 - i / length);
  }
  return buffer;
}

async function render(label: string, channels: number, setup: (ctx: OfflineAudioContext) => void): Promise<void> {
  const ctx = new OfflineAudioContext(channels, 1024, 22050);
  setup(ctx);
  dump(label, await ctx.startRendering(), 23);
}

async function main(): Promise<void> {
  await render("plain", 1, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 1, 600, 22050) });
    src.connect(ctx.destination);
    src.start(0.001);
  });
  await render("rate", 1, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 1, 600, 22050), playbackRate: 0.73 });
    src.connect(ctx.destination);
    src.start();
  });
  await render("resample", 1, (ctx) => {
    const src = ctx.createBufferSource();
    src.buffer = ramp(ctx, 1, 400, 44100);
    src.connect(ctx.destination);
    src.start();
  });
  await render("loop", 1, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 1, 300, 22050), loop: true, loopStart: 0.002, loopEnd: 0.009 });
    src.connect(ctx.destination);
    src.start(0, 0.001);
    src.stop(0.04);
  });
  await render("grain", 1, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 1, 600, 22050), detune: 300 });
    src.connect(ctx.destination);
    src.start(0.0031, 0.004, 0.01);
  });
  await render("stereo-up", 2, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 1, 600, 22050) });
    const gain = new GainNode(ctx, { gain: 0.5 });
    src.connect(gain).connect(ctx.destination);
    src.start();
  });
  await render("stereo-down", 1, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 2, 600, 22050) });
    src.connect(ctx.destination);
    src.start();
  });
  await render("sum", 2, (ctx) => {
    const a = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 2, 600, 22050) });
    const b = new OscillatorNode(ctx, { frequency: 700 });
    const g = new GainNode(ctx);
    g.gain.setValueAtTime(0, 0);
    g.gain.linearRampToValueAtTime(1, 0.03);
    a.connect(g);
    b.connect(g);
    g.connect(ctx.destination);
    a.start();
    b.start();
  });
  await render("param-input", 1, (ctx) => {
    const lfo = new OscillatorNode(ctx, { frequency: 30 });
    const depth = new GainNode(ctx, { gain: 200 });
    const osc = new OscillatorNode(ctx, { frequency: 500 });
    lfo.connect(depth).connect(osc.frequency);
    osc.connect(ctx.destination);
    lfo.start();
    osc.start();
  });
  await render("discrete", 2, (ctx) => {
    const src = new AudioBufferSourceNode(ctx, { buffer: ramp(ctx, 1, 600, 22050) });
    const g = new GainNode(ctx, { channelCount: 2, channelCountMode: "explicit", channelInterpretation: "discrete" });
    src.connect(g).connect(ctx.destination);
    src.start();
  });
  console.log("sources: ok");
}

void main();
