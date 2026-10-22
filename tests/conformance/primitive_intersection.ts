// An intersection of primitives is the values they share: `keyof T & string`
// is the names that are strings, `string & symbol` is nothing, and a union
// distributes across it.
type Names<T> = keyof T & (string | symbol);
type Events = { data: [number]; end: [] };
function first<K extends Names<Events>>(k: K): K {
  return k;
}
const a: Names<Events> = "data";
const b: "end" & string = "end";
console.log(first("end"), a, b);
