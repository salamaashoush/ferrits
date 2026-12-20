// The Web Audio API, over the engine in `runtime/audio*.c`.
//
// Every class here is the standard's interface and holds one `AudioValue`:
// the synchronous half of each method is here and in the helper it calls,
// which validates and throws exactly where the standard says to; the
// asynchronous half is a control message the render thread takes at the top
// of its next quantum. What comes back, a source ending, a promise settling,
// an offline render finishing, arrives through one dispatcher that closes
// over nothing, so no context is kept alive by the engine's own callbacks.
// `docs/design/audio.md` is the design.

import * as raw from "ferrits:audio/raw";
import { fileURLToPath } from "node:url";
import { MediaStream, MediaStreamTrack, type AudioTrackSink } from "ferrits:media/stream";

export type AudioContextState = "suspended" | "running" | "closed" | "interrupted";
export type AudioContextLatencyCategory = "balanced" | "interactive" | "playback";
export type AudioContextRenderSizeCategory = "default" | "hardware";
export type AudioSinkType = "none";
export type ChannelCountMode = "max" | "clamped-max" | "explicit";
export type ChannelInterpretation = "speakers" | "discrete";
export type AutomationRate = "a-rate" | "k-rate";
export type OscillatorType = "sine" | "square" | "sawtooth" | "triangle" | "custom";
export type BiquadFilterType =
  | "lowpass" | "highpass" | "bandpass" | "lowshelf" | "highshelf" | "peaking" | "notch" | "allpass";

export interface AudioSinkOptions {
  type: AudioSinkType;
}

export interface AudioContextOptions {
  latencyHint?: AudioContextLatencyCategory | number;
  sampleRate?: number;
  sinkId?: string | AudioSinkOptions;
  renderSizeHint?: AudioContextRenderSizeCategory | number;
}

export interface OfflineAudioContextOptions {
  numberOfChannels?: number;
  length?: number | null;
  sampleRate: number;
  renderSizeHint?: AudioContextRenderSizeCategory | number;
}

export interface AudioTimestamp {
  contextTime: number;
  performanceTime: number;
}

export interface AudioBufferOptions {
  numberOfChannels?: number;
  length: number;
  sampleRate: number;
}

export interface AudioNodeOptions {
  channelCount?: number;
  channelCountMode?: ChannelCountMode;
  channelInterpretation?: ChannelInterpretation;
}

export interface GainOptions extends AudioNodeOptions {
  gain?: number;
}

export interface ConstantSourceOptions {
  offset?: number;
}

export interface OscillatorOptions extends AudioNodeOptions {
  type?: OscillatorType;
  frequency?: number;
  detune?: number;
  periodicWave?: PeriodicWave;
}

export interface AudioBufferSourceOptions {
  buffer?: AudioBuffer | null;
  detune?: number;
  loop?: boolean;
  loopEnd?: number;
  loopStart?: number;
  playbackRate?: number;
}

export interface PeriodicWaveConstraints {
  disableNormalization?: boolean;
}

export interface PeriodicWaveOptions extends PeriodicWaveConstraints {
  real?: number[] | Float32Array;
  imag?: number[] | Float32Array;
}

export interface BiquadFilterOptions extends AudioNodeOptions {
  type?: BiquadFilterType;
  Q?: number;
  detune?: number;
  frequency?: number;
  gain?: number;
}

export interface IIRFilterOptions extends AudioNodeOptions {
  feedforward: number[];
  feedback: number[];
}

export interface DelayOptions extends AudioNodeOptions {
  maxDelayTime?: number;
  delayTime?: number;
}

export type OverSampleType = "none" | "2x" | "4x";

export type PanningModelType = "equalpower" | "HRTF";
export type DistanceModelType = "linear" | "inverse" | "exponential";

export interface PannerOptions extends AudioNodeOptions {
  panningModel?: PanningModelType;
  distanceModel?: DistanceModelType;
  positionX?: number;
  positionY?: number;
  positionZ?: number;
  orientationX?: number;
  orientationY?: number;
  orientationZ?: number;
  refDistance?: number;
  maxDistance?: number;
  rolloffFactor?: number;
  coneInnerAngle?: number;
  coneOuterAngle?: number;
  coneOuterGain?: number;
}

export interface AudioProcessingEventInit extends EventInit {
  playbackTime: number;
  inputBuffer: AudioBuffer;
  outputBuffer: AudioBuffer;
}

export interface ConvolverOptions extends AudioNodeOptions {
  buffer?: AudioBuffer | null;
  disableNormalization?: boolean;
}

export interface AnalyserOptions extends AudioNodeOptions {
  fftSize?: number;
  maxDecibels?: number;
  minDecibels?: number;
  smoothingTimeConstant?: number;
}

export interface DynamicsCompressorOptions extends AudioNodeOptions {
  attack?: number;
  knee?: number;
  ratio?: number;
  release?: number;
  threshold?: number;
}

export interface WaveShaperOptions extends AudioNodeOptions {
  curve?: number[] | Float32Array;
  oversample?: OverSampleType;
}

export interface StereoPannerOptions extends AudioNodeOptions {
  pan?: number;
}

export interface ChannelSplitterOptions extends AudioNodeOptions {
  numberOfOutputs?: number;
}

export interface ChannelMergerOptions extends AudioNodeOptions {
  numberOfInputs?: number;
}

export interface OfflineAudioCompletionEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  renderedBuffer: AudioBuffer;
}

// ---- WebIDL's conversions -----------------------------------------------------------

function finite(value: number, what: string): number {
  if (!Number.isFinite(value)) throw new TypeError(`The provided ${what} value is non-finite.`);
  return value;
}

// `unsigned long`: truncated and taken modulo 2^32, which is what a page's
// bindings do with a negative or fractional number before the method sees it.
function uint32(value: number): number {
  if (!Number.isFinite(value)) return 0;
  const n = Math.trunc(value) % 4294967296;
  return n < 0 ? n + 4294967296 : n;
}

function floats(values: number[] | Float32Array, what: string): Float32Array {
  if (values instanceof Float32Array) {
    for (let i = 0; i < values.length; i++) finite(values[i] ?? 0, what);
    return values;
  }
  const out = new Float32Array(values.length);
  for (let i = 0; i < values.length; i++) out[i] = finite(values[i] ?? 0, what);
  return out;
}

function doubles(values: number[], what: string): Float64Array {
  const out = new Float64Array(values.length);
  for (let i = 0; i < values.length; i++) out[i] = finite(values[i] ?? 0, what);
  return out;
}

function domException(name: string, message: string): DOMException {
  return new DOMException(message, name);
}

// ---- the engine's events ------------------------------------------------------------

const EVENT_ENDED = 1;
const EVENT_REQUEST = 3;
const EVENT_RENDERED = 4;
const EVENT_SUSPENDED = 5;
const EVENT_DECODED = 6;
const EVENT_AUDIOPROCESS = 7;
const EVENT_WORKLET = 8;
const EVENT_PROCESSORERROR = 9;
const EVENT_REGISTERED = 10;
const EVENT_PROCESSORDONE = 11;


const STATE_SUSPENDED = 0;
const STATE_RUNNING = 1;
const STATE_CLOSED = 2;

const STATES: AudioContextState[] = ["suspended", "running", "closed", "interrupted"];

// Every context with something still to hear from the render thread: a
// running realtime one, an offline one rendering, one with a promise pending.
// Held here so the program may drop its own reference and still hear back.
const live = new Map<number, BaseAudioContext>();
const received = new Float64Array(5);
let listening = false;

function dispatch(): void {
  while (raw.next(received)) {
    const context = live.get(received[1] ?? 0);
    if (context === undefined) continue;
    context._flushStates();
    context._event(received[0] ?? 0, received[2] ?? 0, received[3] ?? 0, received[4] ?? 0);
  }
}

function listen(context: BaseAudioContext): void {
  if (!listening) {
    raw.dispatcher(dispatch);
    listening = true;
  }
  live.set(context._id, context);
}

// The node types `runtime/audio.h` numbers.
const NODE_GAIN = 2;
const NODE_OSCILLATOR = 3;
const NODE_CONSTANT = 4;
const NODE_BUFFER_SOURCE = 5;
const NODE_BIQUAD = 6;
const NODE_DELAY = 8;
const NODE_STEREO_PANNER = 9;
const NODE_SPLITTER = 11;
const NODE_MERGER = 12;
const NODE_WAVESHAPER = 13;
const NODE_COMPRESSOR = 14;
const NODE_PANNER = 10;
const NODE_CONVOLVER = 15;
const NODE_ANALYSER = 16;
const NODE_SCRIPT = 17;

const MODES: ChannelCountMode[] = ["max", "clamped-max", "explicit"];
const INTERPRETATIONS: ChannelInterpretation[] = ["speakers", "discrete"];

// ---- AudioBuffer -------------------------------------------------------------------------

// The samples are shared with every node playing them, as Chrome shares
// them, rather than acquired the way the standard describes: an array the
// program had from `getChannelData` stays attached after `start()`, and a
// write to it is heard. Programs written against the page do both.
export class AudioBuffer {
  readonly _data: AudioValue;
  readonly _length: number;
  readonly _rate: number;
  readonly _channels: number;
  _arrays: (Float32Array | null)[];

  // `data` is samples the engine made, which an offline render and a decode
  // answer; a program's own buffer starts silent.
  constructor(options: AudioBufferOptions, data?: AudioValue) {
    if (data !== undefined) {
      this._data = data;
      this._length = raw.dataLength(data);
      this._rate = raw.dataRate(data);
      this._channels = raw.dataChannels(data);
    } else {
      const channels = options.numberOfChannels === undefined ? 1 : uint32(options.numberOfChannels);
      const length = uint32(options.length);
      const rate = finite(options.sampleRate, "float");
      this._data = raw.dataNew(channels, length, rate);
      this._length = length;
      this._rate = Math.fround(rate);
      this._channels = channels;
    }
    const channels = this._channels;
    this._arrays = [];
    for (let c = 0; c < channels; c++) this._arrays.push(null);
  }

  get sampleRate(): number { return this._rate; }
  get length(): number { return this._length; }
  get duration(): number { return this._length / this._rate; }
  get numberOfChannels(): number { return this._channels; }

  getChannelData(channel: number): Float32Array {
    const c = uint32(channel);
    if (c >= this._channels) {
      throw domException("IndexSizeError", `channel index (${c}) exceeds number of channels (${this._channels})`);
    }
    const held = this._arrays[c];
    if (held !== undefined && held !== null) return held;
    const array = raw.dataChannel(this._data, c);
    this._arrays[c] = array;
    return array;
  }

  copyFromChannel(destination: Float32Array, channelNumber: number, bufferOffset: number = 0): void {
    const c = uint32(channelNumber);
    if (c >= this._channels) {
      throw domException("IndexSizeError", `channel number (${c}) exceeds number of channels (${this._channels})`);
    }
    raw.dataCopyFrom(this._data, destination, c, uint32(bufferOffset));
  }

  copyToChannel(source: Float32Array, channelNumber: number, bufferOffset: number = 0): void {
    const c = uint32(channelNumber);
    if (c >= this._channels) {
      throw domException("IndexSizeError", `channel number (${c}) exceeds number of channels (${this._channels})`);
    }
    raw.dataCopyTo(this._data, source, c, uint32(bufferOffset));
  }
}

// ---- AudioParam ------------------------------------------------------------------------------

export class AudioParam {
  readonly _handle: AudioValue;

  constructor(handle: AudioValue) {
    this._handle = handle;
  }

  get value(): number { return raw.paramValue(this._handle); }
  set value(value: number) { raw.paramSetValue(this._handle, finite(value, "float")); }

  get automationRate(): AutomationRate { return raw.paramRate(this._handle) === 0 ? "a-rate" : "k-rate"; }
  set automationRate(rate: AutomationRate) { raw.paramSetRate(this._handle, rate === "a-rate" ? 0 : 1); }

  get defaultValue(): number { return raw.paramDefault(this._handle); }
  get minValue(): number { return raw.paramMin(this._handle); }
  get maxValue(): number { return raw.paramMax(this._handle); }

  setValueAtTime(value: number, startTime: number): AudioParam {
    raw.paramSetValueAt(this._handle, finite(value, "float"), finite(startTime, "double"));
    return this;
  }

  linearRampToValueAtTime(value: number, endTime: number): AudioParam {
    raw.paramRamp(this._handle, finite(value, "float"), finite(endTime, "double"), false);
    return this;
  }

  exponentialRampToValueAtTime(value: number, endTime: number): AudioParam {
    raw.paramRamp(this._handle, finite(value, "float"), finite(endTime, "double"), true);
    return this;
  }

