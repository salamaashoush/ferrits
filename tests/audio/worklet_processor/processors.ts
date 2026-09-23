// The processors `main.ts` makes nodes of. What each saw is written into its
// output, which is the one channel back to the page this fixture reads.

class Gain extends AudioWorkletProcessor {
  static get parameterDescriptors(): AudioParamDescriptor[] {
    return [
      { name: "gain", defaultValue: 0.5, minValue: 0, maxValue: 1 },
      { name: "bias", automationRate: "k-rate" },
    ];
  }

  process(inputs: Float32Array[][], outputs: Float32Array[][], parameters: Record<string, Float32Array>): boolean {
    const input = inputs[0]!;
    const output = outputs[0]!;
    const gain = parameters["gain"]!;
    const bias = parameters["bias"]![0]!;
    for (let c = 0; c < output.length; c++) {
      const x = input[c];
      const y = output[c]!;
      for (let i = 0; i < y.length; i++) {
        const g = gain.length > 1 ? gain[i]! : gain[0]!;
        y[i] = (x === undefined ? 0 : x[i]!) * g + bias;
      }
    }
    return true;
  }
}
registerProcessor("gain", Gain);

// The shape of what `process` is handed, a number to a sample.
class Shape extends AudioWorkletProcessor {
  process(inputs: Float32Array[][], outputs: Float32Array[][], parameters: Record<string, Float32Array>): boolean {
    const out = outputs[0]![0]!;
    out[0] = inputs.length;
    out[1] = inputs[0]!.length;
    out[2] = inputs[1]!.length;
    out[3] = outputs.length;
    out[4] = outputs[0]!.length;
    out[5] = outputs[1]!.length;
    out[6] = Object.keys(parameters).length;
    out[7] = currentFrame / 128;
    out[8] = currentTime * 1000;
    out[9] = inputs[0]![1]![5]!;
    return true;
  }
}
registerProcessor("shape", Shape);

// A source that stops itself by answering false with nothing connected.
class Sine extends AudioWorkletProcessor {
  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const out = outputs[0]![0]!;
    for (let i = 0; i < out.length; i++) out[i] = Math.sin((2 * Math.PI * 440 * (currentFrame + i)) / sampleRate);
    return inputs.length === 0 && currentFrame + out.length < 512;
  }
}
registerProcessor("sine", Sine);

// What the constructor was handed.
class Told extends AudioWorkletProcessor {
  readonly told: number[];

  static get parameterDescriptors(): AudioParamDescriptor[] {
    return [{ name: "level" }];
  }

  constructor(options: AudioWorkletNodeOptions) {
    super();
    const data = options.parameterData ?? {};
    this.told = [
      options.numberOfInputs ?? -1,
      options.numberOfOutputs ?? -1,
      options.outputChannelCount?.[0] ?? -1,
      data["level"] ?? -1,
      data["extra"] ?? -1,
      options.channelCount ?? -1,
      options.channelCountMode === "explicit" ? 1 : 0,
      options.channelInterpretation === undefined ? 1 : 0,
      sampleRate / 1000,
      renderQuantumSize,
    ];
  }

  process(inputs: Float32Array[][], outputs: Float32Array[][], parameters: Record<string, Float32Array>): boolean {
    const out = outputs[0]![0]!;
    for (let i = 0; i < this.told.length; i++) out[i] = this.told[i]!;
    out[this.told.length] = parameters["level"]![0]!;
    out[this.told.length + 1] = inputs.length;
    return true;
  }
}
registerProcessor("told", Told);

class Boom extends AudioWorkletProcessor {
  process(): boolean {
    throw new Error("boom");
  }
}
registerProcessor("boom", Boom);

class Broken extends AudioWorkletProcessor {
  constructor() {
    super();
    throw new Error("no");
  }

  process(): boolean {
    return true;
  }
}
registerProcessor("broken", Broken);
