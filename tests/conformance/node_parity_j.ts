// Wave J: Node.js Parity (`node:async_hooks`, `node:worker_threads`, `node:fs.Utf8Stream`, `node:buffer.resolveObjectURL`, `node:process.moduleLoadList`)
import * as asyncHooks from "node:async_hooks";
import * as workerThreads from "node:worker_threads";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as bufferMod from "node:buffer";

// --- node:async_hooks AsyncResource lifecycle ---
const ar = new asyncHooks.AsyncResource("TEST");
console.log("AsyncResource ids positive:", ar.asyncId() > 0, ar.triggerAsyncId() >= 0);
const same = ar.emitDestroy();
console.log("AsyncResource emitDestroy returns self:", same.asyncId() === ar.asyncId());

// --- node:worker_threads transferability & BroadcastChannel ---
const obj = { a: 1 };
console.log("untransferable before:", workerThreads.isMarkedAsUntransferable(obj));
workerThreads.markAsUntransferable(obj);
console.log("untransferable after:", workerThreads.isMarkedAsUntransferable(obj));
workerThreads.markAsUncloneable({ b: 2 });

const bc1 = new workerThreads.BroadcastChannel("wave-j-ch");
const bc2 = new workerThreads.BroadcastChannel("wave-j-ch");
bc1.close();
bc2.close();
console.log("BroadcastChannel ok");

// --- node:fs Utf8Stream ---
const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "ferrits-wave-j-"));
const outFile = path.join(tmpDir, "utf8.log");
const u8s = new fs.Utf8Stream({ dest: outFile, append: false, sync: true });
u8s.write("line1\n");
u8s.write("line2\n");
u8s.flushSync();
u8s.end();
console.log("Utf8Stream content:", JSON.stringify(fs.readFileSync(outFile, "utf8")));
fs.rmSync(tmpDir, { recursive: true, force: true });

// --- node:buffer resolveObjectURL ---
console.log("resolveObjectURL:", bufferMod.resolveObjectURL("blob:nodedata:00000000-0000-0000-0000-000000000000"));

// --- node:process moduleLoadList ---
console.log("process.moduleLoadList isArray:", Array.isArray(process.moduleLoadList));