  setTargetAtTime(target: number, startTime: number, timeConstant: number): AudioParam {
    raw.paramTarget(this._handle, finite(target, "float"), finite(startTime, "double"),
      finite(timeConstant, "float"));
    return this;
  }

  setValueCurveAtTime(values: number[] | Float32Array, startTime: number, duration: number): AudioParam {
    const curve = floats(values, "float");
    raw.paramCurve(this._handle, curve, finite(startTime, "double"), finite(duration, "double"));
    return this;
  }

  cancelScheduledValues(cancelTime: number): AudioParam {
    raw.paramCancel(this._handle, finite(cancelTime, "double"));
    return this;
  }

  cancelAndHoldAtTime(cancelTime: number): AudioParam {
    raw.paramHold(this._handle, finite(cancelTime, "double"));
    return this;
  }
}

function paramOf(node: AudioValue, index: number): AudioParam {
  return new AudioParam(raw.nodeParam(node, index));
}

// ---- AudioNode --------------------------------------------------------------------------------

export class AudioNode extends EventTarget {
  readonly _handle: AudioValue;
  readonly _context: BaseAudioContext;
  _channelCount = 2;
  _channelCountMode: ChannelCountMode = "max";
  _channelInterpretation: ChannelInterpretation = "speakers";

  constructor(context: BaseAudioContext, handle: AudioValue) {
    super();
    this._context = context;
    this._handle = handle;
  }

  get context(): BaseAudioContext { return this._context; }
  get numberOfInputs(): number { return raw.nodeInputs(this._handle); }
  get numberOfOutputs(): number { return raw.nodeOutputs(this._handle); }

  get channelCount(): number { return this._channelCount; }
  set channelCount(value: number) {
    const count = uint32(value);
    this._checkChannelCount(count);
    this._channelCount = count;
    this._sendChannels();
  }

  get channelCountMode(): ChannelCountMode { return this._channelCountMode; }
  set channelCountMode(mode: ChannelCountMode) {
    this._checkChannelCountMode(mode);
    this._channelCountMode = mode;
    this._sendChannels();
  }

  get channelInterpretation(): ChannelInterpretation { return this._channelInterpretation; }
  set channelInterpretation(interpretation: ChannelInterpretation) {
    this._checkChannelInterpretation(interpretation);
    this._channelInterpretation = interpretation;
    this._sendChannels();
  }

  // What a node type allows; the base allows the standard's whole range.
  _checkChannelCount(count: number): void {
    if (count === 0 || count > 32) {
      throw domException("NotSupportedError", `The channel count provided (${count}) is outside the range [1, 32].`);
    }
  }
  _checkChannelCountMode(mode: ChannelCountMode): void { void mode; }
  _checkChannelInterpretation(interpretation: ChannelInterpretation): void { void interpretation; }

  _sendChannels(): void {
    raw.nodeChannels(this._handle, this._channelCount, MODES.indexOf(this._channelCountMode),
      INTERPRETATIONS.indexOf(this._channelInterpretation));
  }

  // The options every node takes, applied through the setters so each is
  // validated as an assignment would be.
  _applyOptions(options: AudioNodeOptions | undefined, count: number, mode: ChannelCountMode,
      interpretation: ChannelInterpretation): void {
    this._channelCount = count;
    this._channelCountMode = mode;
    this._channelInterpretation = interpretation;
    if (options !== undefined) {
      if (options.channelCount !== undefined) {
        const c = uint32(options.channelCount);
        this._checkChannelCount(c);
        this._channelCount = c;
      }
      if (options.channelCountMode !== undefined) {
        this._checkChannelCountMode(options.channelCountMode);
        this._channelCountMode = options.channelCountMode;
      }
      if (options.channelInterpretation !== undefined) {
        this._checkChannelInterpretation(options.channelInterpretation);
        this._channelInterpretation = options.channelInterpretation;
      }
    }
    this._sendChannels();
  }

  connect(destinationNode: AudioNode, output?: number, input?: number): AudioNode;
  connect(destinationParam: AudioParam, output?: number): void;
  connect(destination: AudioNode | AudioParam, output: number = 0, input: number = 0): AudioNode | undefined {
    if (destination instanceof AudioParam) {
      raw.connectParam(this._handle, destination._handle, uint32(output));
      return undefined;
    }
    raw.connect(this._handle, destination._handle, uint32(output), uint32(input));
    return destination;
  }

  disconnect(): void;
  disconnect(output: number): void;
  disconnect(destinationNode: AudioNode, output?: number, input?: number): void;
  disconnect(destinationParam: AudioParam, output?: number): void;
  disconnect(destinationOrOutput?: AudioNode | AudioParam | number, output?: number, input?: number): void {
    if (destinationOrOutput === undefined) {
      raw.disconnect(this._handle, null, -1, -1);
    } else if (typeof destinationOrOutput === "number") {
      raw.disconnect(this._handle, null, uint32(destinationOrOutput), -1);
    } else {
      raw.disconnect(this._handle, destinationOrOutput._handle,
        output === undefined ? -1 : uint32(output), input === undefined ? -1 : uint32(input));
    }
  }
}

// ---- AudioScheduledSourceNode -------------------------------------------------------------

export class AudioScheduledSourceNode extends AudioNode {
  _onended: ((event: Event) => void) | null = null;
  _onendedListening = false;

  get onended(): ((event: Event) => void) | null { return this._onended; }
  set onended(handler: ((event: Event) => void) | null) {
    this._onended = handler;
    if (handler !== null && !this._onendedListening) {
      this._onendedListening = true;
      this.addEventListener("ended", (event: Event) => {
        const current = this._onended;
        if (current !== null) current(event);
      });
    }
  }

  start(when: number = 0): void {
    this._start(finite(when, "double"), 0, 0, false, false);
  }

  _start(when: number, offset: number, duration: number, grain: boolean, durationGiven: boolean): void {
    raw.nodeStart(this._handle, when, offset, duration, grain, durationGiven);
    // Held by the context until it ends, so `ended` reaches a node the
    // program no longer holds.
    this._context._sources.set(raw.nodeId(this._handle), this);
    listen(this._context);
  }

  stop(when: number = 0): void {
    raw.nodeStop(this._handle, finite(when, "double"));
  }
}

// ---- AudioDestinationNode --------------------------------------------------------------------

export class AudioDestinationNode extends AudioNode {
  readonly _max: number;

  constructor(context: BaseAudioContext, handle: AudioValue, channels: number, max: number) {
    super(context, handle);
    this._max = max;
    this._channelCount = channels;
    this._channelCountMode = "explicit";
  }

  get maxChannelCount(): number { return this._max; }

  // An offline destination takes any count the engine carries and up-mixes
  // into the rendered buffer, which is Chrome's answer; the standard's
  // `InvalidStateError` for it is one the page does not throw.
  _checkChannelCount(count: number): void {
    if (this._context instanceof OfflineAudioContext) {
      super._checkChannelCount(count);
      return;
    }
    if (count === 0 || count > this._max) {
      throw domException("IndexSizeError", `The channel count provided (${count}) is outside the range [1, ${this._max}].`);
    }
  }
}

// ---- AudioListener ----------------------------------------------------------------------------

export class AudioListener {
  readonly _handle: AudioValue;
  readonly _context: AudioValue;
  readonly positionX: AudioParam;
  readonly positionY: AudioParam;
  readonly positionZ: AudioParam;
  readonly forwardX: AudioParam;
  readonly forwardY: AudioParam;
  readonly forwardZ: AudioParam;
  readonly upX: AudioParam;
  readonly upY: AudioParam;
  readonly upZ: AudioParam;

  constructor(handle: AudioValue, context: AudioValue) {
    this._handle = handle;
    this._context = context;
    this.positionX = paramOf(handle, 0);
    this.positionY = paramOf(handle, 1);
    this.positionZ = paramOf(handle, 2);
    this.forwardX = paramOf(handle, 3);
    this.forwardY = paramOf(handle, 4);
    this.forwardZ = paramOf(handle, 5);
    this.upX = paramOf(handle, 6);
    this.upY = paramOf(handle, 7);
    this.upZ = paramOf(handle, 8);
  }

  // Both are the parameters set at the current time, which is what Chrome
  // does: the value each reads back changes once the render thread has run.
  setPosition(x: number, y: number, z: number): void {
    const now = raw.contextTime(this._context);
    this.positionX.setValueAtTime(x, now);
    this.positionY.setValueAtTime(y, now);
    this.positionZ.setValueAtTime(z, now);
  }

  setOrientation(x: number, y: number, z: number, xUp: number, yUp: number, zUp: number): void {
    const now = raw.contextTime(this._context);
    this.forwardX.setValueAtTime(x, now);
    this.forwardY.setValueAtTime(y, now);
    this.forwardZ.setValueAtTime(z, now);
    this.upX.setValueAtTime(xUp, now);
    this.upY.setValueAtTime(yUp, now);
    this.upZ.setValueAtTime(zUp, now);
  }
}

// ---- GainNode ---------------------------------------------------------------------------------

export class GainNode extends AudioNode {
  readonly gain: AudioParam;

  constructor(context: BaseAudioContext, options: GainOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_GAIN, 0, 0, 0));
    this.gain = paramOf(this._handle, 0);
    if (options.gain !== undefined) raw.paramInitValue(this.gain._handle, finite(options.gain, "float"));
    this._applyOptions(options, 2, "max", "speakers");
  }
}

// ---- ConstantSourceNode --------------------------------------------------------------------------

export class ConstantSourceNode extends AudioScheduledSourceNode {
  readonly offset: AudioParam;

  constructor(context: BaseAudioContext, options: ConstantSourceOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_CONSTANT, 0, 0, 0));
    this.offset = paramOf(this._handle, 0);
    if (options.offset !== undefined) raw.paramInitValue(this.offset._handle, finite(options.offset, "float"));
    this._applyOptions(undefined, 2, "max", "speakers");
  }
}

// ---- PeriodicWave -----------------------------------------------------------------------------------

export class PeriodicWave {
  readonly _handle: AudioValue;

  constructor(context: BaseAudioContext, options: PeriodicWaveOptions = {}) {
    let real: Float32Array;
    let imag: Float32Array;
    if (options.real !== undefined) {
      real = floats(options.real, "float");
      imag = options.imag !== undefined ? floats(options.imag, "float") : new Float32Array(real.length);
    } else if (options.imag !== undefined) {
      imag = floats(options.imag, "float");
      real = new Float32Array(imag.length);
    } else {
      real = new Float32Array(2);
      imag = new Float32Array(2);
      imag[1] = 1;
    }
    this._handle = raw.waveNew(context.sampleRate, real, imag, options.disableNormalization !== true);
  }
}

// ---- OscillatorNode ---------------------------------------------------------------------------------

const SHAPES: OscillatorType[] = ["sine", "square", "sawtooth", "triangle"];

export class OscillatorNode extends AudioScheduledSourceNode {
  readonly frequency: AudioParam;
  readonly detune: AudioParam;
  _type: OscillatorType = "sine";

  constructor(context: BaseAudioContext, options: OscillatorOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_OSCILLATOR, 0, 0, 0));
    this.frequency = paramOf(this._handle, 0);
    this.detune = paramOf(this._handle, 1);
    const type = options.type ?? "sine";
    if (options.periodicWave !== undefined) {
      this.setPeriodicWave(options.periodicWave);
    } else {
      if (type === "custom") {
        throw domException("InvalidStateError", "A PeriodicWave must be specified if the type is set to \"custom\"");
      }
      this.type = type;
    }
    if (options.frequency !== undefined) raw.paramInitValue(this.frequency._handle, finite(options.frequency, "float"));
    if (options.detune !== undefined) raw.paramInitValue(this.detune._handle, finite(options.detune, "float"));
    this._applyOptions(options, 2, "max", "speakers");
  }

  get type(): OscillatorType { return this._type; }
  set type(type: OscillatorType) {
    if (type === "custom") {
      throw domException("InvalidStateError", "'type' cannot be set directly to 'custom'.  Use setPeriodicWave() to create a custom Oscillator type.");
    }
    const shape = SHAPES.indexOf(type);
    if (shape < 0) return;
    raw.oscillatorType(this._handle, shape);
    this._type = type;
  }

  setPeriodicWave(periodicWave: PeriodicWave): void {
    raw.oscillatorWave(this._handle, periodicWave._handle);
    this._type = "custom";
  }
}

// ---- AudioBufferSourceNode ----------------------------------------------------------------------------

export class AudioBufferSourceNode extends AudioScheduledSourceNode {
  readonly playbackRate: AudioParam;
  readonly detune: AudioParam;
  _buffer: AudioBuffer | null = null;
  _bufferSet = false;
  _started = false;
  _loop = false;
  _loopStart = 0;
  _loopEnd = 0;

