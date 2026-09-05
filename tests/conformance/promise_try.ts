// `Promise.try`, which is ES2025 and was the last of that edition left here.
//
// It runs its callback now rather than in a later turn, which is the whole of
// what it is for: a function that may throw synchronously or may answer a
// promise has one shape of error handling instead of two. The alternative a
// program writes without it is `new Promise(r => r(f()))`, which does not
// catch a synchronous throw, or an `async` wrapper, which costs a turn.

async function main(): Promise<void> {
  // The body runs before the call returns, so "body" is printed before
  // "after". That is what separates this from `Promise.resolve().then(f)`.
  const order: string[] = [];
  const first = Promise.try((): number => {
    order.push("body");
    return 1;
  });
  order.push("after");
  order.push("value:" + String(await first));
  console.log("order   ", order.join(" "));

  // A synchronous throw becomes a rejection rather than escaping the call.
  try {
    await Promise.try((): number => {
      throw new Error("sync");
    });
  } catch (e) {
    console.log("sync    ", (e as Error).name, (e as Error).message);
  }

  // What is thrown need not be an `Error`, and the rejection carries whatever
  // it was: the value travels with its own counting operations exactly as it
  // does through any other throw, which is why the runtime takes the pair
  // rather than a type. A catch binding is an `unknown` now, so the difference
  // is observable; `examples/conformance/thrown_values.ts` is where the whole
  // of that is held against node.
  try {
    await Promise.try((): number => {
      throw "not an error";
    });
  } catch (e) {
    console.log("value   ", typeof e, e);
  }

  // A callback that already answers a promise has its own returned rather than
  // a second one wrapped round it, so this is a promise of a number and not of
  // a promise. It holds for the rejecting case too: an `async` callback that
  // throws rejects its own promise rather than throwing here.
  console.log("async   ", await Promise.try(async (): Promise<number> => 5));
  try {
    await Promise.try(async (): Promise<number> => {
      throw new Error("async");
    });
  } catch (e) {
    console.log("asyncErr", (e as Error).name, (e as Error).message);
  }

  // Everything after the callback is the callback's own argument.
  console.log("args    ", await Promise.try((a: number, b: number): number => a + b, 2, 3));
  console.log("string  ", await Promise.try((): string => "hi"));
}

void main();
