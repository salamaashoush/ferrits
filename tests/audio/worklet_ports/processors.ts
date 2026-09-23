// Two processors whose ports carry different types, each read off the
// listener the receiving end declares.

interface Tune {
  frequency: number;
  label: string;
}

class Tuned extends AudioWorkletProcessor {
  frequency = 0;
  told = false;

  constructor() {
    super();
    this.port.onmessage = (e: MessageEvent<Tune>) => {
      this.frequency = e.data.frequency;
      this.port.postMessage(`tuned ${e.data.label} to ${e.data.frequency}`);
    };
  }

  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const out = outputs[0]![0]!;
    for (let i = 0; i < out.length; i++) out[i] = this.frequency / 1000;
    if (!this.told && this.frequency > 0) {
      this.told = true;
      this.port.postMessage(`first quantum at ${this.frequency} began at frame ${currentFrame}`);
    }
    return true;
  }
}
registerProcessor("tuned", Tuned);

class Counter extends AudioWorkletProcessor {
  count = 0;

  constructor() {
    super();
    this.port.addEventListener("message", (e: MessageEvent<number>) => {
      this.count += e.data;
      this.port.postMessage(this.count);
    });
    this.port.start();
  }

  process(): boolean {
    return true;
  }
}
registerProcessor("counter", Counter);