  constructor(context: BaseAudioContext, options: AudioBufferSourceOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_BUFFER_SOURCE, 0, 0, 0));
    this.playbackRate = paramOf(this._handle, 0);
    this.detune = paramOf(this._handle, 1);
    if (options.buffer !== undefined && options.buffer !== null) this.buffer = options.buffer;
    if (options.detune !== undefined) raw.paramInitValue(this.detune._handle, finite(options.detune, "float"));
    if (options.playbackRate !== undefined) {
      raw.paramInitValue(this.playbackRate._handle, finite(options.playbackRate, "float"));
    }
    if (options.loop !== undefined) this.loop = options.loop;
    if (options.loopStart !== undefined) this.loopStart = options.loopStart;
    if (options.loopEnd !== undefined) this.loopEnd = options.loopEnd;
    this._applyOptions(undefined, 2, "max", "speakers");
  }

  get buffer(): AudioBuffer | null { return this._buffer; }
  set buffer(buffer: AudioBuffer | null) {
    if (buffer !== null && this._bufferSet) {
      throw domException("InvalidStateError", "Cannot set buffer to non-null after it has been already been set to a non-null buffer");
    }
    if (buffer !== null) this._bufferSet = true;
    this._buffer = buffer;
    // Set after `start()`, the content is acquired now; before it, at
    // `start()`.
    if (this._started) raw.sourceBuffer(this._handle, buffer === null ? null : buffer._data);
    else if (buffer === null) raw.sourceBuffer(this._handle, null);
  }

  get loop(): boolean { return this._loop; }
  set loop(loop: boolean) {
    this._loop = loop;
    raw.sourceLoop(this._handle, loop);
  }

  get loopStart(): number { return this._loopStart; }
  set loopStart(value: number) {
    this._loopStart = finite(value, "double");
    raw.sourceLoopStart(this._handle, this._loopStart);
  }

  get loopEnd(): number { return this._loopEnd; }
  set loopEnd(value: number) {
    this._loopEnd = finite(value, "double");
    raw.sourceLoopEnd(this._handle, this._loopEnd);
  }

  start(when: number = 0, offset?: number, duration?: number): void {
    const w = finite(when, "double");
    const o = offset === undefined ? 0 : finite(offset, "double");
    const d = duration === undefined ? 0 : finite(duration, "double");
    if (w < 0) throw new RangeError(`The start time provided (${w}) is less than the minimum bound (0).`);
    if (o < 0) throw new RangeError(`The offset provided (${o}) is less than the minimum bound (0).`);
    if (d < 0) throw new RangeError(`The duration provided (${d}) is less than the minimum bound (0).`);
    if (!this._started && this._buffer !== null) raw.sourceBuffer(this._handle, this._buffer._data);
    this._start(w, o, d, offset !== undefined, duration !== undefined);
    this._started = true;
  }
}

// ---- BiquadFilterNode ------------------------------------------------------------------------------------

const BIQUAD_TYPES: BiquadFilterType[] =
  ["lowpass", "highpass", "bandpass", "lowshelf", "highshelf", "peaking", "notch", "allpass"];

export class BiquadFilterNode extends AudioNode {
  readonly frequency: AudioParam;
  readonly detune: AudioParam;
  readonly Q: AudioParam;
  readonly gain: AudioParam;
  _type: BiquadFilterType = "lowpass";

  constructor(context: BaseAudioContext, options: BiquadFilterOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_BIQUAD, 0, 0, 0));
    this.frequency = paramOf(this._handle, 0);
    this.detune = paramOf(this._handle, 1);
    this.Q = paramOf(this._handle, 2);
    this.gain = paramOf(this._handle, 3);
    if (options.type !== undefined) this.type = options.type;
    if (options.frequency !== undefined) raw.paramInitValue(this.frequency._handle, finite(options.frequency, "float"));
    if (options.detune !== undefined) raw.paramInitValue(this.detune._handle, finite(options.detune, "float"));
    if (options.Q !== undefined) raw.paramInitValue(this.Q._handle, finite(options.Q, "float"));
    if (options.gain !== undefined) raw.paramInitValue(this.gain._handle, finite(options.gain, "float"));
    this._applyOptions(options, 2, "max", "speakers");
  }

  get type(): BiquadFilterType { return this._type; }
  set type(type: BiquadFilterType) {
    const index = BIQUAD_TYPES.indexOf(type);
    if (index < 0) return;
    this._type = type;
    raw.biquadType(this._handle, index);
  }

  getFrequencyResponse(frequencyHz: Float32Array, magResponse: Float32Array, phaseResponse: Float32Array): void {
    checkResponse(frequencyHz.length, magResponse, phaseResponse);
    raw.biquadResponse(this._handle, frequencyHz, magResponse, phaseResponse);
  }
}

// ---- IIRFilterNode ------------------------------------------------------------------------------------------

function checkResponse(n: number, magResponse: Float32Array, phaseResponse: Float32Array): void {
  if (magResponse.length !== n) {
    throw domException("InvalidAccessError", `The length of magResponse (${magResponse.length}) does not match the length of frequencyHz (${n}).`);
  }
  if (phaseResponse.length !== n) {
    throw domException("InvalidAccessError", `The length of phaseResponse (${phaseResponse.length}) does not match the length of frequencyHz (${n}).`);
  }
}

export class IIRFilterNode extends AudioNode {
  constructor(context: BaseAudioContext, options: IIRFilterOptions) {
    const feedforward = doubles(options.feedforward, "double");
    const feedback = doubles(options.feedback, "double");
    if (feedback.length < 1 || feedback.length > 20) {
      throw domException("NotSupportedError", `The number of feedback coefficients provided (${feedback.length}) is outside the range [1, 20].`);
    }
    if (feedforward.length < 1 || feedforward.length > 20) {
      throw domException("NotSupportedError", `The number of feedforward coefficients provided (${feedforward.length}) is outside the range [1, 20].`);
    }
    if (feedback[0] === 0) throw domException("InvalidStateError", "First feedback coefficient cannot be zero.");
    let any = false;
    for (let i = 0; i < feedforward.length; i++) if (feedforward[i] !== 0) any = true;
    if (!any) throw domException("InvalidStateError", "At least one feedforward coefficient must be non-zero.");
    super(context, raw.iirNew(context._handle, feedforward, feedback));
    this._applyOptions(options, 2, "max", "speakers");
  }

  getFrequencyResponse(frequencyHz: Float32Array, magResponse: Float32Array, phaseResponse: Float32Array): void {
    checkResponse(frequencyHz.length, magResponse, phaseResponse);
    raw.iirResponse(this._handle, frequencyHz, magResponse, phaseResponse);
  }
}

// ---- DelayNode -------------------------------------------------------------------------------------------

export class DelayNode extends AudioNode {
  readonly delayTime: AudioParam;

  constructor(context: BaseAudioContext, options: DelayOptions = {}) {
    const max = options.maxDelayTime === undefined ? 1 : finite(options.maxDelayTime, "double");
    if (!(max > 0 && max < 180)) {
      throw domException("NotSupportedError", `The max delay time provided (${max}) is outside the range (0, 180).`);
    }
    super(context, raw.nodeNew(context._handle, NODE_DELAY, max, 0, 0));
    this.delayTime = paramOf(this._handle, 0);
    if (options.delayTime !== undefined) {
      raw.paramInitValue(this.delayTime._handle, finite(options.delayTime, "double"));
    }
    this._applyOptions(options, 2, "max", "speakers");
  }
}

// ---- WaveShaperNode --------------------------------------------------------------------------------------

const OVERSAMPLE_TYPES: OverSampleType[] = ["none", "2x", "4x"];

// The curve is Chrome's copy: what a program set is copied in, and each read
// is a fresh copy out, so writing into either array changes nothing. An empty
// array is no curve, as `null` is.
export class WaveShaperNode extends AudioNode {
  _curve: Float32Array | null = null;
  _oversample: OverSampleType = "none";

  constructor(context: BaseAudioContext, options: WaveShaperOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_WAVESHAPER, 0, 0, 0));
    this._applyOptions(options, 2, "max", "speakers");
    if (options.curve !== undefined) this.curve = floats(options.curve, "float");
    if (options.oversample !== undefined) this.oversample = options.oversample;
  }

  get curve(): Float32Array | null {
    const curve = this._curve;
    return curve === null ? null : new Float32Array(curve);
  }
  set curve(curve: Float32Array | null) {
    if (curve !== null && curve.length === 1) {
      throw domException("InvalidAccessError", "The curve length provided (1) is less than the minimum bound (2).");
    }
    const copy = curve === null || curve.length === 0 ? null : new Float32Array(curve);
    this._curve = copy;
    raw.shaperCurve(this._handle, copy === null ? new Float32Array(0) : copy);
  }

  get oversample(): OverSampleType { return this._oversample; }
  set oversample(type: OverSampleType) {
    const index = OVERSAMPLE_TYPES.indexOf(type);
    if (index < 0) return;
    this._oversample = type;
    raw.shaperOversample(this._handle, index);
  }
}

// ---- ScriptProcessorNode --------------------------------------------------------------------------------

export class AudioProcessingEvent extends Event {
  readonly playbackTime: number;
  readonly inputBuffer: AudioBuffer;
  readonly outputBuffer: AudioBuffer;

  constructor(type: string, init: AudioProcessingEventInit) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.playbackTime = init.playbackTime;
    this.inputBuffer = init.inputBuffer;
    this.outputBuffer = init.outputBuffer;
  }
}

// Chrome's shape: the program sees one input and one output buffer that
// stay the same objects, the filled backing buffer copied into the one and
// the other copied out after the event, with the output zeroed before it.
export class ScriptProcessorNode extends AudioNode {
  readonly _size: number;
  readonly _inputs: number;
  readonly _input: AudioBuffer;
  readonly _output: AudioBuffer;
  _onaudioprocess: ((event: AudioProcessingEvent) => void) | null = null;
  _onaudioprocessListening = false;

  constructor(context: BaseAudioContext, size: number, inputs: number, outputs: number) {
    super(context, raw.nodeNew(context._handle, NODE_SCRIPT, size, inputs, outputs));
    this._size = size;
    this._inputs = inputs;
    const rate = context.sampleRate;
    this._input = new AudioBuffer({ numberOfChannels: inputs, length: size, sampleRate: rate });
    this._output = new AudioBuffer({ numberOfChannels: outputs, length: size, sampleRate: rate });
    this._channelCount = inputs;
    this._channelCountMode = "explicit";
    context._scripts.set(raw.nodeId(this._handle), this);
  }

  get bufferSize(): number { return this._size; }

  get onaudioprocess(): ((event: AudioProcessingEvent) => void) | null { return this._onaudioprocess; }
  set onaudioprocess(handler: ((event: AudioProcessingEvent) => void) | null) {
    this._onaudioprocess = handler;
    if (handler !== null && !this._onaudioprocessListening) {
      this._onaudioprocessListening = true;
      this.addEventListener("audioprocess", (event: Event) => {
        const current = this._onaudioprocess;
        if (current !== null) current(event as AudioProcessingEvent);
      });
    }
  }

  _process(buffer: number): void {
    raw.scriptBegin(this._handle, buffer, this._inputs > 0 ? this._input._data : null);
    for (let c = 0; c < this._output.numberOfChannels; c++) this._output.getChannelData(c).fill(0);
    const context = this._context;
    const playbackTime = (raw.contextFrame(context._handle) + this._size) / context.sampleRate;
    this.dispatchEvent(new AudioProcessingEvent("audioprocess", {
      playbackTime, inputBuffer: this._input, outputBuffer: this._output,
    }));
    raw.scriptEnd(this._handle, buffer, this._output._data);
  }

  _checkChannelCount(count: number): void {
    if (count !== this._channelCount) {
      throw domException("NotSupportedError", `channelCount cannot be changed from ${this._channelCount} to ${count}`);
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode === "max" || mode === "clamped-max") {
      throw domException("NotSupportedError", `channelCountMode cannot be changed from 'explicit' to '${mode}'`);
    }
  }
}

// ---- PannerNode -------------------------------------------------------------------------------------------

const PANNER_MODEL = 0;
const PANNER_DISTANCE_MODEL = 1;
const PANNER_REF = 2;
const PANNER_MAX = 3;
const PANNER_ROLLOFF = 4;
const PANNER_INNER = 5;
const PANNER_OUTER = 6;
const PANNER_OUTER_GAIN = 7;
const DISTANCE_MODELS: DistanceModelType[] = ["linear", "inverse", "exponential"];

