// `throw` and the `catch` that takes it, which is the one shape where the
// cost was the unwinder rather than the work.
//
// A handler in the same frame needs no unwinder at all: `tsi_exc` is what the
// handler reads and the pad is a block in this function, so the raise is two
// stores and a jump rather than `_Unwind_RaiseException` and the
// `_Unwind_Find_FDE` search under it, which was 40% of a throw.
//
// The message is read in the handler so that nothing here can be optimised
// into a counter: the `Error` is allocated, thrown, caught and looked at.
const N = 2000000;
const start = Date.now();
let caught = 0;
let chars = 0;
for (let i = 0; i < N; i++) {
  try {
    throw new Error("x");
  } catch (e) {
    caught = caught + 1;
    if (e instanceof Error) chars = chars + e.message.length;
  }
}
console.log("throws:" + (Date.now() - start));
console.log("check:" + (caught + chars));
