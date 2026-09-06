// `Function` accepts any function, which is the one assignment between two
// function types whose parameter lists need not match.
//
// It used to be spelled `(...args: unknown[]) => unknown` and nothing else, so
// every typed function written into one was refused. A hand-spelled
// `(...args: unknown[]) => unknown` is still not `Function` and still matches
// exactly, which is `tsc`'s own rule.

function twice(n: number): number {
  return n * 2;
}

function nothing(): void {}

class Counter {
  n = 0;
  bump(by: number): number {
    this.n = this.n + by;
    return this.n;
  }
}

const a: Function = twice;
const b: Function = nothing;
const c: Function = (s: string) => s.length;
const d: Function = function (x: boolean): boolean {
  return !x;
};

console.log(typeof a, typeof b, typeof c, typeof d);
console.log(a(4), b(), c("abc"), d(true));

// As a parameter, which is what `pipe`'s own implementation takes.
function describe(f: Function, label: string): string {
  return label + "=" + String(f(2));
}
console.log(describe(twice, "twice"));

// As a field, an element and a return.
interface Slot {
  run: Function;
}
const slot: Slot = { run: twice };
console.log(slot.run(6));

const many: Function[] = [twice, c, d];
console.log(many.length);

function give(): Function {
  return twice;
}
console.log(give()(7));

// A method value, which carries its receiver.
const counter = new Counter();
const bump: Function = counter.bump.bind(counter);
console.log(bump(3), bump(4), counter.n);

// The answer is a tagged word, so it is tested before it is used.
const r = a(9);
if (typeof r === "number") console.log(r + 1);
