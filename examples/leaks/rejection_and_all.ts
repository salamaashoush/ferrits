// What a rejection and a `Promise.all` still hold once they are over.
//
//   ./target/release/tsllvm --stats examples/leaks/rejection_and_all.ts -o /tmp/t
//   /tmp/t 1000 ; /tmp/t 2000
//
// `live=` has to be the same at both sizes. Four separate leaks lived here,
// and each one is a line in this file:
//
//   - A value whose last read is a call's argument was released on the way
//     back from the call and not on the way out of it. `await` of a promise
//     that rejects takes the unwind edge every single time, so the promise,
//     the error it carried and that error's message went with it, once per
//     rejection. That was in the release pass rather than the runtime, so it
//     was every throwing call and not only this one.
//   - `Promise.all` built its output array, handed it to the promise that
//     takes a reference of its own, and never released the one it was holding.
//   - That output array was built with the *input* array's element operations,
//     so it counted its contents as promises. Nothing noticed while the array
//     was never released; releasing it ran `ts_promise_drop` over a row of
//     doubles.
//   - `ts_await_value` hands a value over with a reference already taken, and
//     `Promise.all` took a second one for the array. Every counted element of
//     every result was therefore held for ever.
//
// The last two only show with a counted element type, which is why the string
// and array cases are here and not just the number one.

async function num(i: number): Promise<number> {
  return i * 2;
}

async function str(i: number): Promise<string> {
  return "value " + i;
}

async function arr(i: number): Promise<number[]> {
  return [i, i + 1, i + 2];
}

async function bad(m: string): Promise<number> {
  throw new Error(m);
}

async function run(n: number): Promise<number> {
  let acc = 0;
  for (let i = 0; i < n; i++) {
    // A rejection that is awaited and caught. The unwind edge out of the
    // `await` is the one that used to release nothing.
    try {
      await bad("rejected " + i);
    } catch (e) {
      acc = acc + (e instanceof Error ? e.message.length : 0);
    }

    // A rejection reached through `Promise.all`, which throws out of a C frame
    // that runs no cleanup of its own.
    try {
      await Promise.all([num(i), bad("all " + i), num(i + 1)]);
    } catch (e) {
      acc = acc + (e instanceof Error ? e.message.length : 0);
    }

    // Counted results, which are what the double count held on to.
    const ss = await Promise.all([str(i), str(i + 1)]);
    acc = acc + ss.join("").length;
    const as = await Promise.all([arr(i), arr(i + 1)]);
    acc = acc + as.length;
    const ns = await Promise.all([num(i), num(i + 1)]);
    acc = acc + ns.length;

    // `race` over a rejection, which reads the error without awaiting it.
    try {
      await Promise.race([bad("raced " + i)]);
    } catch (e) {
      acc = acc + (e instanceof Error ? e.message.length : 0);
    }

    // The reactions. Each is a task holding the source promise and the
    // callback in its frame, so what leaks if the frame is not released is one
    // of each per turn, and the strings inside them.
    acc = acc + (await str(i).then((s: string): string => s + "!")).length;
    acc = acc + (await bad("caught " + i).catch((e: Error): number => e.message.length));
    acc = acc + (await str(i).finally(() => { acc = acc + 0; })).length;
    try {
      await bad("rethrown " + i).finally(() => { acc = acc + 0; });
    } catch (e) {
      acc = acc + (e instanceof Error ? e.message.length : 0);
    }
  }
  return acc;
}

const turns = Number(process.argv[2] ?? "1000");
console.log("sum:", await run(turns));
export {};

// `Promise.resolve` of a value the expression just built, and `await` of one.
//
// The promise carries its value as raw bits, and converting a pointer to bits
// makes that conversion the value's last read: the release pass then puts the
// release there, before the promise it was on its way to has taken its own
// reference. Only a heap value shows it. A string literal's count is zero and
// releasing one does nothing, so `await Promise.resolve("x")` was fine and
// `await Promise.resolve("a" + b)` freed the string and resolved with it.
async function through(tag: string): Promise<string> {
  const once = await Promise.resolve("one" + tag);
  const twice = await Promise.resolve(once + "two");
  // An array is the other pointer shape, and a number is the one that has to
  // keep going over as bits because that is the only way a double fits.
  const items = await Promise.resolve([once, twice]);
  const n = await Promise.resolve(items.length);
  return twice + n;
}

async function resolved(): Promise<void> {
  let last = "";
  for (let i = 0; i < turns; i++) last = await through("" + i);
  console.log("resolved:", last.length > 0);
}

await resolved();
