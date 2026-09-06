// A function owns its property map, which owns a described callback box;
// that callback's environment points back to the original function.
const turns = Number(process.argv[2] ?? "1000");
function make(index: number): () => number {
  const value = Object.assign((): number => index, { invoke: (): number => 0 });
  value.invoke = (): number => value();
  return value.invoke;
}
const held = make(7);
let total = 0;
for (let i = 0; i < turns; i++) total += make(i)();
console.log(total, held());
