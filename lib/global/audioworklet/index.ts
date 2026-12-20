// An `AudioWorkletGlobalScope`: what a file an `addModule` reached sees on its
// global object, on the context's rendering thread.
//
// A file only a worklet reaches is compiled like a worker's, so what is bound
// here is bound once per worklet, which is the scope's own: two contexts are
// two threads and two of everything.
import * as raw from "ferrits:audio/raw";

export type AutomationRate = "a-rate" | "k-rate";
type ChannelCountMode = "max" | "clamped-max" | "explicit";
type ChannelInterpretation = "speakers" | "discrete";

const MODES: ChannelCountMode[] = ["max", "clamped-max", "explicit"];
const INTERPRETATIONS: ChannelInterpretation[] = ["speakers", "discrete"];

export interface AudioParamDescriptor {
  name: string;
  defaultValue?: number;
  minValue?: number;
  maxValue?: number;
  automationRate?: AutomationRate;
}

// What a processor's constructor is handed, which is the node's options as
// Chrome serialises the dictionary: the port counts always, and the rest only
// where the node was given them, in the dictionary's own order.
export interface AudioWorkletNodeOptions {
  channelCount?: number;
  channelCountMode?: ChannelCountMode;
  channelInterpretation?: ChannelInterpretation;
  numberOfInputs?: number;
  numberOfOutputs?: number;
  outputChannelCount?: number[];
  parameterData?: Record<string, number>;
  processorOptions?: unknown;
}

export interface AudioWorkletProcessorImpl {
  readonly port: MessagePort;
  process(inputs: Float32Array[][], outputs: Float32Array[][], parameters: Record<string, Float32Array>): boolean;
}

export interface AudioWorkletProcessorConstructor {
  new (options: AudioWorkletNodeOptions): AudioWorkletProcessorImpl;
  parameterDescriptors?: AudioParamDescriptor[];
}

export const sampleRate: number = raw.workletRate();
export const renderQuantumSize: number = raw.workletQuantum();
// The first frame of the quantum being processed, and its time. Set before
// each `process`, so a message handler between two sees the last one.
export let currentFrame: number = raw.workletFrame();
export let currentTime: number = currentFrame / sampleRate;
// The global scope's end of `audioWorklet.port`.
export const port: MessagePort = raw.workletScopePort();

// The port the processor being constructed takes, which is how Chrome hands
// one to a constructor that calls `super()` with nothing.
let constructing: MessagePort | null = null;

export class AudioWorkletProcessor {
  readonly port: MessagePort;

  constructor() {
    const port = constructing;
    constructing = null;
    if (port === null) {
      throw new TypeError("Failed to construct 'AudioWorkletProcessor': Illegal invocation of AudioWorkletProcessor constructor.");
    }
    this.port = port;
  }
}

type Make = (options: AudioWorkletNodeOptions) => AudioWorkletProcessorImpl;

interface Definition {
  make: Make;
  names: string[];
}

const definitions = new Map<string, Definition>();
let constructs = false;

const FLOAT_MAX = 3.4028234663852886e38;
const REGISTER = "Failed to execute 'registerProcessor' on 'AudioWorkletGlobalScope': ";

// Web IDL's `float`, which a descriptor's three numbers are.
function float(value: number, member: string): number {
  if (!Number.isFinite(value)) {
    throw new TypeError(`${REGISTER}Failed to read the '${member}' property from 'AudioParamDescriptor': The provided float value is non-finite.`);
  }
  return Math.fround(value);
}

// A float as Chrome prints one into a message: six significant digits with
// the trailing zeros gone.
function printed(value: number): string {
  const text = value.toPrecision(6);
  const e = text.indexOf("e");
  let mantissa = e < 0 ? text : text.slice(0, e);
  if (mantissa.includes(".")) {
    while (mantissa.endsWith("0")) mantissa = mantissa.slice(0, -1);
    if (mantissa.endsWith(".")) mantissa = mantissa.slice(0, -1);
  }
  return e < 0 ? mantissa : mantissa + text.slice(e);
}

