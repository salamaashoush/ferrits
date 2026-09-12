// A parameter the body assigns again. It arrives borrowed, the caller holding
// it for the call, and a body that only reads it needs no reference of its
// own; one that writes it holds whatever it wrote, which is an owned string
// here, and has to let that go. Marked borrowed all the same, `p = p + "x"`
// left every string it built for the process to reclaim, 128 bytes a turn.
//
// Three shapes of the write: an append, a fresh value from a call, and a copy
// of another parameter, whose reference is the caller's and must not be
// released as the body's own.
function appended(p: string, n: number): number {
  p = p + "x";
  return p.length + n;
}
function replaced(p: string, n: number): number {
  p = String(n);
  return p.length;
}
function copied(p: string, q: string, n: number): number {
  if (n % 2 === 0) p = q;
  return p.length;
}
const turns = Number(process.argv[2] ?? "1000");
let total = 0;
for (let i = 0; i < turns; i++) {
  total += appended("abc", i) + replaced("abc", i) + copied("abc", "defgh", i);
}
console.log(total);
