interface Tune {
  frequency: number;
}

class Tuned extends AudioWorkletProcessor {
  constructor() {
    super();
    this.port.onmessage = (e: MessageEvent<Tune>) => {
      this.port.postMessage(e.data.frequency);
    };
  }

  process(): boolean {
    return true;
  }
}
registerProcessor("tuned", Tuned);