export function registerProcessor<C extends AudioWorkletProcessorConstructor>(name: string, processorCtor: C): void {
  if (name === "") {
    throw new DOMException(`${REGISTER}The processor name cannot be empty.`, "NotSupportedError");
  }
  if (definitions.has(name)) {
    throw new DOMException(`${REGISTER}An AudioWorkletProcessor with name:"${name}" is already registered.`, "NotSupportedError");
  }
  const descriptors = processorCtor.parameterDescriptors ?? [];
  // Every descriptor converted before any is checked, which is the order a
  // `sequence<AudioParamDescriptor>` is read in.
  const numbers = new Float64Array(descriptors.length * 4);
  for (let i = 0; i < descriptors.length; i++) {
    const d = descriptors[i]!;
    numbers[i * 4] = float(d.defaultValue ?? 0, "defaultValue");
    numbers[i * 4 + 1] = float(d.minValue ?? -FLOAT_MAX, "minValue");
    numbers[i * 4 + 2] = float(d.maxValue ?? FLOAT_MAX, "maxValue");
    numbers[i * 4 + 3] = d.automationRate === "k-rate" ? 1 : 0;
  }
  const names: string[] = [];
  for (let i = 0; i < descriptors.length; i++) {
    const d = descriptors[i]!;
    const value = numbers[i * 4]!;
    const min = numbers[i * 4 + 1]!;
    const max = numbers[i * 4 + 2]!;
    if (names.includes(d.name)) {
      throw new DOMException(
        `${REGISTER}Found a duplicate name "${d.name}" in parameterDescriptors() from the AudioWorkletProcessor definition of "${name}".`,
        "NotSupportedError");
    }
    if (value < min || value > max) {
      throw new DOMException(
        `${REGISTER}The default value, ${printed(value)}, in "${d.name}" parameterDescriptors() from the AudioWorkletProcessor is out of the range [${printed(min)}, ${printed(max)}].`,
        "InvalidStateError");
    }
    names.push(d.name);
  }
  const make = (options: AudioWorkletNodeOptions): AudioWorkletProcessorImpl => new processorCtor(options);
  definitions.set(name, { make, names });
  raw.workletRegister(name, names, numbers);
  if (!constructs) {
    constructs = true;
    raw.workletOnConstruct(construct);
  }
}

// The node's options, which crossed as the numbers the node wrote: the port
// counts, whether `outputChannelCount` was given and its counts, the channel
// options with NaN or -1 for one not given, whether `parameterData` was given
// and its values in the order of its keys. `processorOptions` is last, as
// Chrome's dictionary has it.
function optionsOf(processor: AudioValue, carried: unknown): AudioWorkletNodeOptions {
  const count = raw.workletOptions(processor, new Float64Array(0));
  const numbers = new Float64Array(count);
  raw.workletOptions(processor, numbers);
  let at = 0;
  const inputs = numbers[at++] ?? 1;
  const outputs = numbers[at++] ?? 1;
  let channels: number[] | undefined;
  if ((numbers[at++] ?? 0) !== 0) {
    channels = [];
    for (let o = 0; o < outputs; o++) channels.push(numbers[at++] ?? 1);
  }
  const channelCount = numbers[at++] ?? NaN;
  const mode = numbers[at++] ?? -1;
  const interpretation = numbers[at++] ?? -1;
  const options: AudioWorkletNodeOptions = {};
  if (!Number.isNaN(channelCount)) options.channelCount = channelCount;
  if (mode >= 0) options.channelCountMode = MODES[mode];
  if (interpretation >= 0) options.channelInterpretation = INTERPRETATIONS[interpretation];
  options.numberOfInputs = inputs;
  options.numberOfOutputs = outputs;
  if (channels !== undefined) options.outputChannelCount = channels;
  if ((numbers[at++] ?? 0) !== 0) {
    const data: Record<string, number> = {};
    for (let k = 0; at < count; k++) data[raw.workletOptionKey(processor, k)] = numbers[at++] ?? 0;
    options.parameterData = data;
  }
  if (carried !== undefined) options.processorOptions = carried;
  return options;
}

