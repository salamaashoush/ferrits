// PannerNode with the equal-power model: a mono and a stereo source placed
// around the listener, each distance model, the cone, positions and the
// listener automated a frame at a time, and the checks on each setting.
// tolerance: 1e-5

function dump(label: string, data: Float32Array, from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < data.length; i += step) out.push(data[i]!.toPrecision(7));
  console.log(label, out.join(" "));
}

async function render(label: string, stereo: boolean,
  setup: (ctx: OfflineAudioContext, panner: PannerNode) => void): Promise<void> {
  const ctx = new OfflineAudioContext(2, 2048, 16000);
  const panner = new PannerNode(ctx, { channelCount: stereo ? 2 : 1, channelCountMode: "explicit" });
  const merger = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
  const a = new OscillatorNode(ctx, { frequency: 330, type: "sawtooth" });
  const b = new OscillatorNode(ctx, { frequency: 520 });
  a.connect(merger, 0, 0);
  b.connect(merger, 0, 1);
  a.start();
  b.start();
  setup(ctx, panner);
  merger.connect(panner).connect(ctx.destination);
  const out = await ctx.startRendering();
  dump(`${label}[0]`, out.getChannelData(0), 3, 173);
  dump(`${label}[1]`, out.getChannelData(1), 3, 173);
}

async function main(): Promise<void> {
  const places: [number, number, number][] = [[1, 0, 0], [-3, 1, -2], [0, 2, 5], [2, -1, 0.5], [0, 0, 0]];
  for (const [x, y, z] of places) {
    await render(`mono ${x},${y},${z}`, false, (_ctx, p) => {
      p.positionX.value = x;
      p.positionY.value = y;
      p.positionZ.value = z;
    });
    await render(`stereo ${x},${y},${z}`, true, (_ctx, p) => {
      p.positionX.value = x;
      p.positionY.value = y;
      p.positionZ.value = z;
    });
  }
  for (const model of ["linear", "inverse", "exponential"] as const) {
    await render(model, false, (_ctx, p) => {
      p.distanceModel = model;
      p.refDistance = 2;
      p.maxDistance = 40;
      p.rolloffFactor = 1.5;
      p.positionX.value = 12;
      p.positionZ.value = -3;
    });
  }
  await render("cone", false, (_ctx, p) => {
    p.positionZ.value = -4;
    p.orientationX.value = 0.3;
    p.orientationZ.value = 1;
    p.coneInnerAngle = 40;
    p.coneOuterAngle = 160;
    p.coneOuterGain = 0.2;
  });
  await render("moving", true, (_ctx, p) => {
    p.positionX.setValueAtTime(-5, 0);
    p.positionX.linearRampToValueAtTime(5, 0.12);
    p.positionZ.value = -1;
  });
  await render("listener", false, (ctx, p) => {
    p.positionX.value = 1;
    p.positionZ.value = -2;
    ctx.listener.forwardX.setValueAtTime(0, 0);
    ctx.listener.forwardX.linearRampToValueAtTime(1, 0.1);
    ctx.listener.positionY.value = 0.5;
  });
  await render("set", false, (ctx, p) => {
    p.setPosition(3, 0, 1);
    p.setOrientation(0, 0, -1);
    ctx.listener.setOrientation(0, 0, -1, 0, 1, 0);
  });

  const ctx = new OfflineAudioContext(1, 128, 16000);
  const node = ctx.createPanner();
  console.log("defaults", node.panningModel, node.distanceModel, node.refDistance, node.maxDistance, node.rolloffFactor,
    node.coneInnerAngle, node.coneOuterAngle, node.coneOuterGain, node.channelCount, node.channelCountMode);
  console.log("params", node.orientationX.value, node.positionX.automationRate, ctx.listener.forwardZ.value, ctx.listener.upY.value);
  for (const attempt of [
    () => { node.refDistance = -1; },
    () => { node.maxDistance = 0; },
    () => { node.rolloffFactor = -0.5; },
    () => { node.coneOuterGain = 1.5; },
    () => { node.channelCount = 3; },
    () => { node.channelCountMode = "max"; },
  ]) {
    try {
      attempt();
      console.log("allowed");
    } catch (e) {
      console.log("threw", (e as Error).name);
    }
  }
  console.log("panner: ok");
}

void main();
