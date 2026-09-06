import * as Lib from "./t_class_factory_iife_lib.ts";
interface Readable { read(): string; }
function nested(label: string) {
  return class extends Lib.Constructor {
    own(): string { return label; }
  };
}
let evaluations = 0;
const Constructor: new () => Readable = (() => {
  evaluations++;
  const label = "iife";
  return class { read(): string { return label; } };
})();
const Alias: new () => Readable = Constructor;
class First extends Constructor {}
class Second extends Alias {}
class Imported extends Lib.Constructor {}
const Plain = (() => class { value: number = 9; })();
class Unannotated extends Plain {}
console.log(new First().read(), new Second().read(), evaluations, Constructor === Alias);
console.log(new Imported().read(), new Unannotated().value);
const Nested = nested("nested");
console.log(new Nested().read(), new Nested().own());

function scoped<T>(value: T) {
  return class extends Lib.ScopedConstructor { own: T = value; };
}
class Scoped extends scoped(7) {}
console.log(new Scoped().value, new Scoped().own);