export class PannerNode extends AudioNode {
  readonly positionX: AudioParam;
  readonly positionY: AudioParam;
  readonly positionZ: AudioParam;
  readonly orientationX: AudioParam;
  readonly orientationY: AudioParam;
  readonly orientationZ: AudioParam;
  _panningModel: PanningModelType = "equalpower";
  _distanceModel: DistanceModelType = "inverse";
  _refDistance = 1;
  _maxDistance = 10000;
  _rolloffFactor = 1;
  _coneInnerAngle = 360;
  _coneOuterAngle = 360;
  _coneOuterGain = 0;

  constructor(context: BaseAudioContext, options: PannerOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_PANNER, 0, 0, 0));
    this.positionX = paramOf(this._handle, 0);
    this.positionY = paramOf(this._handle, 1);
    this.positionZ = paramOf(this._handle, 2);
    this.orientationX = paramOf(this._handle, 3);
    this.orientationY = paramOf(this._handle, 4);
    this.orientationZ = paramOf(this._handle, 5);
    this._applyOptions(options, 2, "clamped-max", "speakers");
    if (options.panningModel !== undefined) this.panningModel = options.panningModel;
    if (options.distanceModel !== undefined) this.distanceModel = options.distanceModel;
    if (options.positionX !== undefined) raw.paramInitValue(this.positionX._handle, finite(options.positionX, "float"));
    if (options.positionY !== undefined) raw.paramInitValue(this.positionY._handle, finite(options.positionY, "float"));
    if (options.positionZ !== undefined) raw.paramInitValue(this.positionZ._handle, finite(options.positionZ, "float"));
    if (options.orientationX !== undefined) raw.paramInitValue(this.orientationX._handle, finite(options.orientationX, "float"));
    if (options.orientationY !== undefined) raw.paramInitValue(this.orientationY._handle, finite(options.orientationY, "float"));
    if (options.orientationZ !== undefined) raw.paramInitValue(this.orientationZ._handle, finite(options.orientationZ, "float"));
    if (options.refDistance !== undefined) this.refDistance = options.refDistance;
    if (options.maxDistance !== undefined) this.maxDistance = options.maxDistance;
    if (options.rolloffFactor !== undefined) this.rolloffFactor = options.rolloffFactor;
    if (options.coneInnerAngle !== undefined) this.coneInnerAngle = options.coneInnerAngle;
    if (options.coneOuterAngle !== undefined) this.coneOuterAngle = options.coneOuterAngle;
    if (options.coneOuterGain !== undefined) this.coneOuterGain = options.coneOuterGain;
  }

  get panningModel(): PanningModelType { return this._panningModel; }
  set panningModel(model: PanningModelType) {
    if (model !== "equalpower" && model !== "HRTF") return;
    if (model === this._panningModel) return;
    this._panningModel = model;
    raw.pannerSet(this._handle, PANNER_MODEL, model === "HRTF" ? 1 : 0);
  }

  get distanceModel(): DistanceModelType { return this._distanceModel; }
  set distanceModel(model: DistanceModelType) {
    const index = DISTANCE_MODELS.indexOf(model);
    if (index < 0) return;
    this._distanceModel = model;
    raw.pannerSet(this._handle, PANNER_DISTANCE_MODEL, index);
  }

  get refDistance(): number { return this._refDistance; }
  set refDistance(value: number) {
    const v = finite(value, "double");
    if (v < 0) throw new RangeError(`The refDistance provided (${v}) is less than the minimum bound (0).`);
    this._refDistance = v;
    raw.pannerSet(this._handle, PANNER_REF, v);
  }

  get maxDistance(): number { return this._maxDistance; }
  set maxDistance(value: number) {
    const v = finite(value, "double");
    if (v <= 0) throw new RangeError(`The maxDistance provided (${v}) is less than or equal to the minimum bound (0).`);
    this._maxDistance = v;
    raw.pannerSet(this._handle, PANNER_MAX, v);
  }

  get rolloffFactor(): number { return this._rolloffFactor; }
  set rolloffFactor(value: number) {
    const v = finite(value, "double");
    if (v < 0) throw new RangeError(`The rolloffFactor provided (${v}) is less than the minimum bound (0).`);
    this._rolloffFactor = v;
    raw.pannerSet(this._handle, PANNER_ROLLOFF, v);
  }

  get coneInnerAngle(): number { return this._coneInnerAngle; }
  set coneInnerAngle(value: number) {
    this._coneInnerAngle = finite(value, "double");
    raw.pannerSet(this._handle, PANNER_INNER, this._coneInnerAngle);
  }

  get coneOuterAngle(): number { return this._coneOuterAngle; }
  set coneOuterAngle(value: number) {
    this._coneOuterAngle = finite(value, "double");
    raw.pannerSet(this._handle, PANNER_OUTER, this._coneOuterAngle);
  }

  get coneOuterGain(): number { return this._coneOuterGain; }
  set coneOuterGain(value: number) {
    const v = finite(value, "double");
    if (v < 0 || v > 1) {
      throw domException("InvalidStateError", `The coneOuterGain provided (${v}) is outside the range [0, 1].`);
    }
    this._coneOuterGain = v;
    raw.pannerSet(this._handle, PANNER_OUTER_GAIN, v);
  }

  // Each is the three parameters set at the current time, as Chrome sets them.
  setPosition(x: number, y: number, z: number): void {
    const now = this._context.currentTime;
    this.positionX.setValueAtTime(x, now);
    this.positionY.setValueAtTime(y, now);
    this.positionZ.setValueAtTime(z, now);
  }

  setOrientation(x: number, y: number, z: number): void {
    const now = this._context.currentTime;
    this.orientationX.setValueAtTime(x, now);
    this.orientationY.setValueAtTime(y, now);
    this.orientationZ.setValueAtTime(z, now);
  }

  _checkChannelCount(count: number): void {
    if (count < 1 || count > 2) {
      throw domException("NotSupportedError", `The channelCount provided (${count}) is outside the range [1, 2].`);
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode === "max") throw domException("NotSupportedError", "Panner: 'max' is not allowed");
  }
}

// ---- ConvolverNode ----------------------------------------------------------------------------------------

// `normalize` is read when a buffer is set, as Chrome reads it: changing it
// afterwards changes nothing until the next buffer.
export class ConvolverNode extends AudioNode {
  _buffer: AudioBuffer | null = null;
  _normalize = true;

  constructor(context: BaseAudioContext, options: ConvolverOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_CONVOLVER, 0, 0, 0));
    this._applyOptions(options, 2, "clamped-max", "speakers");
    this._normalize = options.disableNormalization !== true;
    if (options.buffer !== undefined) this.buffer = options.buffer;
  }

  get buffer(): AudioBuffer | null { return this._buffer; }
  set buffer(buffer: AudioBuffer | null) {
    if (buffer === null) {
      raw.convolverBuffer(this._handle, null, this._normalize);
      this._buffer = null;
      return;
    }
    const rate = this._context.sampleRate;
    if (buffer.sampleRate !== rate) {
      throw domException("NotSupportedError",
        `The buffer sample rate of ${buffer.sampleRate} does not match the context rate of ${rate} Hz.`);
    }
    const channels = buffer.numberOfChannels;
    if (channels !== 1 && channels !== 2 && channels !== 4) {
      throw domException("NotSupportedError", `The buffer must have 1, 2, or 4 channels, not ${channels}`);
    }
    raw.convolverBuffer(this._handle, buffer._data, this._normalize);
    this._buffer = buffer;
  }

  get normalize(): boolean { return this._normalize; }
  set normalize(value: boolean) { this._normalize = value; }

  _checkChannelCount(count: number): void {
    if (count < 1 || count > 2) {
      throw domException("NotSupportedError", `The channelCount provided (${count}) is outside the range [1, 2].`);
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode === "max") {
      throw domException("NotSupportedError", "ConvolverNode: channelCountMode cannot be changed to 'max'");
    }
  }
}

// ---- AnalyserNode ----------------------------------------------------------------------------------------

// The settings are the control thread's alone, as they are Chrome's main
// thread's: the render thread only fills the ring they are applied to.
export class AnalyserNode extends AudioNode {
  _fftSize = 2048;
  _smoothing = 0.8;
  _minDecibels = -100;
  _maxDecibels = -30;

  constructor(context: BaseAudioContext, options: AnalyserOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_ANALYSER, 0, 0, 0));
    this._applyOptions(options, 2, "max", "speakers");
    this.fftSize = options.fftSize === undefined ? 2048 : options.fftSize;
    this.smoothingTimeConstant = options.smoothingTimeConstant === undefined ? 0.8 : options.smoothingTimeConstant;
    const min = options.minDecibels === undefined ? -100 : finite(options.minDecibels, "double");
    const max = options.maxDecibels === undefined ? -30 : finite(options.maxDecibels, "double");
    if (min >= max) {
      throw domException("IndexSizeError", `maxDecibels (${max}) must be greater than or equal to minDecibels ( ${min}).`);
    }
    this._minDecibels = min;
    this._maxDecibels = max;
  }

  get fftSize(): number { return this._fftSize; }
  set fftSize(value: number) {
    const size = uint32(value);
    if (size < 32 || size > 32768) {
      throw domException("IndexSizeError", `The FFT size provided (${size}) is outside the range [32, 32768].`);
    }
    if ((size & (size - 1)) !== 0) {
      throw domException("IndexSizeError", `The value provided (${size}) is not a power of two.`);
    }
    if (!raw.analyserFftSize(this._handle, size)) {
      throw domException("NotSupportedError", "Failed to resize AnalyserNode buffers due to insufficient memory.");
    }
    this._fftSize = size;
  }

  get frequencyBinCount(): number { return this._fftSize / 2; }

  get minDecibels(): number { return this._minDecibels; }
  set minDecibels(value: number) {
    const v = finite(value, "double");
    if (!(v < this._maxDecibels)) {
      throw domException("IndexSizeError", `The minDecibels provided (${v}) is greater than the maximum bound (${this._maxDecibels}).`);
    }
    this._minDecibels = v;
  }

  get maxDecibels(): number { return this._maxDecibels; }
  set maxDecibels(value: number) {
    const v = finite(value, "double");
    if (!(v > this._minDecibels)) {
      throw domException("IndexSizeError", `The maxDecibels provided (${v}) is less than the minimum bound (${this._minDecibels}).`);
    }
    this._maxDecibels = v;
  }

  get smoothingTimeConstant(): number { return this._smoothing; }
  set smoothingTimeConstant(value: number) {
    const v = finite(value, "double");
    if (!(v >= 0 && v <= 1)) {
      throw domException("IndexSizeError", `The smoothing value provided (${v}) is outside the range [0, 1].`);
    }
    this._smoothing = v;
  }

  getFloatFrequencyData(array: Float32Array): void {
    raw.analyserFloatFrequency(this._handle, array, this.context.currentTime, this._smoothing);
  }

  getByteFrequencyData(array: Uint8Array): void {
    raw.analyserByteFrequency(this._handle, array, this.context.currentTime, this._smoothing,
      this._minDecibels, this._maxDecibels);
  }

  getFloatTimeDomainData(array: Float32Array): void { raw.analyserFloatTime(this._handle, array); }

  getByteTimeDomainData(array: Uint8Array): void { raw.analyserByteTime(this._handle, array); }
}

// ---- DynamicsCompressorNode -------------------------------------------------------------------------------

export class DynamicsCompressorNode extends AudioNode {
  readonly threshold: AudioParam;
  readonly knee: AudioParam;
  readonly ratio: AudioParam;
  readonly attack: AudioParam;
  readonly release: AudioParam;

  constructor(context: BaseAudioContext, options: DynamicsCompressorOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_COMPRESSOR, 0, 0, 0));
    this.threshold = paramOf(this._handle, 0);
    this.knee = paramOf(this._handle, 1);
    this.ratio = paramOf(this._handle, 2);
    this.attack = paramOf(this._handle, 3);
    this.release = paramOf(this._handle, 4);
    this._applyOptions(options, 2, "clamped-max", "speakers");
    if (options.attack !== undefined) raw.paramInitValue(this.attack._handle, finite(options.attack, "float"));
    if (options.knee !== undefined) raw.paramInitValue(this.knee._handle, finite(options.knee, "float"));
    if (options.ratio !== undefined) raw.paramInitValue(this.ratio._handle, finite(options.ratio, "float"));
    if (options.release !== undefined) raw.paramInitValue(this.release._handle, finite(options.release, "float"));
    if (options.threshold !== undefined) raw.paramInitValue(this.threshold._handle, finite(options.threshold, "float"));
  }

  // The meter as the last quantum the node ran left it, in decibels.
  get reduction(): number { return raw.compressorReduction(this._handle); }

  _checkChannelCount(count: number): void {
    if (count < 1 || count > 2) {
      throw domException("NotSupportedError", `The channelCount provided (${count}) is outside the range [1, 2].`);
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode === "max") {
      throw domException("NotSupportedError", "The provided value 'max' is not an allowed value for ChannelCountMode");
    }
  }
}

