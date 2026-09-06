// tsc-rejects: TS2339
interface Readable { read(): string; }
function make(): new () => Readable {
  return class {
    hidden: number = 7;
    read(): string { return "ok"; }
  };
}
class Derived extends make() {}
console.log(new Derived().hidden);
