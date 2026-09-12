// Two timers due at the same moment, and the microtasks each one queues.
//
// Node drains the microtask queue between two timer callbacks, so the
// second timer runs after what the first queued: `t1 m1 t2 m2`. The busy
// wait is what makes both due by the time the loop looks, which a loaded
// machine does on its own and a page's turn does on most of them; the
// frame loop's pump once fired every due timer and drained afterwards,
// which printed `t1 t2 m1 m2` under `--target wasm32-browser`.

setTimeout(() => {
  console.log("t1");
  Promise.resolve().then(() => console.log("m1"));
  queueMicrotask(() => console.log("q1"));
}, 1);
setTimeout(() => {
  console.log("t2");
  Promise.resolve().then(() => console.log("m2"));
}, 2);
setTimeout(() => console.log("t3"), 3);

const until = performance.now() + 25;
while (performance.now() < until) {
  // Both timers are overdue once this ends.
}
console.log("waited");
