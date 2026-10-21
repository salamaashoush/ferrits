// A typed record reaching an `unknown` as one member of a sum keeps its slots.
const values: Record<string, string> = { name: "salama" };
function get(key?: string): unknown {
  return key ? values[key] : values;
}
const u = get();
console.log(u);
export {};
