let evaluations = 0;
function empty(): [] { evaluations++; return []; }
function optionalEmpty(): [number?] { evaluations++; return []; }
function format(n = 7, suffix = "!"): string { return String(n) + suffix; }
const pair: [number, string] = [42, "?"];
console.log(format(...pair), format(...empty()));
const closure: typeof format = format;
console.log(closure(...pair), closure(...empty()));
class Formatter {
  n: number;
  suffix: string;
  constructor(n = 9, suffix = "#") { this.n = n; this.suffix = suffix; }
  format(n = 9, suffix = "#"): string { return String(n) + suffix; }
}
const formatter = new Formatter(...empty());
console.log(formatter.format(...pair), formatter.format(...empty()));
const Ctor: new (n?: number, suffix?: string) => Formatter = Formatter;
const other = new Ctor(...empty());
console.log(other.n, other.suffix);
function tupleRest(...values: [number?, number?]): void { console.log("tuple", values.length, JSON.stringify(values)); }
function arrayRest(...values: (number | undefined)[]): void { console.log("array", values.length, JSON.stringify(values)); }
tupleRest(...optionalEmpty());
arrayRest(...optionalEmpty(), 42, ...optionalEmpty(), 7);
const bound: (...values: [number?, number?]) => void = tupleRest;
bound(...optionalEmpty());
console.log("evaluated", evaluations);
console.log(formatter.format.call(formatter, ...pair));
console.log(formatter.format.apply(formatter, pair));