// A copy of the node's `processorOptions` where it was given one, which this
// thread holds the only reference to.
function construct(processor: AudioValue, name: string, port: MessagePort, carried: unknown): void {
  const definition = definitions.get(name);
  if (definition === undefined) {
    raw.workletFailed(processor, `${name} invoking user-supplied constructor failed`);
    return;
  }
  const options = optionsOf(processor, carried);
  constructing = port;
  let instance: AudioWorkletProcessorImpl;
  try {
    instance = definition.make(options);
  } catch (e) {
    constructing = null;
    const text = e instanceof Error ? `${e.name}: ${e.message}` : String(e);
    raw.workletFailed(processor, `Uncaught ${text}`);
    return;
  }
  constructing = null;
  const binding = new Binding(processor, instance, definition.names, options.numberOfInputs ?? 1,
    options.numberOfOutputs ?? 1);
  raw.workletBind(processor, (): number => (binding.step() ? 1 : 0));
}

// A processor's arrays, kept across quanta and made again only where the
// shape changes: an input's channel count, an output's, or a parameter going
// between one value for the quantum and one a frame. Chrome keeps them the
// same way, so a processor holding one across calls sees what Chrome's does.
class Binding {
  readonly processor: AudioValue;
  readonly instance: AudioWorkletProcessorImpl;
  readonly names: string[];
  readonly shape: Float64Array;
  inputs: Float32Array[][] = [];
  outputs: Float32Array[][] = [];
  parameters: Record<string, Float32Array> = {};
  lengths: number[] = [];

  constructor(processor: AudioValue, instance: AudioWorkletProcessorImpl, names: string[], inputs: number,
      outputs: number) {
    this.processor = processor;
    this.instance = instance;
    this.names = names;
    this.shape = new Float64Array(3 + inputs + outputs + names.length);
  }

  step(): boolean {
    const processor = this.processor;
    const shape = this.shape;
    raw.workletShape(processor, shape);
    let at = 0;
    const inputs = shape[at++] ?? 0;
    for (let i = 0; i < inputs; i++) {
      const channels = shape[at++] ?? 0;
      let bus = this.inputs[i];
      if (bus === undefined || bus.length !== channels) {
        bus = [];
        for (let c = 0; c < channels; c++) bus.push(new Float32Array(renderQuantumSize));
        this.inputs[i] = bus;
      }
      for (let c = 0; c < channels; c++) raw.workletInput(processor, i, c, bus[c]!);
    }
    const outputs = shape[at++] ?? 0;
    for (let o = 0; o < outputs; o++) {
      const channels = shape[at++] ?? 0;
      let bus = this.outputs[o];
      if (bus === undefined || bus.length !== channels) {
        bus = [];
        for (let c = 0; c < channels; c++) bus.push(new Float32Array(renderQuantumSize));
        this.outputs[o] = bus;
      } else {
        for (const channel of bus) channel.fill(0);
      }
    }
    const count = shape[at++] ?? 0;
    let changed = false;
    for (let k = 0; k < count; k++) {
      const length = shape[at++] ?? 1;
      if (this.lengths[k] !== length) {
        this.lengths[k] = length;
        changed = true;
      }
    }
    if (changed) {
      const parameters: Record<string, Float32Array> = {};
      for (let k = 0; k < count; k++) parameters[this.names[k]!] = new Float32Array(this.lengths[k]!);
      this.parameters = parameters;
    }
    for (let k = 0; k < count; k++) raw.workletParam(processor, k, this.parameters[this.names[k]!]!);
    currentFrame = raw.workletFrame();
    currentTime = currentFrame / sampleRate;
    const keep = this.instance.process(this.inputs, this.outputs, this.parameters);
    for (let o = 0; o < outputs; o++) {
      const bus = this.outputs[o]!;
      for (let c = 0; c < bus.length; c++) raw.workletOutput(processor, o, c, bus[c]!);
    }
    return keep;
  }
}
