// `node:events`' functions: `once` resolving, rejecting on `error` and on an
// abort, `on` stepped by `for await` and closed by its `break`, the listener
// queries, `setMaxListeners` and `addAbortListener`, and the statics that are
// those same functions.
import { EventEmitter, once, on, getEventListeners, getMaxListeners, setMaxListeners, listenerCount, addAbortListener } from "node:events";
const e = new EventEmitter();
setTimeout(() => e.emit("ready", 1, "a"), 1);
console.log(await once(e, "ready"));
setTimeout(() => e.emit("error", new Error("boom")), 1);
try { await once(e, "ready"); } catch (err: any) { console.log("once rejected", err.message); }
const ac = new AbortController();
setTimeout(() => ac.abort(), 1);
try { await once(e, "never", { signal: ac.signal }); } catch (err: any) { console.log(err.name, err.code, err.message); }
setTimeout(() => { e.emit("tick", 1); e.emit("tick", 2); e.emit("tick", 3); }, 1);
let n = 0;
for await (const args of on(e, "tick")) { console.log("tick", args); if (++n === 3) break; }
console.log(e.listenerCount("tick"), e.listenerCount("error"));
e.on("z", () => {});
console.log(getEventListeners(e, "z").length, getMaxListeners(e), listenerCount(e, "z"));
setMaxListeners(4, e); console.log(e.getMaxListeners());
const ac2 = new AbortController();
const d = addAbortListener(ac2.signal, () => console.log("aborted listener"));
ac2.abort();
d[Symbol.dispose](); console.log(EventEmitter.once === once, EventEmitter.on === on, EventEmitter.listenerCount === listenerCount);

// The module's own values, taken when it was loaded.
import events, { defaultMaxListeners, captureRejections, usingDomains } from "node:events";
events.defaultMaxListeners = 20;
console.log(defaultMaxListeners, events.defaultMaxListeners, captureRejections, usingDomains);
events.defaultMaxListeners = 10;
