// The six error classes ECMAScript names beside `Error`.
//
// Each is a subclass carrying no field of its own, so its layout is `Error`'s
// and the only thing distinguishing it is the vtable. Each gets a constructor
// rather than inheriting `Error`'s: `new RangeError("x").name` is
// `"RangeError"`, and the inherited constructor stores `"Error"`.

const built: Error[] = [
  new TypeError("t"),
  new RangeError("r"),
  new SyntaxError("s"),
  new ReferenceError("f"),
  new EvalError("e"),
  new URIError("u"),
];

for (const e of built) {
  console.log(e.name, e.message, e instanceof Error);
}

console.log(built[0] instanceof TypeError, built[0] instanceof RangeError);

// Caught at the base type and told apart by the vtable.
function classify(e: Error): string {
  if (e instanceof RangeError) return "range";
  if (e instanceof TypeError) return "type";
  if (e instanceof SyntaxError) return "syntax";
  return "plain";
}

function boom(n: number): number {
  if (n > 2) throw new RangeError("too big: " + n);
  if (n > 0) throw new TypeError("positive: " + n);
  return n;
}

for (const n of [0, 1, 3]) {
  try {
    console.log("ok " + boom(n));
  } catch (e) {
    if (e instanceof Error) console.log(classify(e), e.name + ": " + e.message);
  }
}

// A program's own subclass of one, which assigns over the name the
// synthesised constructor wrote.
class Arity extends RangeError {
  arity: number;
  constructor(n: number) {
    super("Invalid arity " + n);
    this.name = "Arity";
    this.arity = n;
  }
}

const a = new Arity(1);
console.log(a.name, a.message, a.arity, a instanceof RangeError, a instanceof Error);
console.log(classify(a));

// Rebuilt in a loop so the release path runs many times over.
let seen = 0;
for (let i = 0; i < 200; i++) {
  const e = i % 2 === 0 ? new RangeError("r" + i) : new TypeError("t" + i);
  seen = seen + e.name.length + e.message.length;
}
console.log("seen:", seen);
