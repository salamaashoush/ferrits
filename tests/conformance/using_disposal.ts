// bun-diverges: bun's `SuppressedError` carries no message where node's says
// `An error was suppressed during disposal`. The class and the name are the
// same in both; the sentence is node's, which is what this compiler answers.
// What a `using` scope does on the way out, which is more than one thing.
//
// The scope is a block and not a function, and the disposals run in reverse
// declaration order on the normal path and on the throwing path alike. What
// happens when a disposal itself throws is the whole of the design: with
// nothing else in flight that error is what the scope leaves with, and with
// something already in flight the two become a `SuppressedError` whose `error`
// is the later of them and whose `suppressed` is the earlier.
//
// Each `using` opens a scope over what follows it rather than the whole block
// sharing one. That is what makes the order fall out instead of being
// arranged: the inner scope disposes the later resource and the outer one the
// earlier, and an error from the inner disposal is already in flight when the
// outer one runs, which is exactly what the pair is made out of. It also
// settles which resources are live where a scope is left by throwing, one per
// scope meaning the answer is always this one.
//
// `error` and `suppressed` are own properties of the instance and there is one
// `Error` class here, so what is thrown is that class with its `name` set, the
// same choice `JSON.parse` makes for a `SyntaxError`. Both properties are
// declared and refused by name in `crates/ferrits/src/api/dispose.rs`, so a program asking
// for one is told rather than answered.

class Handle {
  name: string;
  failing: boolean;

  constructor(name: string, failing: boolean) {
    this.name = name;
    this.failing = failing;
  }

  [Symbol.dispose](): void {
    console.log("  dispose", this.name);
    if (this.failing) {
      throw new Error("dispose " + this.name);
    }
  }
}

function outcome(label: string, run: () => void): void {
  console.log(label);
  try {
    run();
    console.log("  ->", "no throw");
  } catch (e) {
    const what = e instanceof Error ? e.name + ": " + e.message : String(e);
    console.log("  ->", what);
  }
}

outcome("order", () => {
  using a = new Handle("a", false);
  using b = new Handle("b", false);
  console.log("  body");
});

outcome("body throws", () => {
  using a = new Handle("a", false);
  using b = new Handle("b", false);
  throw new Error("body");
});

outcome("dispose throws, body did not", () => {
  using a = new Handle("a", false);
  using b = new Handle("b", true);
});

outcome("dispose throws while one is in flight", () => {
  using a = new Handle("a", false);
  using b = new Handle("b", true);
  throw new Error("body");
});

outcome("both disposals throw", () => {
  using a = new Handle("a", true);
  using b = new Handle("b", true);
});

outcome("null and undefined dispose nothing", () => {
  using x = null;
  using y = undefined;
  console.log("  body", x, y);
});

// Every other way out of the scope owes the same disposal, which is what makes
// this a scope exit rather than a statement after the last one.
function early(): string {
  using a = new Handle("early", false);
  return a.name;
}
console.log("return", early());

function looped(): void {
  for (let i = 0; i < 3; i++) {
    using turn = new Handle("turn" + String(i), false);
    if (i === 1) {
      continue;
    }
    if (i === 2) {
      break;
    }
    console.log("  turn", i);
  }
}
console.log("loop");
looped();

// A block is a scope, so the closing brace is where the disposal is; the outer
// resource outlives it.
function nested(): void {
  using outer = new Handle("outer", false);
  {
    using inner = new Handle("inner", false);
    console.log("  inside");
  }
  console.log("  between");
}
console.log("nested");
nested();

// And inside an `async` function, where the body suspends and comes back on
// another turn before the scope ends.
async function suspended(): Promise<number> {
  using held = new Handle("awaited", false);
  const v = await Promise.resolve(4);
  console.log("  awaited", v, held.name);
  return v;
}

async function main(): Promise<void> {
  console.log("async");
  console.log("async ->", await suspended());
}

void main();
