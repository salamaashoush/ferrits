// tsc-rejects: TS2554
interface Readable { read(): number; }
function make(): new () => Readable {
  return class {
    value: number;
    constructor(value: number = 7) { this.value = value; }
    read(): number { return this.value; }
  };
}
class Derived extends make() {}
console.log(new Derived(9).read());
