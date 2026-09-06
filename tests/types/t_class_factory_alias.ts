interface Readable { read(): string; }
function make<T extends string>(value: T) {
  return class {
    hidden: number = 3;
    read(): string { return value; }
  };
}
const alias: (value: string) => new () => Readable = make as any;
const second = alias;
class First extends alias("first") {}
class Second extends second("second") {}
console.log(new First().read(), new Second().read());

import * as Lib from "./t_class_factory_alias_lib.ts";
class Imported extends Lib.alias("imported") {}
console.log(new Imported().read());
const Returned = Lib.alias("held");
console.log(new Returned().read(), Lib.alias === Lib.alias);
