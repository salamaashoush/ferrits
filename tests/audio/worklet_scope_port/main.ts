// oracle: none
// `audioWorklet.port` and the global scope's `port` are the standard's two
// ends of one conversation, which Chrome has not built. What crosses is typed
// by the two listeners' annotations, as a node's port is by its processor's
// name, and a message sent before any module is added waits for the scope.

interface Hello {
  greeting: string;
  n: number;
}

const ctx = new OfflineAudioContext({ numberOfChannels: 1, length: 128, sampleRate: 48000 });
console.log("one port for the worklet:", ctx.audioWorklet.port === ctx.audioWorklet.port);
const timer = setTimeout(() => console.log("worklet_scope_port: no answer"), 10000);
let heard = 0;
ctx.audioWorklet.port.onmessage = (e: MessageEvent<string>) => {
  console.log("the scope answered:", e.data);
  if (++heard === 2) {
    clearTimeout(timer);
    console.log("worklet_scope_port: ok");
  }
};
const early: Hello = { greeting: "before the module", n: 1 };
ctx.audioWorklet.port.postMessage(early);
await ctx.audioWorklet.addModule(new URL("./scope.ts", import.meta.url));
const late: Hello = { greeting: "after the module", n: 2 };
ctx.audioWorklet.port.postMessage(late);
