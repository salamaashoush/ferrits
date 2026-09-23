// An object in an `unknown`, narrowed by `typeof` into "object or function"
// and handed on as an `unknown` again, is the same object: the box goes over
// as itself rather than opened and boxed a second time. The function held
// elsewhere is what splits the box's member in two.
interface Box {
  a: number;
}

interface Options {
  carried?: unknown;
}

function pass(v: unknown): unknown {
  return v;
}

function take(o: Options): unknown {
  const carried = o.carried;
  if (carried !== undefined && (carried === null || (typeof carried !== "object" && typeof carried !== "function"))) {
    throw new TypeError("not an object");
  }
  return pass(carried);
}

const box: Box = { a: 1 };
const held: unknown = box;
const back = take({ carried: held });
console.log(typeof back, back === held, (back as Box).a);
const fn = take({ carried: { run: () => 1 } });
console.log(typeof fn);
for (const refused of [5, null, "x"]) {
  try {
    take({ carried: refused });
  } catch (e) {
    console.log((e as Error).message);
  }
}
