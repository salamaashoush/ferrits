// `Array.fromAsync`, ES2026's last member here.
//
// A promise of an array drained from a source that hands its values over one
// at a time. The drain is a coroutine of its own rather than a loop where the
// call is written: the member answers its promise from synchronous code, so a
// drain built into the caller would run every wait in the caller's turn and
// settle before the caller had the promise back. `taskGroup` is built the same
// way and for the same reason.
//
// What it drains is the five sources `for await` already walks and an array
// besides, which is one list rather than one per consumer. Every step is
// waited on, so a source of promises answers what they settled with, and a
// mapper's own result is waited on by the same rule: that is what makes an
// `async` mapper answer `U[]` and not `Promise<U>[]`.

async function* counting(n: number): AsyncGenerator<number> {
  for (let i = 0; i < n; i++) {
    await Promise.resolve(0);
    yield i;
  }
}

async function* failing(): AsyncGenerator<string> {
  yield "one";
  throw new Error("the source stopped");
}

async function main(): Promise<void> {
  console.log((await Array.fromAsync(counting(4))).join(","));

  // An array of values, and an array of promises. Both are the same walk: the
  // element is waited on whether or not it is a promise.
  console.log((await Array.fromAsync([10, 20, 30])).join(","));
  console.log(
    (await Array.fromAsync([Promise.resolve("a"), Promise.resolve("b")])).join(","),
  );

  // The mapper takes the value and its index, and may be `async`.
  console.log(
    (await Array.fromAsync(counting(3), (v: number, i: number): number => v * 10 + i))
      .join(","),
  );
  console.log(
    (await Array.fromAsync(["x", "y"], async (v: string, i: number): Promise<string> => {
      await Promise.resolve(0);
      return v + i;
    })).join(","),
  );

  // A stream is one of the five, and is locked for the length of the drain.
  const stream = new ReadableStream<string>({
    start(c: ReadableStreamDefaultController<string>): void {
      c.enqueue("first");
      c.enqueue("second");
      c.close();
    },
  });
  console.log((await Array.fromAsync(stream)).join(","));

  // A source that throws rejects the promise rather than answering a short
  // array, and so does an element that is a rejected promise.
  try {
    await Array.fromAsync(failing());
  } catch (e) {
    console.log("caught", e instanceof Error ? e.message : String(e));
  }
  try {
    await Array.fromAsync([Promise.resolve(1), Promise.reject(new Error("no"))]);
  } catch (e) {
    console.log("caught", e instanceof Error ? e.message : String(e));
  }

  // The promise comes back before the drain has run, which is the whole reason
  // the drain is a coroutine: "after the call" is printed in the turn the call
  // was made in and every value arrives later.
  const order: string[] = [];
  const pending = Array.fromAsync(counting(2));
  order.push("after the call");
  for (const v of await pending) {
    order.push("value " + v);
  }
  console.log(order.join(" | "));
}

await main();

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
