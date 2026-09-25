interface Hello {
  greeting: string;
  n: number;
}

port.onmessage = (e: MessageEvent<Hello>) => {
  port.postMessage(`${e.data.greeting} (${e.data.n}) at ${sampleRate} Hz`);
};