// ---- StereoPannerNode ------------------------------------------------------------------------------------

export class StereoPannerNode extends AudioNode {
  readonly pan: AudioParam;

  constructor(context: BaseAudioContext, options: StereoPannerOptions = {}) {
    super(context, raw.nodeNew(context._handle, NODE_STEREO_PANNER, 0, 0, 0));
    this.pan = paramOf(this._handle, 0);
    if (options.pan !== undefined) raw.paramInitValue(this.pan._handle, finite(options.pan, "float"));
    this._applyOptions(options, 2, "clamped-max", "speakers");
  }

  _checkChannelCount(count: number): void {
    if (count < 1 || count > 2) {
      throw domException("NotSupportedError", `The channelCount provided (${count}) is outside the range [1, 2].`);
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode === "max") {
      throw domException("NotSupportedError", "StereoPanner: 'max' is not allowed");
    }
  }
}

// ---- ChannelSplitterNode and ChannelMergerNode -------------------------------------------------------------

export class ChannelSplitterNode extends AudioNode {
  constructor(context: BaseAudioContext, options: ChannelSplitterOptions = {}) {
    const outputs = options.numberOfOutputs === undefined ? 6 : uint32(options.numberOfOutputs);
    if (outputs < 1 || outputs > 32) {
      throw domException("IndexSizeError", `The number of outputs provided (${outputs}) is outside the range [1, 32].`);
    }
    super(context, raw.nodeNew(context._handle, NODE_SPLITTER, outputs, 0, 0));
    this._applyOptions(options, outputs, "explicit", "discrete");
  }

  _checkChannelCount(count: number): void {
    if (count !== this.numberOfOutputs) {
      throw domException("InvalidStateError", `ChannelSplitter: channelCount cannot be changed from ${this.numberOfOutputs}`);
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode !== "explicit") {
      throw domException("InvalidStateError", "ChannelSplitter: channelCountMode cannot be changed from 'explicit'");
    }
  }

  _checkChannelInterpretation(interpretation: ChannelInterpretation): void {
    if (interpretation !== "discrete") {
      throw domException("InvalidStateError", "ChannelSplitter: channelInterpretation cannot be changed from 'discrete'");
    }
  }
}

export class ChannelMergerNode extends AudioNode {
  constructor(context: BaseAudioContext, options: ChannelMergerOptions = {}) {
    const inputs = options.numberOfInputs === undefined ? 6 : uint32(options.numberOfInputs);
    if (inputs < 1 || inputs > 32) {
      throw domException("IndexSizeError", `The number of inputs provided (${inputs}) is outside the range [1, 32].`);
    }
    super(context, raw.nodeNew(context._handle, NODE_MERGER, inputs, 0, 0));
    this._applyOptions(options, 1, "explicit", "speakers");
  }

  _checkChannelCount(count: number): void {
    if (count !== 1) {
      throw domException("InvalidStateError", "ChannelMerger: channelCount cannot be changed from 1");
    }
  }

  _checkChannelCountMode(mode: ChannelCountMode): void {
    if (mode !== "explicit") {
      throw domException("InvalidStateError", "ChannelMerger: channelCountMode cannot be changed from 'explicit'");
    }
  }
}

// ---- the contexts ------------------------------------------------------------------------------------

interface Decode {
  resolve: (buffer: AudioBuffer) => void;
  reject: (error: DOMException) => void;
  success: ((decodedData: AudioBuffer) => void) | null;
  failure: ((error: DOMException) => void) | null;
}

interface ScriptHandler {
  _process(buffer: number): void;
}

export class BaseAudioContext extends EventTarget {
  readonly _handle: AudioValue;
  readonly _id: number;
  readonly _destination: AudioDestinationNode;
  readonly _listener: AudioListener;
  _state: AudioContextState = "suspended";
  _sources = new Map<number, AudioScheduledSourceNode>();
  _nextRequest = 1;
  _resolvers = new Map<number, (ok: boolean) => void>();
  _decodes = new Map<number, Decode>();
  _scripts = new Map<number, ScriptHandler>();
  // Each `AudioWorkletNode` whose processor is still running, which is
  // Chrome's pending activity: held here until it finishes, so a node the
  // program dropped still hears its `processorerror`.
  _workletNodes = new Map<number, AudioWorkletNode>();
  _worklet: AudioWorklet | null = null;
  _onstatechange: ((event: Event) => void) | null = null;
  _onstatechangeListening = false;
  _owedStates = 0;

  constructor(handle: AudioValue, channels: number, max: number) {
    super();
    this._handle = handle;
    this._id = raw.contextId(handle);
    this._destination = new AudioDestinationNode(this, raw.destination(handle), channels, max);
    this._listener = new AudioListener(raw.listener(handle), handle);
  }

  get destination(): AudioDestinationNode { return this._destination; }
  get sampleRate(): number { return raw.contextRate(this._handle); }
  get currentTime(): number { return raw.contextTime(this._handle); }
  get listener(): AudioListener { return this._listener; }
  get audioWorklet(): AudioWorklet {
    if (this._worklet === null) this._worklet = new AudioWorklet(this);
    return this._worklet;
  }
  get state(): AudioContextState { return this._state; }
  get renderQuantumSize(): number { return raw.contextQuantum(this._handle); }

  get onstatechange(): ((event: Event) => void) | null { return this._onstatechange; }
  set onstatechange(handler: ((event: Event) => void) | null) {
    this._onstatechange = handler;
    if (handler !== null && !this._onstatechangeListening) {
      this._onstatechangeListening = true;
      this.addEventListener("statechange", (event: Event) => {
        const current = this._onstatechange;
        if (current !== null) current(event);
      });
    }
  }

  createBuffer(numberOfChannels: number, length: number, sampleRate: number): AudioBuffer {
    return new AudioBuffer({ numberOfChannels, length, sampleRate });
  }
  createBiquadFilter(): BiquadFilterNode { return new BiquadFilterNode(this); }
  createBufferSource(): AudioBufferSourceNode { return new AudioBufferSourceNode(this); }
  createChannelMerger(numberOfInputs: number = 6): ChannelMergerNode {
    return new ChannelMergerNode(this, { numberOfInputs });
  }
  createChannelSplitter(numberOfOutputs: number = 6): ChannelSplitterNode {
    return new ChannelSplitterNode(this, { numberOfOutputs });
  }
  createDelay(maxDelayTime: number = 1): DelayNode { return new DelayNode(this, { maxDelayTime }); }
  createIIRFilter(feedforward: number[], feedback: number[]): IIRFilterNode {
    return new IIRFilterNode(this, { feedforward, feedback });
  }
  createStereoPanner(): StereoPannerNode { return new StereoPannerNode(this); }
  createWaveShaper(): WaveShaperNode { return new WaveShaperNode(this); }
  createDynamicsCompressor(): DynamicsCompressorNode { return new DynamicsCompressorNode(this); }
  createAnalyser(): AnalyserNode { return new AnalyserNode(this); }
  createConvolver(): ConvolverNode { return new ConvolverNode(this); }
  createPanner(): PannerNode { return new PannerNode(this); }

  // Chrome's checks and its size where none is asked for: 256 offline, and
  // four device callbacks' worth rounded to a power of two in a realtime
  // context.
  createScriptProcessor(bufferSize: number = 0, numberOfInputChannels: number = 2,
      numberOfOutputChannels: number = 2): ScriptProcessorNode {
    const inputs = uint32(numberOfInputChannels);
    const outputs = uint32(numberOfOutputChannels);
    if (inputs === 0 && outputs === 0) {
      throw domException("IndexSizeError", "number of input channels and output channels cannot both be zero.");
    }
    if (inputs > 32) throw domException("IndexSizeError", `number of input channels (${inputs}) exceeds maximum (32).`);
    if (outputs > 32) throw domException("IndexSizeError", `number of output channels (${outputs}) exceeds maximum (32).`);
    let size = uint32(bufferSize);
    if (size === 0) {
      size = this._defaultScriptSize();
    } else if (size < 256 || size > 16384 || (size & (size - 1)) !== 0) {
      throw domException("IndexSizeError", `buffer size (${size}) must be 0 or a power of two between 256 and 16384.`);
    }
    const quantum = this.renderQuantumSize;
    if (size % quantum !== 0) {
      throw domException("NotSupportedError",
        `buffer size (${size}) must be a multiple of the context render quantum size (${quantum}).`);
    }
    return new ScriptProcessorNode(this, size, inputs, outputs);
  }

  _defaultScriptSize(): number { return 256; }
  createConstantSource(): ConstantSourceNode { return new ConstantSourceNode(this); }
  createGain(): GainNode { return new GainNode(this); }
  createOscillator(): OscillatorNode { return new OscillatorNode(this); }
  createPeriodicWave(real: number[] | Float32Array, imag: number[] | Float32Array,
      constraints: PeriodicWaveConstraints = {}): PeriodicWave {
    if (real.length !== imag.length) {
      throw domException("IndexSizeError", `length of real array (${real.length}) and length of imaginary array (${imag.length}) must match.`);
    }
    return new PeriodicWave(this, { real, imag, disableNormalization: constraints.disableNormalization });
  }

  // A state the control thread now has, and `statechange` where it changed,
  // fired as the next task: after the promise that changed it has settled and
  // its continuations have run, and before anything the render thread says
  // next, which is the page's order.
  _setState(state: AudioContextState): void {
    if (this._state === "closed" || this._state === state) return;
    this._state = state;
    this._owedStates++;
    setImmediate(() => {
      if (this._owedStates === 0) return;
      this._owedStates--;
      this.dispatchEvent(new Event("statechange"));
    });
  }

  // The render thread's next event can reach the loop before an immediate
  // does, on a loaded machine and after a short render. The page queued the
  // `statechange` first, so whatever is still owed fires before it.
  _flushStates(): void {
    while (this._owedStates > 0) {
      this._owedStates--;
      this.dispatchEvent(new Event("statechange"));
    }
  }

  // Chrome's order on both paths: the buffer is transferred at the call, so
  // the program's own array is detached from then on; the promise settles
  // before the callback runs, and a detached buffer fails at once with the
  // callback called before the rejected promise is returned.
  decodeAudioData(audioData: ArrayBuffer, successCallback?: ((decodedData: AudioBuffer) => void) | null,
      errorCallback?: ((error: DOMException) => void) | null): Promise<AudioBuffer> {
    const failure = errorCallback ?? null;
    if (audioData.detached) {
      const error = domException("DataCloneError", "Cannot decode detached ArrayBuffer");
      if (failure !== null) failure(error);
      return Promise.reject(error);
    }
    const bytes = new Uint8Array(audioData.transfer());
    const id = this._nextRequest++;
    listen(this);
    return new Promise<AudioBuffer>((resolve, reject) => {
      this._decodes.set(id, { resolve, reject, success: successCallback ?? null, failure });
      if (!raw.decode(this._handle, bytes, id)) this._decoded(id);
    });
  }

  _decoded(id: number): void {
    const decode = this._decodes.get(id);
    if (decode === undefined) return;
    this._decodes.delete(id);
    const data = raw.decodeTake(this._handle, id);
    if (data !== null) {
      const buffer = new AudioBuffer({ length: 1, sampleRate: 3000 }, data);
      decode.resolve(buffer);
      if (decode.success !== null) decode.success(buffer);
    } else {
      const error = domException("EncodingError", "Unable to decode audio data");
      decode.reject(error);
      if (decode.failure !== null) decode.failure(error);
    }
  }

  _request(state: number): Promise<boolean> {
    const id = this._nextRequest++;
    listen(this);
    return new Promise<boolean>((resolve) => {
      this._resolvers.set(id, resolve);
      raw.contextRequest(this._handle, state, id);
    });
  }

