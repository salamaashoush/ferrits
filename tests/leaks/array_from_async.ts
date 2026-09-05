// What `Array.fromAsync` still holds once the promise has settled.
//
//   ./target/release/tsllvm --stats examples/leaks/array_from_async.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// A turn here allocates a frame, a task, the promise the member answers, one
// step promise per value and the array itself, and the drain is a coroutine
// rather than code in the caller, so the frame outlives the call that made it
// and is released by the step that ends the body. The counted cases are the
// ones to watch: a string element goes into the array through a slot, and a
// mapper's answer is waited on before it gets there.

async function* lines(tag: string): AsyncGenerator<string> {
  for (let i = 0; i < 3; i++) {
    await Promise.resolve(0);
    yield tag + i;
  }
}

async function main(): Promise<void> {
  const turns = Number(process.argv[2] ?? "20000");
  let seen = 0;

  for (let n = 0; n < turns; n++) {
    const drained = await Array.fromAsync(lines("a" + n));
    seen += drained.length + drained[0]!.length;
  }

  // An array source, whose elements are waited on one at a time, and one of
  // promises, whose values the drain takes over from them.
  for (let n = 0; n < turns; n++) {
    const values = await Array.fromAsync(["b" + n, "c" + n]);
    seen += values.length;
    const settled = await Array.fromAsync([Promise.resolve("d" + n)]);
    seen += settled[0]!.length;
  }

  // A mapper, which is a closure called per value and whose own answer is
  // waited on before the array takes it.
  for (let n = 0; n < turns; n++) {
    const mapped = await Array.fromAsync(
      lines("e" + n),
      async (v: string, i: number): Promise<string> => {
        await Promise.resolve(0);
        return v + i;
      },
    );
    seen += mapped.length;
  }

  console.log("seen:", seen);
}

await main();
export {};
