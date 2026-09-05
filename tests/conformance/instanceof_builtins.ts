// `instanceof` where the right names a builtin type rather than a class, which
// is the only test that tells two object members of a union apart: `typeof`
// answers "object" for both, so a `string | ArrayBuffer | Blob` was decidable
// in one direction and stuck in the other.
//
// Both branches narrow, the way `typeof` does and unlike a class: the members
// are the set the union was declared with, so ruling one out leaves the rest.

function kind(x: string | ArrayBuffer | Blob): string {
  if (x instanceof ArrayBuffer) {
    return "arraybuffer " + x.byteLength;
  }
  if (x instanceof Blob) {
    return "blob " + x.size;
  }
  return "string " + x.length;
}

console.log(kind("hello"));
console.log(kind(new ArrayBuffer(12)));
console.log(kind(new Blob(["one", "two"])));

// The negative branch, where what survives is the rest of the union rather
// than nothing said.
function rest(x: string | ArrayBuffer | Blob): string {
  if (!(x instanceof ArrayBuffer)) {
    if (x instanceof Blob) {
      return "not-buffer blob " + x.size;
    }
    return "not-buffer string " + x.toUpperCase();
  }
  return "buffer " + x.byteLength;
}

console.log(rest("abc"));
console.log(rest(new Blob(["z"])));
console.log(rest(new ArrayBuffer(4)));

// A union of two object members with no primitive in it, which is the shape
// `typeof` could say nothing at all about.
function where(u: URL | Date): string {
  return u instanceof URL ? u.pathname : u.toISOString();
}

console.log(where(new URL("https://example.com/a/b?q=1")));
console.log(where(new Date(0)));

// Bytes, whose name is a width. Node's `Buffer` is a `Uint8Array` subclass, so
// one is an instance of both and the other of only itself.
function bytes(x: string | Uint8Array): number {
  return x instanceof Uint8Array ? x.length : x.length * 100;
}

console.log(bytes("abcd"), bytes(new Uint8Array([1, 2, 3])));
console.log(Buffer.from("hi") instanceof Uint8Array);
console.log(new Uint8Array([1]) instanceof Uint8Array);

// A test the declared type settles, and one it settles the other way.
const b = new Blob(["settled"]);
console.log(b instanceof Blob, b instanceof ArrayBuffer);

// An `unknown` answers from the box it carries rather than from a union.
const boxed: unknown = new Blob(["boxed"]);
console.log(boxed instanceof Blob, boxed instanceof URL);
const text: unknown = "not an object";
console.log(text instanceof Blob);

// Absence is an instance of nothing, so a union admitting it keeps the test.
function maybe(x: ArrayBuffer | undefined): boolean {
  return x instanceof ArrayBuffer;
}

console.log(maybe(undefined), maybe(new ArrayBuffer(1)));

// A narrowed member is usable as itself, including through a call.
function total(parts: (string | ArrayBuffer)[]): number {
  let n = 0;
  for (const p of parts) {
    if (p instanceof ArrayBuffer) {
      n += new Uint8Array(p).length;
    } else {
      n += p.length;
    }
  }
  return n;
}

console.log(total(["ab", new ArrayBuffer(3), "c", new ArrayBuffer(10)]));

// A promise, which is a promise at run time whatever it settles on: the type
// it carries is the checker's and no tag holds it, so the test is the tag and
// the narrowing keeps the member the union declared.
function settled(x: string | Promise<string>): string {
  return x instanceof Promise ? "promise" : x.toUpperCase();
}

console.log(settled("plain"));
console.log(settled(Promise.resolve("later")));

async function later(): Promise<number> {
  return 7;
}

const pending: unknown = later();
console.log(pending instanceof Promise, pending instanceof Blob);
console.log(Promise.resolve(1) instanceof Promise);
