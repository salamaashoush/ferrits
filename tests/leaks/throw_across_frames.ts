// Reproduces the leak `NEXT.md` section 1 describes, so it can be measured
// rather than argued about. Not part of any suite: it answers correctly, and
// what is wrong with it is only visible in the allocator's numbers.
//
//   ./target/release/tsllvm --stats examples/leaks/throw_across_frames.ts -o /tmp/t
//   /tmp/t
//
// `live=` on the last line is what the program still holds at exit. It should
// be a few hundred bytes and is a few megabytes: 192 a throw, without bound.
//
// The shape matters. `held` and `also` are live *across* the call that throws
// past this frame, so their releases sit after that call and `longjmp` steps
// over them. Move the throw above them, or stop using them afterwards, and
// `rc.rs` releases them before the throw and nothing is lost.

function boom(n: number): number {
  if (n >= 0) { throw new Error("out"); }
  return n;
}

function inner(n: number): number {
  const held = "a string this frame owns " + String(n);
  const also = [n, n + 1, n + 2];
  boom(n);
  return held.length + also.length;
}

let caught = 0;
const turns = Number(process.argv[2] ?? "20000");
for (let i = 0; i < turns; i++) {
  try { inner(i); } catch (e) { caught = caught + 1; }
}
console.log("caught:" + caught);
