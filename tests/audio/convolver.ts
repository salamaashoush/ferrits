// ConvolverNode: a decaying noise response long enough to reach Chrome's
// largest FFT stage, over each of the channel arrangements a response and an
// input can meet in, normalised and not, with the tail rendered past the end
// of the input; then the checks on a buffer and on the channels. The FFT
// stages are PFFFT here and rustfft in Chrome: against the exact convolution
// in double both are a few millionths out on the unnormalised response, so
// the two can be twice that apart.
// tolerance: 1e-5

function dump(label: string, data: Float32Array, from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < data.length; i += step) out.push(data[i]!.toPrecision(7));
  console.log(label, out.join(" "));
}

const RATE = 16000;

function response(ctx: BaseAudioContext, channels: number, length: number): AudioBuffer {
  const buffer = ctx.createBuffer(channels, length, RATE);
  let seed = 5;
  for (let c = 0; c < channels; c++) {
    const data = buffer.getChannelData(c);
    for (let i = 0; i < length; i++) {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      data[i] = (seed / 1073741824 - 1) * Math.exp(-i / (length / 5)) * (c + 1);
    }
  }
  return buffer;
}

async function render(label: string, inputs: number, responseChannels: number, normalize: boolean): Promise<void> {
  const ctx = new OfflineAudioContext(2, RATE, RATE);
  const merger = new ChannelMergerNode(ctx, { numberOfInputs: inputs });
  for (let c = 0; c < inputs; c++) {
    const osc = new OscillatorNode(ctx, { frequency: 300 + 250 * c, type: c === 0 ? "sawtooth" : "triangle" });
    osc.connect(merger, 0, c);
    osc.start();
    osc.stop(0.3);
  }
  const convolver = new ConvolverNode(ctx, {
    buffer: response(ctx, responseChannels, 8000),
    disableNormalization: !normalize,
    channelCount: inputs,
    channelCountMode: "explicit",
  });
  merger.connect(convolver).connect(ctx.destination);
  const out = await ctx.startRendering();
  dump(`${label}[0]`, out.getChannelData(0), 11, 331);
  dump(`${label}[1]`, out.getChannelData(1), 11, 331);
}

async function main(): Promise<void> {
  await render("1-1", 1, 1, true);
  await render("2-1", 2, 1, true);
  await render("1-2", 1, 2, true);
  await render("2-2", 2, 2, false);
  await render("2-4", 2, 4, true);
  await render("1-4", 1, 4, true);

  const short = new OfflineAudioContext(1, 256, RATE);
  const tiny = new ConvolverNode(short, { buffer: response(short, 1, 3) });
  const click = new ConstantSourceNode(short);
  click.start(0);
  click.stop(1 / RATE);
  click.connect(tiny).connect(short.destination);
  dump("tiny", (await short.startRendering()).getChannelData(0), 0, 1);

  const ctx = new OfflineAudioContext(1, 128, RATE);
  const node = ctx.createConvolver();
  console.log("defaults", node.buffer === null, node.normalize, node.channelCount, node.channelCountMode);
  const buffer = response(ctx, 2, 16);
  node.buffer = buffer;
  console.log("same", node.buffer === buffer);
  for (const attempt of [
    () => { node.buffer = new AudioBuffer({ length: 16, sampleRate: 8000, numberOfChannels: 1 }); },
    () => { node.buffer = new AudioBuffer({ length: 16, sampleRate: RATE, numberOfChannels: 3 }); },
    () => { node.channelCount = 3; },
    () => { node.channelCountMode = "max"; },
    () => { node.buffer = null; },
  ]) {
    try {
      attempt();
      console.log("allowed");
    } catch (e) {
      console.log("threw", (e as DOMException).name);
    }
  }
  console.log("after", node.buffer === null);
  console.log("convolver: ok");
}

void main();
