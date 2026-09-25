// A function with properties prints as node prints one: the function, then
// the properties the program set on it, down to the depth node walks, past
// which one with properties is its constructor's name alone.
function g(): void {}
g.label = "x";
g.count = 3;
console.log(g);

const f = (): number => 1;
f.tag = "t";
console.log(f, [f]);

function make() {
  const d = (x: number): number => x * 2;
  d.cancel = (): void => {};
  d.calls = 0;
  return d;
}
console.log(make());

function withObj(): void {}
withObj.config = { depth: 1, names: ["a", "b"] };
console.log(withObj);

function a(): void {}
function b(): void {}
function c(): void {}
function d(): void {}
a.x = b;
b.y = c;
c.z = d;
d.w = 1;
console.log(a);
console.log([a]);

async function af(): Promise<void> {}
af.p = 1;
function* gen(): Generator<number> {}
gen.p = 2;
console.log({ n: { m: { af, gen } } }, af, gen);

const anonymous = Object.assign(() => 1, { config: { depth: 1 } });
console.log(anonymous);
