// A `new Promise` executor that throws rejects the promise it was building,
// directly or from a function it called, and a throw after the executor has
// already settled the promise changes nothing.
function fail(n: number): void {
  if (n > 0) throw new RangeError(`bad ${n}`);
}

function report(name: string, p: Promise<number>): Promise<void> {
  return p.then(
    (v) => console.log(name, "fulfilled", v),
    (e) => console.log(name, "rejected", e instanceof Error ? `${e.name}: ${e.message}` : String(e)),
  );
}

const direct = new Promise<number>(() => {
  throw new TypeError("direct");
});
const called = new Promise<number>((resolve) => {
  fail(3);
  resolve(1);
});
const resolvedFirst = new Promise<number>((resolve) => {
  resolve(7);
  throw new Error("ignored");
});
const rejectedFirst = new Promise<number>((_resolve, reject) => {
  reject(new Error("first"));
  throw new Error("second");
});
const notAnError = new Promise<number>(() => {
  throw "a string";
});

console.log("constructed");
await report("direct", direct);
await report("called", called);
await report("resolvedFirst", resolvedFirst);
await report("rejectedFirst", rejectedFirst);
await report("notAnError", notAnError);

export {};
