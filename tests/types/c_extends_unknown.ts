// Everything extends `unknown` in a conditional type, as tsc has it. The
// question is about types, so a function, a class instance and a method read
// off a value are all `true` whether or not a value of one could be boxed
// into an `unknown` cell.
type Known<T> = T extends unknown ? "yes" : "no";

class Pad {
  index = 0;
  read(): number[] {
    return [this.index];
  }
}
const pad = new Pad();

const f: Known<(n: number) => string> = "yes";
const c: Known<Pad> = "yes";
const m: Known<(typeof pad)["read"]> = "yes";
const s: Known<string> = "yes";
console.log(f, c, m, s, pad.read().length);
