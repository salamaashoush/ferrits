import * as Lib from "./t_class_factory_module_lib.ts";

let evaluations = 0;
const events: string[] = [];
function makeBase(tag: string) {
  evaluations++;
  events.push("base:" + tag);
  let count = 0;
  return class {
    value: number;
    constructor(value: number) { this.value = value; }
    read(): string { return tag + ":" + this.value + ":" + ++count; }
  };
}
class First extends makeBase("first") {
  static marker: number = events.push("static:first");
}
class Second extends makeBase("second") {
  static marker: number = events.push("static:second");
}
class Grandchild extends First {
  static marker2: number = events.push("static:grandchild");
}
const held = First;
console.log(evaluations, held === First, First === First);
console.log(events.join(","), First.marker, Second.marker, Grandchild.marker2);
console.log(new First(1).read(), new held(2).read(), new Second(3).read(), new Grandchild(4).read());
class Imported extends Lib.ImportedBase {}
class ImportedFactory extends Lib.makeImported("factory") {}
console.log(new Imported().read(), new ImportedFactory().read(), Lib.ImportedBase === Lib.ImportedBase);
