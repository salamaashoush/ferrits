// A processor handed `processorOptions`, which is a copy made on the main
// thread and read here as the type the node was written with.

interface Voice {
  name: string;
  gain: number;
  table: number[];
  tags: Record<string, number>;
}

class Voiced extends AudioWorkletProcessor {
  constructor(options: AudioWorkletNodeOptions) {
    super();
    const voice = options.processorOptions as Voice;
    voice.table.push(99);
    this.port.postMessage(`${voice.name} ${voice.gain} ${voice.table.join(",")} ${voice.tags["low"]} ${voice.tags["high"]}`);
    this.port.postMessage(`inputs ${options.numberOfInputs} outputs ${options.numberOfOutputs} data ${options.parameterData === undefined}`);
  }

  process(): boolean {
    return false;
  }
}
registerProcessor("voiced", Voiced);

class Listed extends AudioWorkletProcessor {
  constructor(options: AudioWorkletNodeOptions) {
    super();
    const list = options.processorOptions;
    this.port.postMessage(Array.isArray(list) ? `a list of ${list.length}` : `no list: ${typeof list}`);
  }

  process(): boolean {
    return false;
  }
}
registerProcessor("listed", Listed);
