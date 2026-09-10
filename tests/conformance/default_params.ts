function greet(name: string, greeting: string = "Hello", times: number = 1): string {
  let out = "";
  for (let i = 0; i < times; i++) { out = out + greeting + ", " + name + "! "; }
  return out.trim();
}
console.log(greet("a"));
console.log(greet("b", "Hi"));
console.log(greet("c", "Yo", 2));

function scaled(n: number, factor: number = n * 2): number { return n + factor; }
console.log(scaled(3), scaled(3, 1));

class Box2 {
  w: number = 0;
  h: number = 0;
  constructor(w: number, h: number = w) { this.w = w; this.h = h; }
  area(): number { return this.w * this.h; }
}
console.log(new Box2(3).area(), new Box2(3, 4).area());

function maybe(x?: number): string { return x === undefined ? "none" : "got " + x; }
console.log(maybe(), maybe(5));

// Reached as a value rather than called by name. A closure's ABI carries no
// argument count, so the thunk behind the value is what has to say that every
// parameter was handed over; without that the body read whatever followed the
// arguments and ran the default over an argument that had arrived.
function tag(a: number, b?: string): string { return `${a}${b ?? "-"}`; }
const asValue: (a: number, b?: string) => string = tag;
console.log(asValue(1, "q"), tag(2));

function join(a: string, sep: string = "|"): string { return a + sep; }
const joined: (a: string, sep?: string) => string = join;
console.log(joined("x", "!"), join("y"));

class Label {
  at: string;
  constructor(at: string) { this.at = at; }
  put(v: number, unit: string = "px"): string { return `${this.at}:${v}${unit}`; }
}
const put = new Label("top").put.bind(new Label("top"));
console.log(put(4, "em"), put(5, "px"));

console.log(greet("Salama", undefined, 2), scaled(3, undefined));
console.log(new Box2(3, undefined).area(), joined("x", undefined));

function nullable(value: number | null = 1.25): number | null { return value; }
const nullableArrow = (value: number | null = 2.5): number | null => value;
console.log(nullable(), nullable(undefined), nullable(null), nullableArrow(null));

function beforeRequired(first: number = 1.25, second: number): number { return first + second; }
console.log(beforeRequired(undefined, 2.5), beforeRequired(3.5, 2.5));

function defaultWithRest(first: number = 1.25, ...rest: number[]): void {
  console.log(first, rest.length, arguments.length, arguments[0]);
}
defaultWithRest();
defaultWithRest(undefined, 2.5, 3.5);

function sumRest(first: number, second: number = 0.25, ...rest: number[]): number {
  let result = first + second;
  for (const value of rest) result += value;
  return result;
}
console.log(sumRest(0, undefined, 1.25, 2.5));
