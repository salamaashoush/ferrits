// A spread into a literal whose type declares the property holds the value at
// the declared type, so a nested object made at another layout is released
// as the layout it was made at: a conditional spread's object literal, and a
// spread of a local. A number spread in from a literal of its own is a double.

interface Inner { format?: string; }
interface Outer { a: string; inner?: Inner; b: number; }

function copy(o: Outer): Outer {
  const inner = o.inner;
  return { a: o.a, ...(inner !== undefined ? { inner: { format: inner.format ?? "x" } } : {}), b: o.b };
}

function pick(c: boolean): Outer {
  const s = c ? { inner: { format: "z" } } : {};
  return { a: "q", ...s, b: 2 };
}

const c = copy({ a: "q", inner: { format: "y" }, b: 1 });
console.log(JSON.stringify(c), c.inner?.format, "inner" in c);
const d = copy({ a: "q", b: 2 });
console.log(JSON.stringify(d), "inner" in d);
console.log(JSON.stringify(pick(true)), JSON.stringify(pick(false)));
const src = { inner: { format: "w" } };
const e: Outer = { a: "r", ...src, b: 3 };
console.log(JSON.stringify(e), e.inner === src.inner);

// A literal made inside the spread's own argument, whose number is a double
// however it was first laid out.
interface Config { codec: string; framerate?: number; width: number; }
function copyConfig(c: Config): Config {
  const framerate = c.framerate;
  return { codec: c.codec, ...(framerate !== undefined ? { framerate } : {}), width: Math.trunc(c.width) };
}
console.log(JSON.stringify(copyConfig({ codec: "a", framerate: 0.00001, width: 3.5 })));
console.log(JSON.stringify(copyConfig({ codec: "b", framerate: 29.97, width: 3 })), JSON.stringify(copyConfig({ codec: "c", width: 1 })));
