// `Promise.all` and `Promise.race` let the loop run everything else, and
// settle exactly as many microtasks late as node's do.
//
// Both used to drive a nested `pump_once` from the call, which is concurrency
// and not scheduling: an `async` body doing `await Promise.all(...)` held the
// loop until the last input arrived, so a task beside it never ran. Node
// attaches a reaction to each input and returns a pending promise, and the
// `await` on it parks like any other. That is a difference a program can see,
// and the two halves below are the two ways it showed.
//
// A group is a registration now: each input carries a list of the groups it is
// an input of, the settle tells them, and the one that completes queues a
// microtask that settles the output. A list rather than a pointer because a
// promise may be in more than one group, which node takes and which used to
// fall back to a scan of every input after every turn.

const order: string[] = [];

function later(ms: number, tag: string): Promise<string> {
  return new Promise<string>((res) => {
    setTimeout(() => {
      order.push(tag);
      res(tag);
    }, ms);
  });
}

// Two tasks that have to interleave. The one waiting on a group must not stop
// the one waiting on a timer.
const grouped = async (): Promise<void> => {
  order.push("group-start");
  const got = await Promise.all([later(30, "a"), later(10, "b")]);
  order.push("group-done:" + got.join(","));
};

const beside = async (): Promise<void> => {
  order.push("beside-start");
  await later(20, "c");
  order.push("beside-done");
};

setTimeout(() => order.push("t0"), 0);
await Promise.all([grouped(), beside()]);
console.log(order.join(" "));

// How many microtasks late the output settles, which is two: one for the
// reaction on the last input and one for the `await` on the result. A bare
// `await` of a settled promise is one, so `all` lands between the first and
// the second of the chain beside it.
const ticks: string[] = [];
const one = Promise.resolve(1);
const two = Promise.resolve(2);

const viaAll = async (): Promise<void> => {
  await Promise.all([one, two]);
  ticks.push("all");
};
const viaRace = async (): Promise<void> => {
  await Promise.race([one, two]);
  ticks.push("race");
};
const chain = async (): Promise<void> => {
  await one;
  ticks.push("t1");
  await one;
  ticks.push("t2");
  await one;
  ticks.push("t3");
};

viaAll();
viaRace();
chain();
Promise.resolve()
  .then(() => ticks.push("m1"))
  .then(() => ticks.push("m2"))
  .then(() => ticks.push("m3"));
await new Promise<void>((res) => setTimeout(res, 10));
console.log(ticks.join(" "));

// A rejection is the group's answer as soon as it arrives, and the inputs
// after it are still handled: none of them is reported as unhandled.
const failing = async (): Promise<void> => {
  try {
    await Promise.all([later(20, "d"), Promise.reject(new Error("no")), later(5, "e")]);
    console.log("did not throw");
  } catch (err) {
    console.log("threw:", (err as Error).message);
  }
};
await failing();

// One promise in two groups at once, which is what the list is for.
// Both are registered before it settles, which is the case a single pointer
// on the promise could not hold and which used to fall back to the scan.
const shared = later(5, "f");
const viaGroup = Promise.all([shared]);
const viaFirst = Promise.race([shared]);
console.log((await viaGroup).join(","), await viaFirst);

// An empty `all` settles at once, which is JavaScript's answer rather than
// this implementation's. An empty race never settles, so there is nothing to
// print for it.
const none: Promise<string>[] = [];
console.log((await Promise.all(none)).length);

// `any` and `allSettled` answer with a layout only the compiler knows, so each
// is the wait and then a coroutine written for the call: the wait registers
// like the two above and the coroutine builds the value once it settles.
const settledOrder: string[] = [];
const settling = async (): Promise<void> => {
  const rs = await Promise.allSettled([later(30, "g"), Promise.reject(new Error("h"))]);
  for (const r of rs) {
    settledOrder.push(r.status === "fulfilled" ? "ok:" + r.value : "bad:" + r.reason.message);
  }
};
const alongside = async (): Promise<void> => {
  await later(10, "i");
  settledOrder.push("alongside");
};
await Promise.all([settling(), alongside()]);
console.log(settledOrder.join(" "));

// `any` answers the first to *fulfil in time* rather than the lowest index,
// which is why the winner travels from the group rather than being scanned
// for afterwards.
const slowOk: Promise<string> = later(30, "j");
const fastOk: Promise<string> = later(10, "k");
console.log("any:", await Promise.any([slowOk, fastOk]));

// And rejects with an `AggregateError` over every reason once none of them
// fulfils. Its `name` is the class's, which the constructor would have filled
// in and which this builds without running.
const noneOk: Promise<string>[] = [
  Promise.reject(new Error("p")),
  Promise.reject(new Error("q")),
];
try {
  await Promise.any(noneOk);
  console.log("did not throw");
} catch (e) {
  const agg = e as AggregateError;
  console.log(agg.name, "|", agg.message, "|", agg.errors.map((r) => r.message).join(","));
}

// A top-level `await` above needs this file to be a module, and it has
// nothing to import.
export {};
