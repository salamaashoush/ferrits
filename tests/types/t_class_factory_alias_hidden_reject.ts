// tsc-rejects: TS2339
interface Readable { read(): string; }
function make<T extends string>(value: T) {
  return class { hidden: number = 3; read(): string { return value; } };
}
const first: (value: string) => new () => Readable = make;
const alias = first;
class Derived extends alias("value") {}
console.log(new Derived().hidden);
