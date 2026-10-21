// `new String(v)` is a `String` object: a string to every string operation,
// an object to `typeof`, `===`, `instanceof` and the printer, and the
// holder of whatever properties a `string & L` says a program hangs on it.

function part1() {
  type Cb = (n: number) => string;
  type Escaped = { isEscaped: true; callbacks?: Cb[] };
  type EscapedString = string & Escaped;

  const raw = (value: unknown, callbacks?: Cb[]): EscapedString => {
    const s = new String(value) as EscapedString;
    s.isEscaped = true;
    s.callbacks = callbacks;
    return s;
  };

  const a = raw("salama", [(n) => `cb${n}`]);
  console.log(a.isEscaped, a.callbacks?.length, a.callbacks?.[0]?.(1));
  console.log(a.length, a.toUpperCase(), `${a}!`, a + "?");
  const plain = "plain" as EscapedString;
  console.log(plain.isEscaped, plain.callbacks);
  try {
    plain.isEscaped = true;
  } catch (e) {
    console.log((e as Error).message);
  }
}
part1();

function part2() {
  type Escaped = { isEscaped: true };
  type EscapedString = string & Escaped;
  const obj = new String("salama") as EscapedString;
  const prim = "salama" as string | EscapedString;
  const items: (string | EscapedString | Promise<string>)[] = [obj, prim, Promise.resolve("p")];
  for (const it of items) {
    console.log(typeof it, it instanceof String, typeof it === "object" && !(it instanceof String));
  }
  console.log(obj === "salama", prim === "salama", obj == "salama", obj === obj);
  const back = obj.toString();
  console.log(typeof back, back === "salama", typeof obj.valueOf());
  console.log(obj);
  console.log([obj, prim]);
}
part2();

function part3() {
  type Escaped = { isEscaped: true; callbacks?: ((n: number) => string)[] };
  type EscapedString = string & Escaped;
  const raw = (value: unknown, callbacks?: ((n: number) => string)[]): EscapedString => {
    const s = new String(value) as EscapedString;
    s.isEscaped = true;
    s.callbacks = callbacks;
    return s;
  };
  const a = raw("<b>salama</b>");
  console.log(a);
  console.log([a, "x"]);
  const b = new String("bare");
  console.log(b, { b });
  console.log(`${a}`, JSON.stringify(a), JSON.stringify({ a }));
}
part3();

function part4() {
  const o = new String("salama");
  const parts = [`${o}`, "" + o, o + "", String(o), o.concat(""), o.slice(0)];
  for (const p of parts) console.log(typeof p, p);
  let acc = o as string;
  acc += "";
  console.log(typeof acc);
}
part4();

export {};
