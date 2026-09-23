// AnalyserNode: the time-domain data as written, the spectrum of two tones
// at two FFT sizes with and without smoothing, the byte scales, a stereo
// input mixed down to one channel, the pass-through, and the checks on each
// setting.
// tolerance: 1e-4

function show(label: string, values: number[], from: number, step: number): void {
  const out: string[] = [];
  for (let i = from; i < values.length; i += step) out.push(values[i]!.toPrecision(6));
  console.log(label, out.join(" "));
}

async function main(): Promise<void> {
  // Noise under a sawtooth, so every bin holds signal well above the float
  // transform's own rounding, which is where two FFTs part ways.
  const ctx = new OfflineAudioContext(2, 8192, 16000);
  const noise = ctx.createBuffer(1, 8192, 16000);
  const samples = noise.getChannelData(0);
  let seed = 11;
  for (let i = 0; i < samples.length; i++) {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    samples[i] = (seed / 1073741824 - 1) * 0.3;
  }
  const merger = new ChannelMergerNode(ctx, { numberOfInputs: 2 });
  const low = new AudioBufferSourceNode(ctx, { buffer: noise });
  const high = new OscillatorNode(ctx, { frequency: 437, type: "sawtooth" });
  const quiet = new GainNode(ctx, { gain: 0.5 });
  low.connect(merger, 0, 0);
  high.connect(quiet).connect(merger, 0, 1);
  const analyser = new AnalyserNode(ctx, { fftSize: 512, smoothingTimeConstant: 0 });
  merger.connect(analyser).connect(ctx.destination);
  low.start();
  high.start();

  const time = new Float32Array(512);
  const spectrum = new Float32Array(analyser.frequencyBinCount);
  const bytes = new Uint8Array(analyser.frequencyBinCount);
  const timeBytes = new Uint8Array(64);
  void ctx.suspend(2048 / 16000).then(() => {
    analyser.getFloatTimeDomainData(time);
    show("time", Array.from(time), 3, 37);
    analyser.getByteTimeDomainData(timeBytes);
    show("time bytes", Array.from(timeBytes), 0, 5);
    analyser.getFloatFrequencyData(spectrum);
    show("spectrum", Array.from(spectrum), 0, 4);
    analyser.getByteFrequencyData(bytes);
    show("bytes", Array.from(bytes), 0, 4);
    analyser.smoothingTimeConstant = 0.5;
    analyser.minDecibels = -80;
    analyser.maxDecibels = -10;
    void ctx.resume();
  });
  void ctx.suspend(4096 / 16000).then(() => {
    analyser.getFloatFrequencyData(spectrum);
    show("smoothed", Array.from(spectrum), 1, 4);
    analyser.getByteFrequencyData(bytes);
    show("rescaled", Array.from(bytes), 1, 4);
    analyser.fftSize = 2048;
    const wide = new Float32Array(analyser.frequencyBinCount);
    analyser.getFloatFrequencyData(wide);
    show("wide", Array.from(wide), 0, 37);
    void ctx.resume();
  });
  const out = await ctx.startRendering();
  show("through[0]", Array.from(out.getChannelData(0)), 5, 613);
  show("through[1]", Array.from(out.getChannelData(1)), 5, 613);

  console.log("defaults", new AnalyserNode(ctx).fftSize, analyser.frequencyBinCount, new AnalyserNode(ctx).smoothingTimeConstant,
    new AnalyserNode(ctx).minDecibels, new AnalyserNode(ctx).maxDecibels);
  for (const attempt of [
    () => { analyser.fftSize = 1000; },
    () => { analyser.fftSize = 16; },
    () => { analyser.fftSize = 65536; },
    () => { analyser.minDecibels = 0; },
    () => { analyser.maxDecibels = -90; },
    () => { analyser.smoothingTimeConstant = 1.5; },
    () => { new AnalyserNode(ctx, { minDecibels: -20, maxDecibels: -40 }); },
  ]) {
    try {
      attempt();
      console.log("allowed");
    } catch (e) {
      console.log("threw", (e as DOMException).name);
    }
  }
  console.log("settings", analyser.fftSize, analyser.minDecibels, analyser.maxDecibels, analyser.smoothingTimeConstant);
  console.log("analyser: ok");
}

void main();
