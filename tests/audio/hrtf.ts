// PannerNode with the HRTF model: a source held at one place, one moving
// round the listener so the panner crossfades between positions, one rising
// through the elevations, a stereo input, and the database at 22050 Hz,
// where every measured response is resampled before it becomes a kernel.
// tolerance: 1e-5

function dump(label: string, data: Float32Array, from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < data.length; i += step) out.push(data[i]!.toPrecision(6));
  console.log(label, out.join(" "));
}

async function render(label: string, rate: number, stereo: boolean,
  setup: (ctx: OfflineAudioContext, panner: PannerNode) => void): Promise<void> {
  const ctx = new OfflineAudioContext(2, 4096, rate);
  const panner = new PannerNode(ctx, {
    panningModel: "HRTF", channelCount: stereo ? 2 : 1, channelCountMode: "explicit",
  });
  const merger = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
  const a = new OscillatorNode(ctx, { frequency: 440, type: "sawtooth" });
  const b = new OscillatorNode(ctx, { frequency: 1250, type: "triangle" });
  a.connect(merger, 0, 0);
  b.connect(merger, 0, 1);
  a.start();
  b.start();
  setup(ctx, panner);
  merger.connect(panner).connect(ctx.destination);
  const out = await ctx.startRendering();
  dump(`${label}[0]`, out.getChannelData(0), 7, 257);
  dump(`${label}[1]`, out.getChannelData(1), 7, 257);
}

async function main(): Promise<void> {
  await render("held", 44100, false, (_ctx, p) => {
    p.positionX.value = 2;
    p.positionZ.value = -1;
  });
  await render("moving", 44100, false, (_ctx, p) => {
    p.positionX.setValueAtTime(-4, 0);
    p.positionX.linearRampToValueAtTime(4, 0.09);
    p.positionZ.value = -1;
  });
  await render("rising", 44100, false, (_ctx, p) => {
    p.positionZ.value = -1;
    p.positionY.setValueAtTime(-2, 0);
    p.positionY.linearRampToValueAtTime(3, 0.09);
  });
  await render("stereo", 44100, true, (_ctx, p) => {
    p.positionX.value = -1;
    p.positionY.value = 0.5;
  });
  await render("22050", 22050, false, (_ctx, p) => {
    p.positionX.value = 1;
    p.positionZ.value = 1;
  });
  const ctx = new OfflineAudioContext(1, 128, 44100);
  const node = new PannerNode(ctx);
  node.panningModel = "HRTF";
  console.log("model", node.panningModel);
  console.log("hrtf: ok");
}

void main();
