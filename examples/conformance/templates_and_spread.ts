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
