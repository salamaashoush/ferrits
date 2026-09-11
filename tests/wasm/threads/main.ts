// A threaded module hosted by the reader: `wasi.thread-spawn` is a thread of
// the host running the module's `wasi_thread_start`, and the shared memory is
// one buffer every thread adds into. Sixteen rounds of sixty-four threads,
// each round waited out inside the module, so a spawn whose answer went wrong
// shows as `-1` rather than as a hang: the host once read the thread's id
// back through a block the thread had already freed, which under load was a
// spawn wasi-libc took as failed.
//
// `x.wat` beside the bytes is the source, assembled with `wasm-tools parse`.
// `main.reference.ts` is the same sums written for node, which runs no
// wasi-threads module.
import * as m from "./x.wasm";

let total = 0;
for (let round = 0; round < 16; round++) {
  const got = m.run(64);
  if (got !== (64 * 65) / 2) console.log("round " + round + ": " + got);
  total += got;
}
console.log("total " + total);
