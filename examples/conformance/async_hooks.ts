// bun-diverges: bun's own inspector quotes a string with `"` where node uses
// `'` and breaks an object across lines at a width node keeps on one. The
// values are the same values; what differs is how the two engines print one,
// which `examples/conformance/inspect.ts` already records. node is the
// contract.
// `node:async_hooks`, of which `AsyncLocalStorage` is what a framework
// actually uses: a value that follows a task across an `await`.
//
// The rule node states is that a callback sees the context that was in force
// where it was *scheduled*, not where it runs, and every line here is a
// consequence of that: two async calls started under different stores each see
// their own after they resume, a timer sees the store that was current when it
// was armed, and a store is put back when the body that entered it throws.
//
// What is not here is the hook surface. `createHook`, `executionAsyncId` and
// the two id members on a resource are declared and refused by name, because
// they need a registry of live resources that nothing else would read and an
// id that is always zero would be worse than saying so.
import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";

interface Ctx {
  id: number;
  label: string;
}

const als = new AsyncLocalStorage<Ctx>();

// Nothing entered, so nothing to read.
console.log(als.getStore());

// Nested, which is what makes the context a chain rather than a slot: the
// inner one is put back when it returns.
als.run({ id: 1, label: "outer" }, () => {
  console.log(als.getStore());
  als.run({ id: 2, label: "inner" }, () => {
    console.log(als.getStore());
  });
  console.log(als.getStore());
});
console.log(als.getStore());

// The body's answer is the call's answer, which is what makes `run` worth
// having over `enterWith`.
const doubled = als.run({ id: 3, label: "third" }, (): number => {
  const s = als.getStore();
  return s ? s.id * 2 : -1;
});
console.log(doubled);

// A body that throws still puts the store back. Getting this wrong is not
// visible until something catches, which is why it is here.
try {
  als.run({ id: 4, label: "fourth" }, () => {
    throw new Error("from inside the scope");
  });
} catch (e) {
  console.log((e as Error).message, als.getStore());
}

// `exit` runs a body with every store out of scope, and puts them back.
als.run({ id: 5, label: "fifth" }, () => {
  als.exit(() => {
    console.log("exited", als.getStore());
  });
  console.log("back", als.getStore());
});

// Arguments after the callback are handed to it, which is how a body reaches a
// value without closing over it.
const named = als.run({ id: 6, label: "sixth" }, (prefix: string): string => {
  const s = als.getStore();
  return prefix + (s ? s.label : "none");
}, "label=");
console.log(named);

// The store survives an `await`, and two calls started under different stores
// do not see each other's. This is the whole point of the mechanism.
async function readAfterAwait(): Promise<string> {
  await new Promise<void>((resolve) => {
    setTimeout(() => resolve(), 1);
  });
  const s = als.getStore();
  return s ? s.label : "none";
}

// A timer sees the store that was current when it was armed, not the one that
// is current when it fires.
function armed(): void {
  als.run({ id: 8, label: "armed" }, () => {
    setTimeout(() => {
      const s = als.getStore();
      console.log("timer", s ? s.label : "none");
    }, 1);
  });
}

// An `AsyncResource` is the same context under node's other name: it captures
// the one in force where it was made, and `runInAsyncScope` puts it back.
function resourced(): void {
  const outside = new AsyncResource("made-outside");
  als.run({ id: 9, label: "ninth" }, () => {
    outside.runInAsyncScope(() => {
      console.log("resource", als.getStore());
    });
    console.log("after", als.getStore());
  });
}

async function main(): Promise<void> {
  const a = als.run({ id: 7, label: "seventh-a" }, () => readAfterAwait());
  const b = als.run({ id: 7, label: "seventh-b" }, () => readAfterAwait());
  console.log(await a, await b);
  armed();
  resourced();
  // A storage that has been disabled reads back nothing, whatever is entered.
  const off = new AsyncLocalStorage<Ctx>();
  off.run({ id: 10, label: "tenth" }, () => {
    console.log("before disable", off.getStore());
  });
  off.disable();
  off.run({ id: 11, label: "eleventh" }, () => {
    console.log("after disable", off.getStore());
  });
  // A storage held as `T | null`, which is a nullable pointer rather than a
  // boxed one. A type that carries another type has no row in `ty::BUILTINS`
  // and has to say so in `Ty::is_ptr` itself, and this one did not: the
  // optional was laid out as a box holding a double and the store went in as
  // a pointer, which is IR that does not verify.
  // A store that is a `number` rather than a pointer. Its bits go straight
  // into the frame's value slot with no operations beside them, which is why
  // the read is a helper of its own: a stored `0` and no frame at all are the
  // same word, so only the walk can say which it found.
  const ids = new AsyncLocalStorage<number>();
  console.log("number outside", ids.getStore());
  ids.run(7, () => {
    console.log("number inside", ids.getStore());
    ids.run(0, () => {
      console.log("number zero", ids.getStore());
    });
    console.log("number back", ids.getStore());
  });
  console.log("number after", ids.getStore());

  const maybe: AsyncLocalStorage<Ctx> | null = new AsyncLocalStorage<Ctx>();
  console.log("nullable", maybe === null ? "none" : "some");
  if (maybe !== null) {
    maybe.run({ id: 12, label: "twelfth" }, () => {
      console.log("through nullable", maybe.getStore());
    });
  }
}

main();
export {};
