// A record read by a symbol, which finds nothing: no record here has a
// property under one. And `x.constructor`, the class an object was made by,
// compared, named and held at a type that says how it is called.
class Pet {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
}
const KEY = Symbol.for("example.missing.1");
const table = {} as Record<symbol, object | undefined>;
console.log(table[KEY], table[Symbol.iterator] === undefined);
const made = table[KEY] as object | undefined;
const Maker = made?.constructor as (new (options: object) => object) | undefined;
console.log(typeof Maker, typeof Maker !== "function" || Maker.name !== "Agent");

const rex = new Pet("rex");
const how = rex.constructor;
console.log(typeof how, how === Pet, how.name);

export {};
