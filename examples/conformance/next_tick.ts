// `process.nextTick`, which runs ahead of the microtask queue and both ahead
// of any timer.
//
// A promise settled from one is what a library that defers a callback hands
// back, and awaiting it used to decide the program had deadlocked: a queued
// tick was not on the list of work a wait counts, so
// `await new Promise(done => process.nextTick(done))` exited 13 without a
// word. Five places asked that question and none of them counted ticks.
//
// Nothing here is at the top level. A module with a top-level `await` is
// evaluated as a promise job in node, which drains what was queued before the
// first suspension ahead of the tick queue; `ROADMAP.md` names that one.
const order: string[] = [];

async function run(): Promise<void> {
  setTimeout(() => { order.push("timer"); }, 0);
  Promise.resolve().then(() => { order.push("microtask"); });
  process.nextTick(() => { order.push("tick"); });
  queueMicrotask(() => { order.push("queued"); });

  // The wait this file exists for.
  await new Promise<void>((done) => {
    process.nextTick(() => { order.push("tick settles"); done(undefined); });
  });
  order.push("awaited");

  // A tick queued from a microtask runs after the microtasks already queued,
  // which is node's rule and not "the tick queue first, always".
  process.nextTick(() => { order.push("tick a"); });
  Promise.resolve().then(() => {
    order.push("micro b");
    process.nextTick(() => { order.push("tick c"); });
  });
  process.nextTick(() => { order.push("tick a2"); });

  await new Promise<void>((done) => { setTimeout(() => done(undefined), 5); });
  console.log(order.join(" "));
}

run();
