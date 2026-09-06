// Every closure entry takes the count the caller wrote as its last parameter.
//
// A closure is reached through a pointer, so the call site is the only side
// that knows what it passed. Without the count a body with a default read the
// zero the call site padded with: `const d = f; d("x")` on an
// `f(a, b = "D")` was refused for that reason, because the alternative was a
// null read as a string.

function withDefault(a: string, b: string = "D"): string {
  return a + "/" + b;
}

function withOptional(a: string, b?: string): string {
  return a + "/" + (b === undefined ? "U" : b);
}

function nums(a: number, b: number = 7, c: number = 9): number {
  return a * 100 + b * 10 + c;
}

const d = withDefault;
console.log(d("x"), d("x", "y"));

const o = withOptional;
console.log(o("x"), o("x", "y"));

const n = nums;
console.log(n(1), n(1, 2), n(1, 2, 3));

// Through a field and an element, which are the other two ways a closure is
// reached.
const box: { f: (a: string, b?: string) => string } = { f: withDefault };
console.log(box.f("p"), box.f("p", "q"));

const many: Array<(a: number, b?: number) => number> = [nums];
const first = many[0];
if (first !== undefined) console.log(first(4), first(4, 5));

// A lambda's own defaults, which are applied by testing the value and so
// worked before; they are here so the two rules are read together.
const lam = (a: string, b: string = "L"): string => a + "/" + b;
const held = lam;
console.log(held("z"), held("z", "w"));

// Called in a loop, so the padded call runs many times over.
let acc = "";
for (let i = 0; i < 50; i++) {
  acc = acc + (i % 2 === 0 ? d("a" + i) : d("a" + i, "b" + i)).length;
}
console.log(acc.length);
