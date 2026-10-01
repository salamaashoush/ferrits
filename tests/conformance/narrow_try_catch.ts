// Past a `try` with a handler, either the block or the handler ran to its
// end: what both assign holds after, and a handler that returns leaves what
// the block proved.

function place(ok: boolean): string {
  let p: string | undefined;
  try {
    if (!ok) throw new Error("no");
    p = "boot";
  } catch {
    p = "";
  }
  return p;
}
function size(ok: boolean): number {
  let n: number | undefined;
  try {
    if (!ok) throw new Error("no");
    n = 4;
  } catch {
    return 0;
  }
  return n + 1;
}
console.log(JSON.stringify(place(true)), JSON.stringify(place(false)), size(true), size(false));
