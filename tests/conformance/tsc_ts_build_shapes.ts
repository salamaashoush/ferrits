// A `continue` in a `switch` case is the enclosing loop's, a module binding
// narrowed past `undefined` reaches `Atomics`, and a method called on a
// value only ever `undefined`, in a branch never taken, still compiles.
function skip(text: string, pos: number, stop = false): number {
  const length = text.length;
  for (;;) {
    if (pos >= length) return pos;
    const ch = text.charCodeAt(pos);
    switch (ch) {
      case 10:
        pos++;
        if (stop) return pos;
        continue;
      case 32:
        pos++;
        continue;
    }
    return pos;
  }
}
console.log(skip("  \n x", 0), skip("\n\nx", 0, true));
let c: Int32Array | undefined = undefined;
function share(x: Int32Array | undefined): number {
  if (x !== undefined) { c = x; return 0; }
  if (c !== undefined) return Atomics.load(c, 0);
  return -1;
}
console.log(share(undefined), share(new Int32Array(new SharedArrayBuffer(8))), share(undefined));
const shared = true;
class Revival { result(x: number): number { return x + 1; } }
const revival = shared ? undefined : new Revival();
const pick = (x: number): number => (revival === undefined ? x * 2 : revival.result(x));
console.log(pick(4));
