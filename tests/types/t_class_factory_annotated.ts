class Base { read(): string { return "base"; } }
function make(tag: string): new () => Base {
  return class extends Base {
    hidden: number = 7;
    override read(): string { return tag + this.hidden; }
  };
}
class Derived extends make("captured") {}
console.log(new Derived().read());

interface Readable { read(): string; }
function structural(tag: string): new () => Readable {
  return class {
    hidden: string = tag;
    read(): string { return this.hidden; }
  };
}
class Structural extends structural("structural") {}
console.log(new Structural().read());
const Held = structural("held");
console.log(new Held().read());

function generic<T extends string>(tag: T): new () => Readable {
  return class { read(): string { return tag; } };
}
class Generic extends generic("generic") {}
console.log(new Generic().read());

interface ReadNumber { read(): number; }
function defaults(): new () => ReadNumber {
  return class {
    value: number;
    constructor(value: number = 7) { this.value = value; }
    read(): number { return this.value; }
  };
}
class Defaulted extends defaults() {}
class DefaultChild extends Defaulted {}
const DefaultConstructor = defaults();
console.log(new Defaulted().read(), new DefaultChild().read(), new DefaultConstructor().read());
