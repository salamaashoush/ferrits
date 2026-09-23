// The Web Audio API as globals, which is how a page has it.
//
// The standard puts every interface on the global object and gives no module
// to import them from. This file is a dependency of a program only where one
// of these names is unresolved in it, so a program that never writes
// `AudioContext` links none of the engine. `tsllvm:audio` is the same surface
// under a specifier, one implementation spelt twice.

export {
  AnalyserNode,
  AudioBuffer,
  AudioBufferSourceNode,
  AudioContext,
  AudioDestinationNode,
  AudioListener,
  AudioNode,
  AudioParam,
  AudioParamMap,
  AudioPlaybackStats,
  AudioWorklet,
  AudioWorkletNode,
  AudioProcessingEvent,
  AudioScheduledSourceNode,
  AudioSinkInfo,
  BaseAudioContext,
  BiquadFilterNode,
  ChannelMergerNode,
  ChannelSplitterNode,
  ConstantSourceNode,
  ConvolverNode,
  DelayNode,
  DynamicsCompressorNode,
  GainNode,
  IIRFilterNode,
  OfflineAudioCompletionEvent,
  OfflineAudioContext,
  OscillatorNode,
  PannerNode,
  PeriodicWave,
  ScriptProcessorNode,
  StereoPannerNode,
  WaveShaperNode,
} from "tsllvm:audio";

export type { AudioWorkletNodeOptions } from "tsllvm:audio";
