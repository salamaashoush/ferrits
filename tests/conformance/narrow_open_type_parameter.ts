// A test that leaves a type parameter met with `{}`, which is what `!= null`
// makes of one, is whatever the instance's argument is: the check stage types
// a generic body once, so the parameter is open there and narrowing it must
// keep every present part of the declared type rather than one of them.
type Callback = (err?: Error | null) => void;

function end<W>(chunk: W | string | Uint8Array | Callback | null | undefined, cb?: Callback): string {
  if (typeof chunk === "function") {
    cb = chunk as Callback;
    chunk = null;
  }
  let out = "none";
  if (chunk != null) out = typeof chunk;
  if (cb) cb();
  return out;
}

function present<W>(c: W | Callback | null): string {
  if (typeof c !== "function" && c != null) return typeof c;
  return "absent";
}

class Sink<W> {
  end(chunk?: W | string | Callback | null): string { return end<W>(chunk); }
}

console.log(end<number>(3));
console.log(end<number>("s"));
console.log(end<number>(() => console.log("called")));
console.log(end<number>(null));
console.log(end<boolean>(true));
console.log(present<number>(7), present<string>("x"), present<number>(null));
console.log(new Sink<number>().end(4), new Sink<number>().end("t"), new Sink<number>().end());

// The other direction: a parameter bounded by a class, tested out of a union
// with a function and returned early on it, is the instance's argument after.
function size<B extends Uint8Array>(b: B | ((n: number) => void)): number {
  if (typeof b === "function") {
    b(0);
    return -1;
  }
  return b.byteLength;
}
console.log(size<Buffer>(Buffer.alloc(5)), size<Uint8Array>(new Uint8Array(3)), size<Buffer>((n) => console.log("cb", n)));