  _event(kind: number, a: number, b: number, c: number): void {
    if (kind === EVENT_AUDIOPROCESS) {
      const node = this._scripts.get(a);
      if (node !== undefined) node._process(b);
    } else if (kind === EVENT_DECODED) {
      this._decoded(a);
    } else if (kind === EVENT_WORKLET) {
      if (this._worklet !== null) this._worklet._added(a, b);
    } else if (kind === EVENT_REGISTERED) {
      if (this._worklet !== null) this._worklet._registered(a);
    } else if (kind === EVENT_PROCESSORERROR) {
      const node = this._workletNodes.get(a);
      if (node !== undefined) {
        this._workletNodes.delete(a);
        node._failed();
      }
    } else if (kind === EVENT_PROCESSORDONE) {
      this._workletNodes.delete(a);
    } else if (kind === EVENT_ENDED) {
      const source = this._sources.get(a);
      if (source === undefined) return;
      this._sources.delete(a);
      source.dispatchEvent(new Event("ended"));
    } else if (kind === EVENT_REQUEST) {
      const resolve = this._resolvers.get(a);
      this._resolvers.delete(a);
      const state = STATES[b] ?? "suspended";
      this._setState(state);
      if (resolve !== undefined) resolve(c !== 0);
    }
    this._settle();
  }

  // Whether anything is still owed a message from the render thread; once
  // nothing is, the context no longer keeps itself alive.
  _settle(): void {
    if (this._sources.size === 0 && this._resolvers.size === 0 && this._decodes.size === 0 &&
        (this._worklet === null || this._worklet._pending.size === 0) && !this._renders()) {
      live.delete(this._id);
    }
  }

  _renders(): boolean { return this._state === "running"; }
}

// `credentials` says which cookies a fetch sends, and a module here is not
// fetched.
export interface WorkletOptions {
  credentials?: "omit" | "same-origin" | "include";
}

interface ModuleAdd {
  resolve: () => void;
  reject: (error: DOMException) => void;
  href: string;
}

// A context's `audioWorklet`. A module is a file the compiler compiled into
// this binary as an entry point of its own, found by the key the specifier
// comes to: the string as written for the bare spelling, and the file's path
// for a `new URL(..., import.meta.url)`, which is the one the compiler read.
// A processor a module registered, as the main thread was told of it: its
// parameters' names, and four numbers each beside them.
interface ProcessorDefinition {
  names: string[];
  numbers: Float64Array;
}

export class AudioWorklet {
  readonly _context: BaseAudioContext;
  _port: MessagePort | null = null;
  _pending = new Map<number, ModuleAdd>();
  // Whether `addModule` has made the global scope, which is what Chrome asks
  // before it asks whether a name is registered.
  _started = false;
  _processors = new Map<string, ProcessorDefinition>();

  constructor(context: BaseAudioContext) {
    this._context = context;
  }

  // The standard's, which Chrome has not built: the other end is the global
  // scope's `port`, and messages sent before a module is added wait there.
  get port(): MessagePort {
    if (this._port === null) this._port = raw.workletPort(this._context._handle);
    return this._port;
  }

  addModule(moduleURL: string | URL, options: WorkletOptions = {}): Promise<void> {
    void options;
    const key = typeof moduleURL === "string"
      ? (moduleURL.startsWith("file:") ? fileURLToPath(moduleURL) : moduleURL)
      : fileURLToPath(moduleURL);
    const context = this._context;
    const id = context._nextRequest++;
    listen(context);
    // Chrome makes the global scope in a task of its own, so the task that
    // called this, and every microtask after it, sees no scope yet.
    if (!this._started) setTimeout(() => { this._started = true; }, 0);
    const href = typeof moduleURL === "string" ? moduleURL : moduleURL.href;
    return new Promise<void>((resolve, reject) => {
      this._pending.set(id, { resolve, reject, href });
      raw.workletAdd(context._handle, key, id);
    });
  }

  // `registerProcessor` on the worklet's thread, told here: every definition
  // up to the `count`th, the way Chrome's main thread is sent the list.
  _registered(count: number): void {
    const handle = this._context._handle;
    for (let i = this._processors.size; i < count; i++) {
      const name = raw.workletProcessorName(handle, i);
      const params = raw.workletProcessorParams(handle, i, new Float64Array(0));
      const numbers = new Float64Array(params * 4);
      raw.workletProcessorParams(handle, i, numbers);
      const names: string[] = [];
      for (let p = 0; p < params; p++) names.push(raw.workletProcessorParamName(handle, i, p));
      this._processors.set(name, { names, numbers });
    }
  }

  // `outcome` is 1 for a module evaluated, whether or not its top level
  // threw, and 2 for a specifier the compiler compiled nothing under, which
  // is the page's failed fetch.
  _added(id: number, outcome: number): void {
    const add = this._pending.get(id);
    if (add === undefined) return;
    this._pending.delete(id);
    this._started = true;
    if (outcome === 1) {
      add.resolve();
    } else {
      add.reject(domException("AbortError", `Failed to load worklet module script: ${add.href}`));
    }
  }
}

// ---- AudioWorkletNode -------------------------------------------------------------------------

export interface AudioWorkletNodeOptions extends AudioNodeOptions {
  numberOfInputs?: number;
  numberOfOutputs?: number;
  outputChannelCount?: number[];
  parameterData?: Record<string, number>;
  processorOptions?: unknown;
}

// `AudioWorkletNode.parameters`: the node's parameters by the names the
// processor's `parameterDescriptors` gave them, read-only.
export class AudioParamMap {
  readonly _params: Map<string, AudioParam>;

  constructor(params: Map<string, AudioParam>) {
    this._params = params;
  }

  get size(): number { return this._params.size; }
  get(key: string): AudioParam | undefined { return this._params.get(key); }
  has(key: string): boolean { return this._params.has(key); }
  *keys(): IterableIterator<string> { for (const key of this._params.keys()) yield key; }
  *values(): IterableIterator<AudioParam> { for (const value of this._params.values()) yield value; }
  *entries(): IterableIterator<[string, AudioParam]> {
    for (const [key, value] of this._params) yield [key, value];
  }
  forEach(callback: (value: AudioParam, key: string, parent: AudioParamMap) => void): void {
    for (const [key, value] of this._params) callback(value, key, this);
  }
  *[Symbol.iterator](): IterableIterator<[string, AudioParam]> {
    for (const [key, value] of this._params) yield [key, value];
  }
}

// Chrome's checks, in Chrome's order, then the node: what its processor is
// constructed with crosses to the worklet's thread as numbers and the
// `parameterData` keys, which `lib/global/audioworklet/` reads back into the
// options object Chrome serialises.
const CONSTRUCT = "Failed to construct 'AudioWorkletNode': ";

function workletNodeOf(context: BaseAudioContext, name: string, options: AudioWorkletNodeOptions): AudioValue {
  const inputs = uint32(options.numberOfInputs ?? 1);
  const outputs = uint32(options.numberOfOutputs ?? 1);
  const given = options.outputChannelCount;
  const channels = new Float64Array(given === undefined ? 0 : given.length);
  if (given !== undefined) for (let o = 0; o < given.length; o++) channels[o] = uint32(given[o] ?? 0);
  const data = options.parameterData;
  const keys: string[] = data === undefined ? [] : Object.keys(data);
  const values: number[] = [];
  if (data !== undefined) for (const key of keys) values.push(finite(data[key] ?? 0, "double"));
  // Web IDL's `object`, which a function is and `null` is not.
  const carried = options.processorOptions;
  if (carried !== undefined && (carried === null || (typeof carried !== "object" && typeof carried !== "function"))) {
    throw new TypeError(CONSTRUCT +
      "Failed to read the 'processorOptions' property from 'AudioWorkletNodeOptions': Failed to convert value to 'object'.");
  }
  if (inputs === 0 && outputs === 0) {
    throw domException("NotSupportedError",
      CONSTRUCT + "AudioWorkletNode cannot be created: Number of inputs and number of outputs cannot be both zero.");
  }
  if (given !== undefined) {
    if (channels.length !== outputs) {
      throw domException("IndexSizeError",
        CONSTRUCT + `AudioWorkletNode cannot be created: Length of specified 'outputChannelCount' (${channels.length}) does not match the given number of outputs (${outputs}).`);
    }
    for (const count of channels) {
      if (count < 1 || count > 32) {
        throw domException("NotSupportedError", CONSTRUCT + `The channel count provided (${count}) is outside the range [1, 32].`);
      }
    }
  }
  const worklet = context._worklet;
  if (worklet === null || !worklet._started) {
    throw domException("InvalidStateError",
      CONSTRUCT + "AudioWorkletNode cannot be created: AudioWorklet does not have a valid AudioWorkletGlobalScope. Load a script via audioWorklet.addModule() first.");
  }
  const definition = worklet._processors.get(name);
  if (definition === undefined) {
    throw domException("InvalidStateError",
      CONSTRUCT + `AudioWorkletNode cannot be created: The node name '${name}' is not defined in AudioWorkletGlobalScope.`);
  }
  if (options.channelCount !== undefined) {
    const count = uint32(options.channelCount);
    if (count === 0 || count > 32) {
      throw domException("NotSupportedError", CONSTRUCT + `The channel count provided (${count}) is outside the range [1, 32].`);
    }
  }
  const told: number[] = [inputs, outputs, given === undefined ? 0 : 1];
  for (const count of channels) told.push(count);
  told.push(options.channelCount === undefined ? NaN : uint32(options.channelCount));
  told.push(options.channelCountMode === undefined ? -1 : MODES.indexOf(options.channelCountMode));
  told.push(options.channelInterpretation === undefined ? -1 : INTERPRETATIONS.indexOf(options.channelInterpretation));
  told.push(data === undefined ? 0 : 1);
  for (const value of values) told.push(value);
  try {
    return raw.workletNode(context._handle, name, inputs, outputs, channels, definition.numbers,
      new Float64Array(told), keys, carried);
  } catch (e) {
    // The copy of `processorOptions`, which says what it could not copy and
    // not whose constructor was asking.
    if (e instanceof DOMException && e.name === "DataCloneError") {
      throw domException("DataCloneError", CONSTRUCT + e.message);
    }
    throw e;
  }
}

export class AudioWorkletNode extends AudioNode {
  readonly _parameters: AudioParamMap;
  readonly _port: MessagePort;
  _onprocessorerror: ((event: ErrorEvent) => void) | null = null;
  _onprocessorerrorListening = false;

  constructor(context: BaseAudioContext, name: string, options: AudioWorkletNodeOptions = {}) {
    super(context, workletNodeOf(context, name, options));
    const names = context._worklet?._processors.get(name)?.names ?? [];
    const params = new Map<string, AudioParam>();
    for (let k = 0; k < names.length; k++) params.set(names[k]!, paramOf(this._handle, k));
    const data = options.parameterData;
    if (data !== undefined) {
      for (const key of Object.keys(data)) {
        const param = params.get(key);
        if (param !== undefined) raw.paramInitValue(param._handle, data[key] ?? 0);
      }
    }
    this._parameters = new AudioParamMap(params);
    this._port = raw.workletNodePort(this._handle);
    this._applyOptions(options, 2, "max", "speakers");
    context._workletNodes.set(raw.nodeId(this._handle), this);
    listen(context);
  }

  get parameters(): AudioParamMap { return this._parameters; }
  get port(): MessagePort { return this._port; }

  // Chrome's handler attribute listens for `error` rather than the
  // standard's `processorerror`, and the event it fires is an `error`, so a
  // listener added for `processorerror` hears nothing there and nothing here.
  get onprocessorerror(): ((event: ErrorEvent) => void) | null { return this._onprocessorerror; }
  set onprocessorerror(handler: ((event: ErrorEvent) => void) | null) {
    this._onprocessorerror = handler;
    if (handler !== null && !this._onprocessorerrorListening) {
      this._onprocessorerrorListening = true;
      this.addEventListener("error", (event: Event) => {
        const current = this._onprocessorerror;
        if (current !== null && event instanceof ErrorEvent) current(event);
      });
    }
  }

  // What the processor said on failing, as Chrome's `ErrorEvent` carries it:
  // the report V8 would print, and no `error`, which is null across the
  // thread.
  _failed(): void {
    const message = raw.workletNodeError(this._handle);
    this.dispatchEvent(new ErrorEvent("error", { message, error: null }));
  }
}

function latencyOf(hint: AudioContextLatencyCategory | number | undefined): number {
  if (typeof hint === "number") return finite(hint, "double");
  if (hint === "balanced") return 0.02;
  if (hint === "playback") return 0.08;
  return 0.01;
}

function quantumOf(hint: AudioContextRenderSizeCategory | number | undefined, rate: number): number {
  if (typeof hint === "number") {
    const n = uint32(hint);
    if (n < 1 || n > 6 * rate) {
      throw domException("NotSupportedError", `renderSizeHint (${n}) is outside the range [1, ${Math.floor(6 * rate)}].`);
    }
    return n;
  }
  return 128;
}

