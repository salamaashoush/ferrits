// A tagged template is an ordinary call: the cooked strings are known at
// compile time, so only the interpolated values survive. A tuple spread has a
// length that is known too, so it stays the fixed-arity call it was.

function fmt(strings: TemplateStringsArray, ...values: number[]): string {
  let out = strings[0] ?? "";
  for (let i = 0; i < values.length; i++) {
    out = out + "[" + values[i] + "]" + (strings[i + 1] ?? "");
  }
  return out;
}

function upper(strings: TemplateStringsArray, name: string): string {
  return (strings[0] ?? "") + name.toUpperCase() + (strings[1] ?? "");
}

const x = 3;
const y = 4;
console.log(fmt`a${x}b${y}c`);
console.log(fmt`nothing interpolated`);
console.log(fmt`${x}`);
console.log(upper`hello, ${"world"}!`);

function add(a: number, b: number): number {
  return a + b;
}

function label(name: string, n: number, flag: boolean): string {
  return name + ":" + n + ":" + flag;
}

function total(base: number, ...rest: number[]): number {
  let t = base;
  for (const n of rest) {
    t = t + n;
  }
  return t;
}

const pair: [number, number] = [1, 2];
const triple: [string, number, boolean] = ["x", 7, true];
console.log(add(...pair));
console.log(label(...triple));
console.log(total(...pair), total(1, ...pair), total(...pair, 10));

// A property that names something the spread already carried, and one written
// twice with no spread at all. Both are one property: at the position the
// first occurrence had, and with the last value, which is what the standard
// says and what node answers.
//
// The spread arm did this and the written-out arm did not, so the layout grew
// a second field of the same name: `Object.keys` answered `a,b,b` and
// `JSON.stringify` wrote the key twice. A wrong answer rather than a refusal,
// over the `{ ...defaults, override }` idiom.
interface Cfg {
  host: string;
  port: number;
  tls: boolean;
}
const base: Cfg = { host: "h", port: 1, tls: false };
const over: Cfg = { ...base, port: 8080 };
console.log(JSON.stringify(over), Object.keys(over).join(","), over.port, base.port);

const plain = { a: 1, b: 2 };
const merged = { ...plain, b: 9 };
console.log(JSON.stringify(merged), Object.keys(merged).join(","), merged.b);

// tsc-diverges: TS1117 -- tsc refuses a literal that writes one name twice and
// JavaScript does not, so node runs this and answers the last value.
const twice = { a: 1, b: 2, a: 3 };
console.log(JSON.stringify(twice), Object.keys(twice).join(","), twice.a);

const added = { ...plain, c: 3 };
console.log(JSON.stringify(added), Object.keys(added).join(","));
