function twice(f: (n: number) => number, x: number): number { return f(f(x)); }

const inc = (n: number): number => n + 1;
console.log("twice inc 5 =", twice(inc, 5));

// capture by value
const base = 10;
const addBase = (n: number): number => n + base;
console.log("addBase 5 =", addBase(5));

// capture a mutable variable: the closure and the frame must share one cell
let count = 0;
const bump = (): number => { count = count + 1; return count; };
bump(); bump(); bump();
console.log("count =", count, "next =", bump());

function makeCounter(start: number): () => number {
  let n = start;
  return (): number => { n = n + 1; return n; };
}
const c1 = makeCounter(100);
const c2 = makeCounter(200);
console.log(c1(), c1(), c2(), c1());

function apply(f: (a: number, b: number) => number, a: number, b: number): number { return f(a, b); }
console.log("named fn as value:", apply(twiceArgs, 3, 4));
function twiceArgs(a: number, b: number): number { return a * b; }

// A concise body whose value is `void`. The arrow returns the call, so the
// builder hands the emitter a return with an operand for a function whose
// return type has none, and `ret void null` is not IR.
const shout = (s: string): void => console.log("shout:", s);
shout("here");
