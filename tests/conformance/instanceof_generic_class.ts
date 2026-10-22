// `x instanceof Box` with `Box` generic is true for every instantiation and
// every class under one, which is JavaScript's one `Box`: here it is a class
// per set of type arguments, and the test is asked of each.
class Box<T> {
  v: T;
  constructor(v: T) {
    this.v = v;
  }
  get(): T {
    return this.v;
  }
}
class Other {
  n = 1;
}
class NumBox extends Box<number> {
  twice(): number {
    return this.v * 2;
  }
}

const a = new Box<string>("s");
const b = new Box<number>(1);
const c = new NumBox(4);
const o = new Other();
console.log(a instanceof Box, b instanceof Box, c instanceof Box, o instanceof Box);

const xs: unknown[] = [a, b, c, o, 1, "x", null];
console.log(xs.map((x) => x instanceof Box).join(","));

function pick(x: Box<number> | Other): boolean {
  return x instanceof Box;
}
console.log(pick(b), pick(c), pick(o));

function show(x: Box<number> | string): number {
  if (x instanceof Box) return x.get() + 1;
  return x.length;
}
console.log(show(new Box(41)), show("abc"));
