// `await` of a promise that rejects, caught in the same frame.
//
// A rejection crossing `ts_await_value` had to go through the unwinder, and
// `perf` put 40% of the call in `_Unwind_RaiseException` and the
// `_Unwind_Find_FDE` search under it: a search for a handler the compiler had
// already found, since `Term::Await` carries the pad it would unwind into.
// The helper reports the outcome through a flag now and the caller branches.
//
// The message is read in the handler so that nothing here can be optimised
// into a counter: the `Error` is allocated, the promise rejects with it, the
// `await` raises and the handler looks at it.
const N = 300000;
const start = Date.now();
let caught = 0;
let chars = 0;
async function run(): Promise<void> {
  for (let i = 0; i < N; i++) {
    try {
      await Promise.reject(new Error("x"));
    } catch (e) {
      caught = caught + 1;
      if (e instanceof Error) chars = chars + e.message.length;
    }
  }
}
await run();
console.log("awaitthrow:" + (Date.now() - start));
console.log("check:" + (caught + chars));
