// A property set to null and then written by a call is read again after
// the call: the check stage narrows the property to `null` across it, which
// is unsound, so the read is never folded to the constant it was.

class S { chunk: string | null = null; }
function fill(s: S): void { s.chunk = "set"; }
function f(s: S): string {
  s.chunk = null;
  fill(s);
  if (s.chunk == null) return "stale";
  return s.chunk;
}
console.log(f(new S()));
