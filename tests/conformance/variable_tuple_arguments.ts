let calls = 0;
function optional(value: number): [number?] { calls++; return value < 0 ? [] : [value]; }
function tuple(...values: [number?, number?, number?]): void { console.log(JSON.stringify(values)); }
function fixed(a?: number, b?: number, c?: number): void { console.log(a, b, c); }
function mixed(first?: number, ...rest: (number | undefined)[]): void { console.log(first, JSON.stringify(rest)); }
tuple(...optional(-1), 42);
tuple(...optional(1), 42);
tuple(...optional(-1), ...optional(-1), 7);
tuple(...optional(1), ...optional(-1), 7);
fixed(...optional(-1), 42);
fixed(...optional(1), 42);
const indirect: typeof fixed = fixed;
indirect(...optional(-1), 8);
mixed(...optional(-1), 9, 10);
mixed(...optional(1), 9, 10);
const values: number[] = [20, 30];
mixed(...optional(-1), ...values);
mixed(...optional(2), ...values);
console.log("calls", calls);
function heterogeneous(a?: number | string, b?: string): void { console.log(a, b); }
heterogeneous(...optional(-1), "tail");
heterogeneous(...optional(3), "tail");
class Receiver {
  first: number | undefined;
  second: number | undefined;
  constructor(a?: number, b?: number) { this.first = a; this.second = b; }
  read(a?: number, b?: number): string { return String(a) + ":" + String(b); }
}
const receiver = new Receiver(...optional(-1), 42);
console.log(receiver.first, receiver.second, receiver.read(...optional(-1), 7));
interface Readable { read(a?: number, b?: number): string; }
const readable: Readable = receiver;
console.log(readable.read(...optional(-1), 8));
function words(a?: string, ...rest: (string | undefined)[]): string { return String(a) + ":" + rest.join(","); }
function noWord(): [string?] { return []; }
console.log(words(...noWord(), "first", "second"));
function maybeWord(i: number): [string?] { return i % 2 ? ["head" + String(i)] : []; }
function combine(a?: string, b?: string): string { return String(a) + ":" + String(b); }
let sum = 0;
for (let i = 0; i < 1000; i++) { sum += combine(...maybeWord(i), "tail" + String(i)).length; }
console.log("owned", sum);