export class AudioContext extends BaseAudioContext {
  readonly _latency: number;
  _sinkId: string | AudioSinkInfo = "";
  _playbackStats: AudioPlaybackStats | null = null;
  _onsinkchange: ((event: Event) => void) | null = null;
  _onsinkchangeListening = false;
  _onerror: ((event: Event) => void) | null = null;
  _onerrorListening = false;

  constructor(contextOptions: AudioContextOptions = {}) {
    const latency = latencyOf(contextOptions.latencyHint);
    const sink = contextOptions.sinkId;
    const silent = sink !== undefined && typeof sink !== "string" && sink.type === "none";
    let rate = 0;
    if (contextOptions.sampleRate !== undefined) {
      rate = finite(contextOptions.sampleRate, "float");
      if (rate < 3000 || rate > 768000) {
        throw domException("NotSupportedError", `The sample rate provided (${rate}) is outside the range [3000, 768000].`);
      }
    }
    // The device's own format, which a context made without a rate takes;
    // the probe's hold on the device is what `deviceOpen` then keeps.
    const format = new Float64Array(2);
    const device = !silent && raw.deviceProbe(format);
    if (rate === 0) rate = device ? (format[0] ?? 48000) : 48000;
    const quantum = quantumOf(contextOptions.renderSizeHint, rate);
    const max = device ? Math.max(2, format[1] ?? 2) : 2;
    const handle = raw.contextNew(false, 2, 0, rate, quantum);
    super(handle, 2, max);
    this._latency = latency;
    if (silent) {
      raw.sinkNone(handle);
      this._sinkId = new AudioSinkInfo("none");
    } else if (!device || !raw.deviceOpen(handle, latency)) {
      raw.sinkNone(handle);
    }
    // Allowed to start, which a program with no user to gesture always is.
    void this._request(STATE_RUNNING);
  }
  // Chrome's `ChooseBufferSize` over the device's callback, which here is
  // the buffer the device was asked for.
  _defaultScriptSize(): number {
    const frames = Math.max(this.renderQuantumSize, Math.round(this._latency * this.sampleRate));
    const size = 1 << Math.floor(Math.log2(4 * frames) + 0.5);
    return size < 256 ? 256 : size > 16384 ? 16384 : size;
  }


  get baseLatency(): number { return this.renderQuantumSize / this.sampleRate; }
  get outputLatency(): number { return raw.contextLatency(this._handle); }
  get sinkId(): string | AudioSinkInfo { return this._sinkId; }

  get playbackStats(): AudioPlaybackStats {
    if (this._playbackStats === null) this._playbackStats = new AudioPlaybackStats(this);
    return this._playbackStats;
  }

  get onsinkchange(): ((event: Event) => void) | null { return this._onsinkchange; }
  set onsinkchange(handler: ((event: Event) => void) | null) {
    this._onsinkchange = handler;
    if (handler !== null && !this._onsinkchangeListening) {
      this._onsinkchangeListening = true;
      this.addEventListener("sinkchange", (event: Event) => {
        const current = this._onsinkchange;
        if (current !== null) current(event);
      });
    }
  }

  // A device that fails once playing is what fires this in a page; the one
  // here is opened before the context answers anything, and a machine with
  // none plays to the null sink instead.
  get onerror(): ((event: Event) => void) | null { return this._onerror; }
  set onerror(handler: ((event: Event) => void) | null) {
    this._onerror = handler;
    if (handler !== null && !this._onerrorListening) {
      this._onerrorListening = true;
      this.addEventListener("error", (event: Event) => {
        const current = this._onerror;
        if (current !== null) current(event);
      });
    }
  }

  // The default device, named by the empty string, and no device at all are
  // the two sinks here; a device id from `enumerateDevices` names nothing a
  // program without a page can have, and is not found. `sinkchange` fires
  // before the promise settles, as the standard orders them.
  setSinkId(sinkId: string | AudioSinkOptions): Promise<void> {
    if (this._state === "closed") {
      return Promise.reject(domException("InvalidStateError", "Cannot invoke setSinkId() on a closed AudioContext."));
    }
    const none = typeof sinkId !== "string";
    if (!none && sinkId !== "") {
      return Promise.reject(domException("NotFoundError", `Invalid sinkId: '${sinkId}'`));
    }
    const current = this._sinkId;
    if (none === (typeof current !== "string")) return Promise.resolve();
    return new Promise<void>((resolve) => {
      setImmediate(() => {
        raw.deviceClose(this._handle);
        if (none) {
          raw.sinkNone(this._handle);
          this._sinkId = new AudioSinkInfo("none");
        } else {
          const format = new Float64Array(2);
          if (!raw.deviceProbe(format) || !raw.deviceOpen(this._handle, this._latency)) raw.sinkNone(this._handle);
          this._sinkId = "";
        }
        if (this._playbackStats !== null) this._playbackStats._sinkChanged(this.outputLatency);
        this.dispatchEvent(new Event("sinkchange"));
        resolve();
      });
    });
  }

  getOutputTimestamp(): AudioTimestamp {
    const latency = this.outputLatency;
    return {
      contextTime: Math.max(0, this.currentTime - latency),
      performanceTime: Math.max(0, performance.now() - latency * 1000),
    };
  }

  resume(): Promise<void> {
    if (this._state === "closed") {
      return Promise.reject(domException("InvalidStateError", "Cannot resume a closed AudioContext."));
    }
    return this._request(STATE_RUNNING).then(() => undefined);
  }

  suspend(): Promise<void> {
    if (this._state === "closed") {
      return Promise.reject(domException("InvalidStateError", "Cannot suspend a closed AudioContext."));
    }
    return this._request(STATE_SUSPENDED).then(() => undefined);
  }

  close(): Promise<void> {
    if (this._state === "closed") {
      return Promise.reject(domException("InvalidStateError", "Cannot close a closed AudioContext."));
    }
    return this._request(STATE_CLOSED).then(() => undefined);
  }

  createMediaElementSource(mediaElement: HTMLMediaElement): MediaElementAudioSourceNode {
    return new MediaElementAudioSourceNode(this, { mediaElement });
  }

  createMediaStreamSource(mediaStream: MediaStream): MediaStreamAudioSourceNode {
    return new MediaStreamAudioSourceNode(this, { mediaStream });
  }

  createMediaStreamTrackSource(mediaStreamTrack: MediaStreamTrack): MediaStreamTrackAudioSourceNode {
    return new MediaStreamTrackAudioSourceNode(this, { mediaStreamTrack });
  }

  createMediaStreamDestination(): MediaStreamAudioDestinationNode {
    return new MediaStreamAudioDestinationNode(this);
  }
}

export interface HTMLMediaElement {
  src?: string;
  srcObject?: MediaStream | null;
  _audioStream?: MediaStream | null;
}

export interface MediaElementAudioSourceOptions {
  mediaElement: HTMLMediaElement;
}

export interface MediaStreamAudioSourceOptions {
  mediaStream: MediaStream;
}

export interface MediaStreamTrackAudioSourceOptions {
  mediaStreamTrack: MediaStreamTrack;
}

class TrackPullNode extends AudioNode {
  private readonly _size = 256;
  private readonly _channels: number;
  private readonly _output: AudioBuffer;
  private readonly _nodeId: number;
  private _queue: Float32Array[][] = [];
  private _queueOffset = 0;
  private _track: MediaStreamTrack | null = null;
  private _sink: AudioTrackSink | null = null;
  private _cleaned = false;

  constructor(context: AudioContext, track: MediaStreamTrack | null, channels: number) {
    const ch = Math.max(1, Math.min(32, channels));
    super(context, raw.nodeNew(context._handle, NODE_SCRIPT, 256, 0, ch));
    this._channels = ch;
    this._nodeId = raw.nodeId(this._handle);
    this._output = new AudioBuffer({ numberOfChannels: ch, length: 256, sampleRate: context.sampleRate });
    context._scripts.set(this._nodeId, this);
    context.addEventListener("statechange", () => {
      if (context.state === "closed") this._cleanup();
    });
    if (track !== null) this._attachTrack(track);
  }

  protected _attachTrack(track: MediaStreamTrack): void {
    this._track = track;
    const sink: AudioTrackSink = (planes) => {
      if (this._cleaned || planes.length === 0 || planes[0]!.length === 0) return;
      // Keep latency bounded to ~200ms if reader falls behind.
      if (this._queue.length > 64) {
        this._queue.shift();
        this._queueOffset = 0;
      }
      this._queue.push(planes);
    };
    this._sink = sink;
    track._addAudioSink(sink);
    track.addEventListener("ended", () => {
      if (this._track !== null && this._sink !== null) {
        this._track._removeAudioSink(this._sink);
        this._sink = null;
      }
    });
  }

  private _cleanup(): void {
    if (this._cleaned) return;
    this._cleaned = true;
    if (this._track !== null && this._sink !== null) {
      this._track._removeAudioSink(this._sink);
    }
    this._track = null;
    this._sink = null;
    this._queue = [];
    this._context._scripts.delete(this._nodeId);
  }

  _process(buffer: number): void {
    raw.scriptBegin(this._handle, buffer, null);
    const size = this._size;
    const ch = this._channels;
    for (let c = 0; c < ch; c++) this._output.getChannelData(c).fill(0);
    let written = 0;
    while (written < size && this._queue.length > 0) {
      const head = this._queue[0]!;
      const headLen = head[0]!.length;
      const avail = headLen - this._queueOffset;
      const take = Math.min(size - written, avail);
      for (let c = 0; c < ch; c++) {
        const srcPlane = head[Math.min(c, head.length - 1)]!;
        const dstPlane = this._output.getChannelData(c);
        for (let i = 0; i < take; i++) {
          dstPlane[written + i] = srcPlane[this._queueOffset + i] ?? 0;
        }
      }
      written += take;
      this._queueOffset += take;
      if (this._queueOffset >= headLen) {
        this._queue.shift();
        this._queueOffset = 0;
      }
    }
    raw.scriptEnd(this._handle, buffer, this._output._data);
  }
}

export class MediaStreamTrackAudioSourceNode extends TrackPullNode {
  constructor(context: AudioContext, options: MediaStreamTrackAudioSourceOptions) {
    if (options.mediaStreamTrack.kind !== "audio") {
      throw domException("InvalidStateError", "MediaStreamTrackAudioSourceNode requires an audio MediaStreamTrack.");
    }
    const ch = options.mediaStreamTrack.getSettings().channelCount ?? 2;
    super(context, options.mediaStreamTrack, ch);
  }
}

export class MediaStreamAudioSourceNode extends TrackPullNode {
  readonly mediaStream: MediaStream;

  constructor(context: AudioContext, options: MediaStreamAudioSourceOptions) {
    const audioTracks = options.mediaStream.getAudioTracks();
    const first = audioTracks.length > 0 ? audioTracks[0]! : null;
    const ch = first !== null ? (first.getSettings().channelCount ?? 2) : 2;
    super(context, first, ch);
    this.mediaStream = options.mediaStream;
  }
}

export class MediaElementAudioSourceNode extends TrackPullNode {
  readonly mediaElement: HTMLMediaElement;

  constructor(context: AudioContext, options: MediaElementAudioSourceOptions) {
    const stream = options.mediaElement.srcObject ?? options.mediaElement._audioStream ?? null;
    const tracks = stream !== null ? stream.getAudioTracks() : [];
    const first = tracks.length > 0 ? tracks[0]! : null;
    const ch = first !== null ? (first.getSettings().channelCount ?? 2) : 2;
    super(context, first, ch);
    this.mediaElement = options.mediaElement;
  }
}

export class MediaStreamAudioDestinationNode extends AudioNode {
  readonly stream: MediaStream;
  private readonly _track: MediaStreamTrack;
  private readonly _size = 256;
  private readonly _channels: number;
  private readonly _nodeId: number;
  private readonly _input: AudioBuffer;
  private readonly _output: AudioBuffer;
  private readonly _silentTap: GainNode;
  private _timestampUs = 0;
  private _cleaned = false;

  constructor(context: AudioContext, options: AudioNodeOptions = {}) {
    const ch = options.channelCount !== undefined ? Math.max(1, Math.min(32, uint32(options.channelCount))) : 2;
    super(context, raw.nodeNew(context._handle, NODE_SCRIPT, 256, ch, 1));
    this._channels = ch;
    this._nodeId = raw.nodeId(this._handle);
    this._input = new AudioBuffer({ numberOfChannels: ch, length: 256, sampleRate: context.sampleRate });
    this._output = new AudioBuffer({ numberOfChannels: 1, length: 256, sampleRate: context.sampleRate });
    this._track = new MediaStreamTrack("audio", "AudioContext Destination", {
      sampleRate: context.sampleRate,
      channelCount: ch,
    });
    this.stream = new MediaStream([this._track]);
    context._scripts.set(this._nodeId, this);
    // Keep this destination pulled by the audio graph through a silent tap so
    // graphs connected only to MediaStreamAudioDestinationNode still render.
    this._silentTap = new GainNode(context, { gain: 0 });
    this.connect(this._silentTap);
    this._silentTap.connect(context.destination);
    this._applyOptions(options, ch, "explicit", "speakers");
    const detach = (): void => {
      if (this._cleaned) return;
      this._cleaned = true;
      this._context._scripts.delete(this._nodeId);
      try { this.disconnect(this._silentTap); } catch {}
      try { this._silentTap.disconnect(); } catch {}
    };
    this._track.addEventListener("ended", detach);
    context.addEventListener("statechange", () => {
      if (context.state === "closed") {
        detach();
        this._track.stop();
      }
    });
  }

