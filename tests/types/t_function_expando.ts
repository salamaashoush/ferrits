// A property assigned to a function where the function is declared is part
// of the function's type, beside a `function` declaration and beside a
// `const` bound to an arrow, at the top level and inside a body, and the
// value carries it: a returned function keeps its members, and one that
// names itself in its own body reads them.
function g(): void {}
g.label = "x";
g.count = 2;
g.count = 3;
console.log(g.label, g.count);

const f = (): number => 1;
f.tag = "t";
console.log(f.tag, f());

function m(): void {}
m.mixed = 1;
console.log(m.mixed);
m.mixed = "s";
console.log(m.mixed);

function make() {
  const d = (x: number): number => { d.calls++; return x * 2; };
  d.cancel = (): void => { d.calls = 0; };
  d.calls = 0;
  return d;
}
const made = make();
made(1);
made(2);
console.log(made.calls);
made.cancel();
console.log(made.calls);

function outer(): number {
  function inner(): number { return inner.base + 1; }
  inner.base = 41;
  return inner();
}
console.log(outer());

const counter = () => ++counter.n;
counter.n = 10;
counter();
counter();
console.log(counter.n);

function withObj(): void {}
withObj.config = { depth: 1, names: ["a", "b"] };
withObj.config.depth = 2;
console.log(withObj.config.depth, withObj.config.names.join(","));

const alias: typeof g = g;
console.log(alias.label);
