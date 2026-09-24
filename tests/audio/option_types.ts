// The dictionaries and enumerations the standard names, which a page has as
// global types beside the interfaces: a program annotating with them reaches
// the same package a program naming `AudioContext` does.

const offline: OfflineAudioContextOptions = { numberOfChannels: 2, length: 256, sampleRate: 22050 };
const ctx = new OfflineAudioContext(offline);
const state: AudioContextState = ctx.state;
const kind: OscillatorType = "square";
const oscillator: OscillatorOptions = { type: kind, frequency: 330 };
const gain: GainOptions = { gain: 0.25, channelCountMode: "explicit" };
const filter: BiquadFilterOptions = { type: "lowpass" satisfies BiquadFilterType, Q: 2 };
const mode: ChannelCountMode = "clamped-max";
const interpretation: ChannelInterpretation = "discrete";
const rate: AutomationRate = "k-rate";
const panning: PanningModelType = "equalpower";
const distance: DistanceModelType = "linear";
const oversample: OverSampleType = "4x";
const node: AudioNodeOptions = { channelCount: 1, channelCountMode: mode, channelInterpretation: interpretation };
const buffer: AudioBufferOptions = { length: 64, sampleRate: 22050, numberOfChannels: 1 };

const osc = new OscillatorNode(ctx, oscillator);
const amp = new GainNode(ctx, gain);
const biquad = new BiquadFilterNode(ctx, filter);
const shaper = new WaveShaperNode(ctx, { oversample });
const panner = new PannerNode(ctx, { panningModel: panning, distanceModel: distance });
const mixer = new GainNode(ctx, node);
amp.gain.automationRate = rate;
osc.connect(biquad).connect(shaper).connect(amp).connect(panner).connect(ctx.destination);
osc.start();
console.log(state, osc.type, amp.gain.value, amp.channelCountMode, biquad.type, biquad.Q.value);
console.log(shaper.oversample, panner.panningModel, panner.distanceModel, amp.gain.automationRate);
console.log(mixer.channelCount, mixer.channelCountMode, mixer.channelInterpretation);
console.log(new AudioBuffer(buffer).length);
const rendered = await ctx.startRendering();
let sum = 0;
for (const v of rendered.getChannelData(0)) sum += Math.abs(v);
console.log(rendered.numberOfChannels, rendered.length, sum.toFixed(4));
console.log("option types: ok");
