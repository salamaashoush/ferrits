// A global the program declared is read, written, called and reached through
// at the bare name. `globalThis.x = ...` is what registers it, because that is
// what the engines require: a bare write to an undeclared name in a module is
// a `ReferenceError` in node and bun alike. Everything after that is ordinary.
declare global {
  var registry: string[];
  var conf: { name: string; level: number };
  var greet: (who: string) => string;
  var hits: number;
}

globalThis.registry = [];
globalThis.conf = { name: "app", level: 3 };
globalThis.greet = (who: string) => "hi " + who;
globalThis.hits = 0;

registry.push("a", "b");
for (const r of registry) console.log(r);
console.log(registry.map((x) => x.toUpperCase()).join("|"));

console.log(conf.name, conf.level);
conf.level = 9;
console.log(conf.level, registry.length);

console.log(greet("world"));

const bump = () => {
  hits = hits + 1;
};
bump();
bump();
console.log(hits, typeof hits, "hits" in globalThis);

export {};
