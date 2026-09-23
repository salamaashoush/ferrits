// ScriptProcessorNode in an offline context: each buffer's input handed to
// the program, its output played a buffer later, the playback time it is
// told, a node the destination does not pull saying nothing, and the checks
// on the sizes and channels.

async function main(): Promise<void> {
  const ctx = new OfflineAudioContext(2, 2048, 16000);
  const osc = new OscillatorNode(ctx, { frequency: 250, type: "sawtooth" });
  const node = ctx.createScriptProcessor(256, 1, 2);
  const times: string[] = [];
  let calls = 0;
  node.onaudioprocess = (event: AudioProcessingEvent) => {
    calls++;
    times.push(event.playbackTime.toFixed(6));
    const input = event.inputBuffer.getChannelData(0);
    const left = event.outputBuffer.getChannelData(0);
    const right = event.outputBuffer.getChannelData(1);
    for (let i = 0; i < input.length; i++) {
      left[i] = input[i]! * 0.5;
      right[i] = calls / 10 + i / 1000;
    }
  };
  osc.connect(node).connect(ctx.destination);
  osc.start();

  const idle = ctx.createScriptProcessor(512, 2, 1);
  let idleCalls = 0;
  idle.onaudioprocess = () => { idleCalls++; };
  osc.connect(idle);

  const out = await ctx.startRendering();
  console.log("calls", calls, "idle", idleCalls, "size", node.bufferSize, idle.bufferSize);
  console.log("times", times.join(" "));
  for (let c = 0; c < 2; c++) {
    const data = out.getChannelData(c);
    const picks: string[] = [];
    for (let i = 3; i < data.length; i += 97) picks.push(data[i]!.toPrecision(6));
    console.log(`out[${c}]`, picks.join(" "));
  }
  console.log("channels", node.channelCount, node.channelCountMode, node.numberOfInputs, node.numberOfOutputs);
  const other = new OfflineAudioContext(1, 128, 16000);
  for (const attempt of [
    () => other.createScriptProcessor(100),
    () => other.createScriptProcessor(256, 0, 0),
    () => other.createScriptProcessor(256, 33),
    () => { node.channelCount = 2; },
    () => { node.channelCountMode = "max"; },
  ]) {
    try {
      attempt();
      console.log("allowed");
    } catch (e) {
      console.log("threw", (e as DOMException).name);
    }
  }
  console.log("default", other.createScriptProcessor().bufferSize);
  console.log("script: ok");
}

void main();