  _process(buffer: number): void {
    raw.scriptBegin(this._handle, buffer, this._input._data);
    if (this._track.readyState === "live") {
      const planes: Float32Array[] = [];
      for (let c = 0; c < this._channels; c++) {
        planes.push(this._input.getChannelData(c).slice());
      }
      this._track._pushAudio(planes, this._context.sampleRate, this._timestampUs);
      this._timestampUs += Math.round((this._size * 1_000_000) / this._context.sampleRate);
    }
    raw.scriptEnd(this._handle, buffer, this._output._data);
  }
}

// The latency a context plays at is the buffer its device was opened with,
// which changes only when the sink does, so the interval since the last reset
// is a run of constant pieces and its average weighs each by how long it
// played. SDL reports no underrun, so the device here has none to count.
export class AudioPlaybackStats {
  readonly _context: AudioContext;
  _resetTime = 0;
  _pieceStart = 0;
  _pieceLatency: number;
  _weighted = 0;
  _minimum: number;
  _maximum: number;

  constructor(context: AudioContext) {
    this._context = context;
    this._pieceLatency = context.outputLatency;
    this._minimum = this._pieceLatency;
    this._maximum = this._pieceLatency;
  }

  get underrunDuration(): number { return 0; }
  get underrunEvents(): number { return 0; }
  get totalDuration(): number { return this.underrunDuration + this._context.currentTime; }
  get averageLatency(): number {
    const now = this._context.currentTime;
    const span = now - this._resetTime;
    if (span <= 0) return this._pieceLatency;
    return (this._weighted + this._pieceLatency * (now - this._pieceStart)) / span;
  }
  get minimumLatency(): number { return this._minimum; }
  get maximumLatency(): number { return this._maximum; }

  resetLatency(): void {
    const now = this._context.currentTime;
    this._resetTime = now;
    this._pieceStart = now;
    this._weighted = 0;
    this._minimum = this._pieceLatency;
    this._maximum = this._pieceLatency;
  }

  _sinkChanged(latency: number): void {
    const now = this._context.currentTime;
    this._weighted += this._pieceLatency * (now - this._pieceStart);
    this._pieceStart = now;
    this._pieceLatency = latency;
    if (latency < this._minimum) this._minimum = latency;
    if (latency > this._maximum) this._maximum = latency;
  }

  toJSON(): { underrunDuration: number; underrunEvents: number; totalDuration: number;
      averageLatency: number; minimumLatency: number; maximumLatency: number } {
    return {
      underrunDuration: this.underrunDuration,
      underrunEvents: this.underrunEvents,
      totalDuration: this.totalDuration,
      averageLatency: this.averageLatency,
      minimumLatency: this.minimumLatency,
      maximumLatency: this.maximumLatency,
    };
  }
}

export class AudioSinkInfo {
  readonly _type: AudioSinkType;
  constructor(type: AudioSinkType) {
    this._type = type;
  }
  get type(): AudioSinkType { return this._type; }
}

export class OfflineAudioCompletionEvent extends Event {
  readonly _rendered: AudioBuffer;

  constructor(type: string, eventInitDict: OfflineAudioCompletionEventInit) {
    super(type, { bubbles: eventInitDict.bubbles, cancelable: eventInitDict.cancelable,
      composed: eventInitDict.composed });
    this._rendered = eventInitDict.renderedBuffer;
  }

  get renderedBuffer(): AudioBuffer { return this._rendered; }
}

interface Chunk {
  buffer: AudioBuffer;
  resolve: (buffer: AudioBuffer) => void;
  reject: (error: DOMException) => void;
}

export class OfflineAudioContext extends BaseAudioContext {
  readonly _length: number | null;
  readonly _channels: number;
  _started = false;
  // `close()` asked for and not yet answered, which the standard's control
  // thread state already calls closed.
  _closing = 0;
  _committed = 0;
  _renderedFrames = 0;
  _chunks: Chunk[] = [];
  _suspends = new Map<number, number>();
  _oncomplete: ((event: OfflineAudioCompletionEvent) => void) | null = null;
  _oncompleteListening = false;

  constructor(contextOptions: OfflineAudioContextOptions);
  constructor(numberOfChannels: number, length: number, sampleRate: number);
  constructor(optionsOrChannels: OfflineAudioContextOptions | number, length?: number, sampleRate?: number) {
    let channels: number;
    let frames: number | null;
    let rate: number;
    let hint: AudioContextRenderSizeCategory | number | undefined;
    if (typeof optionsOrChannels === "number") {
      channels = uint32(optionsOrChannels);
      frames = uint32(length ?? 0);
      rate = finite(sampleRate ?? 0, "float");
    } else {
      channels = optionsOrChannels.numberOfChannels === undefined ? 1 : uint32(optionsOrChannels.numberOfChannels);
      const given = optionsOrChannels.length;
      frames = given === undefined || given === null ? null : uint32(given);
      rate = finite(optionsOrChannels.sampleRate, "float");
      hint = optionsOrChannels.renderSizeHint;
    }
    if (channels < 1 || channels > 32) {
      throw domException("NotSupportedError", `The number of channels provided (${channels}) is outside the range [1, 32].`);
    }
    if (frames !== null && frames < 1) {
      throw domException("NotSupportedError", `The number of frames provided (${frames}) is less than the minimum bound (1).`);
    }
    if (rate < 3000 || rate > 768000) {
      throw domException("NotSupportedError", `The sample rate provided (${rate}) is outside the range [3000, 768000].`);
    }
    const quantum = quantumOf(hint, rate);
    super(raw.contextNew(true, channels, frames ?? 0, rate, quantum), channels, channels);
    this._length = frames;
    this._channels = channels;
  }

  get length(): number | null { return this._length; }

  get oncomplete(): ((event: OfflineAudioCompletionEvent) => void) | null { return this._oncomplete; }
  set oncomplete(handler: ((event: OfflineAudioCompletionEvent) => void) | null) {
    this._oncomplete = handler;
    if (handler !== null && !this._oncompleteListening) {
      this._oncompleteListening = true;
      this.addEventListener("complete", (event: Event) => {
        const current = this._oncomplete;
        if (current !== null && event instanceof OfflineAudioCompletionEvent) current(event);
      });
    }
  }

  // Each call renders the next `chunkSize` frames, rounded up to whole
  // quanta, into a buffer of its own, and the calls queue behind one
  // another. A context with a length stops short at it: the standard rounds
  // the remainder up as well, which would make `startRendering()` answer a
  // longer buffer than the length Chrome answers with.
  startRendering(chunkSize: number | null = null): Promise<AudioBuffer> {
    if (this._state === "closed" || this._closing !== 0) {
      return Promise.reject(domException("InvalidStateError", "cannot call startRendering on an OfflineAudioContext in a closed state."));
    }
    const length = this._length;
    if (length !== null && this._committed >= length) {
      return Promise.reject(domException("InvalidStateError", "cannot call startRendering more than once"));
    }
    const quantum = this.renderQuantumSize;
    const size = chunkSize === null ? null : uint32(chunkSize);
    let frames: number;
    if (length === null) {
      frames = size === null ? quantum : Math.ceil(size / quantum) * quantum;
    } else {
      const left = length - this._committed;
      frames = size !== null && this._committed + size < length ? Math.min(Math.ceil(size / quantum) * quantum, left) : left;
    }
    let buffer: AudioBuffer;
    try {
      buffer = new AudioBuffer({ numberOfChannels: this._channels, length: frames, sampleRate: this.sampleRate });
    } catch (error) {
      return Promise.reject(error);
    }
    this._started = true;
    this._committed += frames;
    listen(this);
    return new Promise<AudioBuffer>((resolve, reject) => {
      raw.offlineStart(this._handle, buffer._data);
      this._chunks.push({ buffer, resolve, reject });
      this._setState("running");
    });
  }

  resume(): Promise<void> {
    if (this._state === "closed" || this._closing !== 0) {
      return Promise.reject(domException("InvalidStateError", "cannot resume a closed offline context"));
    }
    if (!this._started) {
      return Promise.reject(domException("InvalidStateError", "cannot resume an offline context that has not started"));
    }
    raw.offlineResume(this._handle);
    this._setState("running");
    return Promise.resolve();
  }

  suspend(suspendTime: number): Promise<void> {
    const when = finite(suspendTime, "double");
    if (this._state === "closed" || this._closing !== 0) {
      return Promise.reject(domException("InvalidStateError", "the rendering is already finished"));
    }
    if (when < 0) {
      return Promise.reject(domException("InvalidStateError", `negative suspend time (${when}) is not allowed`));
    }
    const rate = this.sampleRate;
    const length = this._length;
    if (length !== null && length / rate <= when) {
      return Promise.reject(domException("InvalidStateError", `cannot schedule a suspend at ${when} seconds because it is greater than or equal to the total render duration of ${length} frames (${length / rate} seconds)`));
    }
    const quantum = this.renderQuantumSize;
    let frame = Math.floor(when * rate);
    frame = Math.ceil(frame / quantum) * quantum;
    if (frame < raw.contextFrame(this._handle)) {
      return Promise.reject(domException("InvalidStateError", `suspend(${when}) failed to suspend at frame ${frame} because it is earlier than the current frame`));
    }
    if (this._suspends.has(frame)) {
      return Promise.reject(domException("InvalidStateError", `cannot schedule more than one suspend at frame ${frame} (${when} seconds)`));
    }
    const id = this._nextRequest++;
    this._suspends.set(frame, id);
    listen(this);
    return new Promise<void>((resolve, reject) => {
      this._resolvers.set(id, (ok: boolean) => {
        if (ok) resolve();
        else reject(domException("InvalidStateError", `the context was closed before the suspend at frame ${frame}`));
      });
      raw.offlineSuspend(this._handle, frame, id);
    });
  }

  // The render stops at the next quantum. What was asked of it and not yet
  // rendered is rejected rather than left pending for good, which is what a
  // page's unloading does to the same promises.
  close(): Promise<void> {
    if (this._state === "closed" || this._closing !== 0) {
      return Promise.reject(domException("InvalidStateError", "Cannot close a closed OfflineAudioContext."));
    }
    const id = this._nextRequest++;
    this._closing = id;
    listen(this);
    return new Promise<void>((resolve) => {
      this._resolvers.set(id, () => resolve());
      raw.offlineClose(this._handle, id);
    });
  }

  _event(kind: number, a: number, b: number, c: number): void {
    if (kind === EVENT_SUSPENDED) {
      const resolve = this._resolvers.get(a);
      this._resolvers.delete(a);
      for (const [frame, id] of this._suspends) if (id === a) this._suspends.delete(frame);
      this._setState("suspended");
      if (resolve !== undefined) resolve(true);
      return;
    }
    if (kind === EVENT_RENDERED) {
      const chunk = this._chunks.shift();
      if (chunk === undefined) return;
      const buffer = chunk.buffer;
      this._renderedFrames += buffer.length;
      const length = this._length;
      if (length !== null) {
        if (this._renderedFrames >= length) this._setState("closed");
        this.dispatchEvent(new OfflineAudioCompletionEvent("complete", { renderedBuffer: buffer }));
      }
      chunk.resolve(buffer);
      this._settle();
      return;
    }
    if (kind === EVENT_REQUEST && a === this._closing) {
      const chunks = this._chunks;
      this._chunks = [];
      for (const chunk of chunks) {
        chunk.reject(domException("InvalidStateError", "the context was closed before the buffer was rendered"));
      }
      for (const id of this._suspends.values()) {
        const settle = this._resolvers.get(id);
        this._resolvers.delete(id);
        if (settle !== undefined) settle(false);
      }
      this._suspends.clear();
    }
    super._event(kind, a, b, c);
  }

  // Nothing comes from the render thread without a buffer to render, so a
  // context between two calls to `startRendering` owes nothing, whatever
  // its state says.
  _renders(): boolean { return this._chunks.length > 0; }
}

