// An error's `stack` is a property a program may write, and what it wrote is
// what it reads back and what the error prints as: in brackets where the text
// has no frames, as it is where it has them, with the class named in front
// where the text opens with the error's name. Nothing else about the error
// moves, and the property never enumerates.
//
// Every stack printed here is one the program wrote. One nothing wrote has
// node's frames in it, which no two runs agree on.
export {};

class HttpError extends Error {
  status = 404;
}
class Validation extends Error {
  constructor(message: string) {
    super(message);
    this.name = "Validation";
  }
}

// Written and read back, with the message, the name and `toString` untouched.
const plain = new Error("outer");
plain.stack = "Error: inner";
console.log(plain.stack, "|", plain.message, "|", plain.name, "|", String(plain));
console.log(plain);
const typed = new TypeError("t");
typed.stack = "replaced";
console.log(typed.stack, "|", typed.message, "|", typed.name, "|", typed.toString());
console.log(typed, [typed], { e: typed });

// One error's stack handed to another, which is how a wrapper keeps the
// failure it wraps.
const inner = new RangeError("out of range");
const wrapped = new Error("wrapped");
if (inner.stack) wrapped.stack = inner.stack;
console.log(wrapped.stack === inner.stack, wrapped.message, "stack" in wrapped);
inner.stack = "RangeError: out of range (rewritten)";
wrapped.stack = inner.stack;
console.log(wrapped.stack);
console.log(wrapped);

// A subclass, one that names itself, and a stack that grows.
const http = new HttpError("missing");
http.stack = "HttpError: gone";
console.log(http.stack, http.status);
console.log(http);
http.stack = "Error: gone";
console.log(http);
const invalid = new Validation("bad");
invalid.stack = "Validation: worse";
invalid.stack += " still";
console.log(invalid.stack);
console.log(invalid);

// A stack that is not a header at all, and an empty one, which prints as an
// error with none.
const odd = new Error("m");
odd.stack = "nothing like a header";
console.log(odd);
odd.stack = "";
console.log(JSON.stringify(odd.stack), odd);

// An error the runtime made rather than the program.
try {
  JSON.parse("{");
} catch (e) {
  if (e instanceof Error) {
    e.stack = "SyntaxError: rewritten";
    console.log(e.stack, e.message.length > 0);
  }
}
try {
  decodeURIComponent("%");
} catch (e) {
  if (e instanceof URIError) {
    e.stack = e.name + ": kept";
    console.log(e.stack);
    console.log(e);
  }
}

// Through a throw and a catch, and out of a rejected promise.
function relabel(e: Error): Error {
  e.stack = "relabelled: " + e.message;
  return e;
}
try {
  throw relabel(new Error("thrown"));
} catch (e) {
  console.log((e as Error).stack);
  console.log(e);
}
await Promise.reject(relabel(new Error("rejected"))).catch((e: Error) => console.log(e.stack));

// Not a key, not in JSON, and not what a spread copies.
console.log(Object.keys(plain), JSON.stringify(plain), { ...plain });

// Several lines, at the top and under a key, where the lines after the first
// are indented to the value.
const lines = new Error("first");
lines.stack = "Error: first\nsecond line\nthird line";
console.log(lines.stack.split("\n").length);
console.log(lines);
console.log({ nested: { lines } });
console.log([lines, 1]);

// Frames, which are written as they are with no brackets round them, and the
// error's own properties after the last one.
const framed = new Error("with frames");
framed.stack = "Error: with frames\n    at one (file.ts:1:1)\n    at two (file.ts:2:2)";
console.log(framed);
console.log({ framed });
const coded = new HttpError("coded");
coded.stack = "HttpError: coded\n    at one (file.ts:1:1)";
console.log(coded);
console.log([coded]);

// A message with a line that reads like a frame is still the message.
const misleading = new Error("first\n    at nowhere");
misleading.stack = "Error: first\n    at nowhere";
console.log(misleading);

// A cause beside it, and the frames an error shares with its cause, which
// are written once.
const caused = new Error("top", { cause: plain });
caused.stack = "Error: top (rewritten)";
console.log(caused);
const shared = "\n    at a (f.ts:1:1)\n    at b (f.ts:2:2)\n    at c (f.ts:3:3)\n    at d (f.ts:4:4)\n    at e (f.ts:5:5)";
const root = new Error("root");
root.stack = "Error: root\n    at origin (f.ts:9:9)" + shared;
const outer = new Error("outer", { cause: root });
outer.stack = "Error: outer\n    at wrapper (f.ts:8:8)" + shared;
console.log(outer);

// A copy carries the stack it was copied with.
const copy = structuredClone(plain);
console.log(copy.stack, "|", copy.message, "|", copy === plain);
console.log(copy);
