// A context moved between the machine's device and the null sink while it
// plays: `sinkId` follows, `sinkchange` fires before the promise settles, an
// id naming no device is refused, and the clock never stops.
// oracle: none

// A device's first callback comes when the sound server is ready, which on a
// cold start is a tenth of a second or more after it opened.
async function advances(ctx: AudioContext): Promise<boolean> {
  const t = ctx.currentTime;
  for (let i = 0; i < 100; i++) {
    await new Promise((r) => setTimeout(r, 20));
    if (ctx.currentTime > t) return true;
  }
  return false;
}

const ctx = new AudioContext({ sinkId: { type: "none" } });
const info = ctx.sinkId;
console.log("created on", typeof info === "string" ? JSON.stringify(info) : info.type);
const osc = new OscillatorNode(ctx);
osc.connect(ctx.destination);
osc.start();
let failed = 0;
function check(name: string, ok: boolean): void {
  console.log(name, ok);
  if (!ok) failed++;
}
let changes = 0;
ctx.onsinkchange = () => changes++;
const stats = ctx.playbackStats;
check("stats start empty", stats.underrunEvents === 0 && stats.underrunDuration === 0 && stats.minimumLatency <= stats.maximumLatency);

await new Promise((r) => setTimeout(r, 50));
await ctx.setSinkId("");
check("default", ctx.sinkId === "" && changes === 1);
check("clock runs", await advances(ctx));

await ctx.setSinkId("");
check("same sink does not fire", changes === 1);

await ctx.setSinkId({ type: "none" });
const after = ctx.sinkId;
check("none", typeof after !== "string" && after.type === "none" && changes === 2);
check("clock still runs", await advances(ctx));

let refused = "";
try {
  await ctx.setSinkId("no-such-device");
} catch (e) {
  refused = (e as DOMException).name;
}
check("unknown id refused", refused === "NotFoundError" && changes === 2);
const json = stats.toJSON();
check("total follows the clock", Math.abs(json.totalDuration - ctx.currentTime) < 0.05);
check("average within bounds", json.averageLatency >= json.minimumLatency - 1e-12 && json.averageLatency <= json.maximumLatency + 1e-12);
stats.resetLatency();
check("reset", stats.minimumLatency === stats.maximumLatency);

await ctx.close();
let closed = "";
try {
  await ctx.setSinkId("");
} catch (e) {
  closed = (e as DOMException).name;
}
check("closed refuses", closed === "InvalidStateError");
console.log(failed === 0 ? "sink: ok" : `sink: ${failed} failed`);
