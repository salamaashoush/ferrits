// What a `using` scope still holds once it has left.
//
//   ./target/release/tsllvm --stats examples/leaks/using_disposal.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// A `using` scope is a pad and a nested one inside it, and both paths out of
// it end in code the reference counting has to be right about. The throwing
// path is the one to watch: the exception is taken into a local of its own so
// a disposal that throws can be folded into it, and where nothing threw that
// local holds `undefined` and there is nothing to give back. A scope that took
// the reference and never released it leaks the error and the resource with
// it, which no count going wrong would show.

class Handle {
  name: string;
  failing: boolean;

  constructor(name: string, failing: boolean) {
    this.name = name;
    this.failing = failing;
  }

  [Symbol.dispose](): void {
    if (this.failing) {
      throw new Error("dispose " + this.name);
    }
  }
}

const turns = Number(process.argv[2] ?? "20000");
let acc = 0;

for (let i = 0; i < turns; i++) {
  // The ordinary way out, twice over: two resources and one scope each.
  {
    using a = new Handle("a" + i, false);
    using b = new Handle("b" + i, false);
    acc = acc + a.name.length + b.name.length;
  }

  // The throwing body, where the pad takes the exception over and hands it
  // back after the disposal has run.
  try {
    using held = new Handle("held" + i, false);
    acc = acc + held.name.length;
    throw new Error("body " + i);
  } catch (e) {
    acc = acc + (e instanceof Error ? e.message.length : 0);
  }

  // The throwing disposal, which replaces the error the scope leaves with.
  try {
    using bad = new Handle("bad" + i, true);
    acc = acc + bad.name.length;
  } catch (e) {
    acc = acc + (e instanceof Error ? e.message.length : 0);
  }

  // Both, which is the `SuppressedError` the two are folded into.
  try {
    using worse = new Handle("worse" + i, true);
    acc = acc + worse.name.length;
    throw new Error("body " + i);
  } catch (e) {
    acc = acc + (e instanceof Error ? e.name.length : 0);
  }

  // The absent resource, which disposes nothing.
  {
    using nothing = null;
    acc = acc + (nothing === null ? 1 : 0);
  }
}

console.log("acc:", acc);
export {};
