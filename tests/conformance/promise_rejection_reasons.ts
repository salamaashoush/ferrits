// A promise rejects with whatever it is handed, and a handler reads the reason
// as it declares it: annotated, as that type; unannotated and only passed on
// or printed, as the value it is; unannotated and read for a member, as the
// `Error` that member belongs to. `Promise.reject`, an executor's `reject`
// and `withResolvers` all take any reason, `finally` hands one on untouched,
// and a list whose first promise can never fulfil takes its type from the
// rest.
export {};

Promise.reject("plain").catch((e) => console.log("string", e));
Promise.reject(42).catch((e: unknown) => console.log("number", e));
Promise.reject(new Error("m")).catch((e) => console.log("message", e.message));
Promise.reject(new TypeError("t")).catch((e) => console.log("typed", e instanceof TypeError, e.name));
new Promise<number>((_, reject) => reject(new RangeError("r"))).catch((e) => console.log("executor", e instanceof RangeError, e.message));
new Promise<number>((_, reject) => reject("from executor")).catch((e) => console.log("executor", e));
const pending = Promise.withResolvers<number>();
pending.reject({ code: 7 });
pending.promise.catch((e) => console.log("resolvers", e));
await Promise.reject("s").finally(() => console.log("finally")).catch((e) => console.log("after finally", e));
try {
  await new Promise<number>((_, reject) => reject(new Error("awaited")));
} catch (e) {
  console.log("awaited", (e as Error).message);
}
try {
  await Promise.any([Promise.reject(new Error("a")), Promise.reject(new Error("b"))]);
} catch (e) {
  console.log(e instanceof AggregateError, (e as AggregateError).errors.map((x) => x.message));
}
const first = [Promise.reject(new Error("never")), Promise.resolve(1)];
first[0]!.catch(() => 0);
console.log("sibling", (await first[1]!) + 1);
const settled = await Promise.allSettled([Promise.reject(new Error("x")), Promise.resolve(2)]);
for (const s of settled) console.log(s.status === "rejected" ? s.reason.message : s.value);

// `then`'s second callback is reached by a rejection of the promise and not by
// a throw from the first, and the chained promise settles with either's answer.
const second = await Promise.reject("r").then((v) => v, (e) => { console.log("second", e); return 5; });
console.log("second answered", second);
console.log("first", await Promise.resolve(2).then((v) => v * 10, () => -1));
console.log("union", await Promise.resolve(3).then((v) => `s${v}`, (e) => e.message.length));
try {
  await Promise.resolve(1).then(() => { throw new Error("from first"); }, () => console.log("not here"));
} catch (e) {
  console.log("first threw", (e as Error).message);
}
console.log("async second", await Promise.reject(new Error("xyz")).then(() => 1, async (e) => e.message.length));
