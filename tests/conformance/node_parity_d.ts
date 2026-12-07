// Wave D: `node:async_hooks`, `node:diagnostics_channel`, `node:events`,
// `node:assert` & `node:assert/strict` parity conformance test.
import * as asyncHooks from "node:async_hooks";
import * as dc from "node:diagnostics_channel";
import * as events from "node:events";
import * as assert from "node:assert";
import * as strictAssert from "node:assert/strict";

// 1. node:async_hooks
console.log("providers:",
  asyncHooks.asyncWrapProviders.NONE,
  asyncHooks.asyncWrapProviders.PROMISE,
  asyncHooks.asyncWrapProviders.TCPWRAP,
  asyncHooks.asyncWrapProviders.VERIFYREQUEST,
);
const hook = asyncHooks.createHook({});
hook.enable();
hook.disable();
console.log("ids:", typeof asyncHooks.executionAsyncId(), typeof asyncHooks.triggerAsyncId(), typeof asyncHooks.executionAsyncResource());

// 2. node:diagnostics_channel BoundedChannel & Channel store bindings
const bc = dc.boundedChannel<{ id: number }>("wave-d-bc");
const seen: string[] = [];
bc.subscribe({
  start(msg) { seen.push("s:" + String(msg.id)); },
  end(msg) { seen.push("e:" + String(msg.id)); },
});
const res = bc.run({ id: 42 }, () => "ok");
console.log("bounded:", bc.hasSubscribers, res, seen.join(","));

const ch = dc.channel<{ req: string }>("wave-d-ch");
const als = new asyncHooks.AsyncLocalStorage<{ req: string }>();
ch.bindStore(als);
const got = ch.runStores({ req: "r1" }, () => als.getStore()?.req ?? "none");
console.log("runStores:", got, ch.unbindStore(als), ch.unbindStore(als));

// 3. node:events
const ear = new events.EventEmitterAsyncResource({ name: "my-emitter" });
let fired = 0;
ear.on("ping", () => { fired++; });
ear.emit("ping");
ear.emitDestroy();
console.log("events:", fired, typeof events.init);

// 4. node:assert & node:assert/strict
const ae = new assert.AssertionError({ message: "boom", actual: 1, expected: 2, operator: "strictEqual" });
console.log("AssertionError:", ae.name, ae.code, ae.actual, ae.expected, ae.operator, ae.generatedMessage, ae.message.startsWith("boom"));
const a = new assert.Assert({ strict: true });
a.ok(true);
a.strictEqual(10, 10);
a.deepStrictEqual({ a: [1, 2] }, { a: [1, 2] });
a.partialDeepStrictEqual({ a: 1, b: 2 }, { a: 1 });
a.match("hello", /ell/);
a.doesNotMatch("hello", /xyz/);
a.throws(() => { throw new Error("x"); });
a.doesNotThrow(() => {});
await a.rejects(async () => { throw new Error("y"); });
await a.doesNotReject(async () => {});
const sa = new strictAssert.Assert();
sa.equal(5, 5);
console.log("assert classes: ok");
