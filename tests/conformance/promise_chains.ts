// `then`, `catch` and `finally` over a promise that can never fulfil, and a
// body nothing but its own call reaches.
//
// Two things this used to refuse that `tsc` accepts. `Promise.reject(e)` is a
// `Promise<never>`, and a `catch` handler answering with a value was compared
// against that and reported as a union with no representation: `never | R` is
// `R`, which is the one union that always has one. And an immediately-invoked
// function is a body nothing names, so the element representation fixpoint
// never walked it and a `number[]` the runtime filled inside one was a site it
// missed, which is a compile error rather than a rounded element.

const out: string[] = [];

const failed: Promise<never> = Promise.reject(new Error("e"));
await failed
  .catch((e: Error) => {
    out.push("catch:" + e.message);
    return 1;
  })
  .finally(() => out.push("finally"))
  .then((v) => out.push("then:" + v));
console.log(out.join(" "));

// A `Promise.all` inside an immediately-invoked async function, inside the
// argument array of another one. Nothing names either body.
const order: string[] = [];
await Promise.all([
  (async () => {
    const got = await Promise.all([Promise.resolve(1), Promise.resolve(2)]);
    order.push("inner:" + got.join("+"));
  })(),
  (async () => {
    order.push("sibling");
  })(),
]);
order.push("outer");
console.log(order.join(" "));

// The same through a plain function expression, and through one that answers
// an array of numbers the runtime filled.
const sums = await (async function (): Promise<number[]> {
  return await Promise.all([Promise.resolve(10), Promise.resolve(20)]);
})();
console.log(sums.join(","), sums[0]! + sums[1]!);

// A rejection out of a `catch` handler carries on down the chain.
const again: Promise<never> = Promise.reject(new Error("first"));
try {
  await again.catch((e: Error) => {
    throw new Error("from " + e.message);
  });
} catch (e) {
  console.log((e as Error).message);
}

// A callback that answers with a promise *chains*: the promise `then` hands
// back adopts it rather than settling with it, so every link below is a
// `Promise<number>` and not a promise of a promise. Without it the second link
// was handed a `Promise<number>` where its parameter said `number`.
const step = (n: number): Promise<number> => Promise.resolve(n + 1);
console.log(await Promise.resolve(0).then(step).then(step).then(step));

// And a handler does the same, so a `catch` can recover asynchronously.
const recover = (e: Error): Promise<number> => Promise.resolve(e.message.length);
const failing: Promise<number> = Promise.reject(new Error("abcd"));
console.log(await failing.catch(recover));

// A chained link that rejects rejects the chain.
const refuse = (n: number): Promise<number> => Promise.reject(new Error("at " + n));
try {
  await Promise.resolve(1).then(refuse);
} catch (e) {
  console.log((e as Error).message);
}

// Two microtasks late and not one, which is node's count: resolving a promise
// *with* a promise queues a job that goes and calls `then` on it, and the
// reaction that job registers is a second. So a chained link lands two ticks
// after an unchained one, which the chain beside it counts out.
const ticks: string[] = [];
const wrap = (n: number): Promise<number> => Promise.resolve(n);
Promise.resolve(1).then(wrap).then(() => ticks.push("chained"));
Promise.resolve(1).then((n) => n).then(() => ticks.push("plain"));
Promise.resolve()
  .then(() => ticks.push("m1"))
  .then(() => ticks.push("m2"))
  .then(() => ticks.push("m3"))
  .then(() => ticks.push("m4"))
  .then(() => ticks.push("m5"));
await new Promise<void>((res) => setTimeout(res, 10));
console.log(ticks.join(" "));

export {};
