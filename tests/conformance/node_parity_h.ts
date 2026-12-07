// Wave H: Node.js + Web Platform Parity
// - Web globals: ByteLengthQueuingStrategy, CountQueuingStrategy, Storage, QuotaExceededError, Performance*
// - node:stream/web: ByteLengthQueuingStrategy, CountQueuingStrategy
// - node:stream: Readable iterator helpers (toArray, map, filter, take, drop, forEach, some, every, find, reduce, flatMap), fromWeb, destroy
// - node:readline/promises: Readline class (cursorTo, moveCursor, clearLine, clearScreenDown, rollback, commit)
// - node:console: profile, profileEnd, timeStamp, createTask
// - node:module: wrapper, wrap, globalPaths, syncBuiltinESMExports, SourceMap, findSourceMap
// - node:util: types.isBigIntObject

import * as stream from "node:stream";
import * as streamWeb from "node:stream/web";
import * as readlinePromises from "node:readline/promises";
import * as consoleMod from "node:console";
import * as moduleMod from "node:module";
import * as util from "node:util";

// --- Web Queuing Strategies (global & node:stream/web) ---
const bq = new ByteLengthQueuingStrategy({ highWaterMark: 1024 });
console.log("bq:", bq.highWaterMark, bq.size(new Uint8Array(12)));
const cq = new CountQueuingStrategy({ highWaterMark: 8 });
console.log("cq:", cq.highWaterMark, cq.size(new Uint8Array(12)));
const bq2 = new streamWeb.ByteLengthQueuingStrategy({ highWaterMark: 256 });
const cq2 = new streamWeb.CountQueuingStrategy({ highWaterMark: 4 });
console.log("stream/web:", bq2.highWaterMark, cq2.highWaterMark);

// --- Web Performance classes ---
const pm = new PerformanceMark("m1", { startTime: 10 });
console.log("PerformanceMark:", pm.name, pm.entryType, pm.startTime, pm.duration);
const obs = new PerformanceObserver((_list) => {});
obs.observe({ entryTypes: ["mark"] });
obs.disconnect();
console.log("PerformanceObserver supportedEntryTypes has mark:", PerformanceObserver.supportedEntryTypes.includes("mark"));

// --- node:console ---
consoleMod.profile("p");
consoleMod.profileEnd("p");
consoleMod.timeStamp("t");
const task = consoleMod.createTask("job");
console.log("createTask:", task.run(() => 40 + 2));

// --- node:module ---
moduleMod.syncBuiltinESMExports();
console.log("findSourceMap:", moduleMod.findSourceMap("/nonexistent.js"));
const sm = new moduleMod.SourceMap({
  file: "a.js",
  version: 3,
  sources: ["a.ts"],
  names: [],
  mappings: "",
});
console.log("SourceMap:", sm.payload.file, sm.payload.version);

// --- node:util ---
console.log("isBigIntObject:", util.types.isBigIntObject(1n), util.types.isBigIntObject(42));

// --- node:readline/promises Readline ---
const rl = new readlinePromises.Readline(process.stdout);
rl.cursorTo(0, 0).moveCursor(1, 0).clearLine(0).clearScreenDown().rollback();
await rl.commit();
console.log("readline Readline ok");

// --- node:stream Readable iterator helpers ---
const r1 = stream.Readable.from([1, 2, 3, 4, 5, 6]);
const arr1 = await r1
  .filter((x: number) => x % 2 === 0)
  .map((x: number) => x * 10)
  .toArray();
console.log("filter+map+toArray:", JSON.stringify(arr1));

const r2 = stream.Readable.from([10, 20, 30, 40, 50]);
const arr2 = await r2.drop(1).take(3).toArray();
console.log("drop+take:", JSON.stringify(arr2));

const r3 = stream.Readable.from([1, 2, 3, 4]);
const sum = await r3.reduce((acc: number, x: number) => acc + x, 0);
console.log("reduce:", sum);

const seen: number[] = [];
await stream.Readable.from([7, 8, 9]).forEach((x: number) => {
  seen.push(x);
});
console.log("forEach:", JSON.stringify(seen));

console.log("some:", await stream.Readable.from([1, 3, 5, 6]).some((x: number) => x % 2 === 0));
console.log("every:", await stream.Readable.from([2, 4, 6]).every((x: number) => x % 2 === 0));
console.log("find:", await stream.Readable.from([1, 4, 9, 16]).find((x: number) => x > 5));

const flat = await stream.Readable.from([1, 2, 3]).flatMap((x: number) => [x, x * 10]).toArray();
console.log("flatMap:", JSON.stringify(flat));

// Readable.fromWeb + Writable.fromWeb
const webR = new ReadableStream<Uint8Array>({
  start(controller) {
    controller.enqueue(new TextEncoder().encode("hello "));
    controller.enqueue(new TextEncoder().encode("web"));
    controller.close();
  },
});
const nodeR = stream.Readable.fromWeb(webR);
const chunks = await nodeR.toArray();
console.log("fromWeb:", Buffer.concat(chunks).toString("utf8"));
