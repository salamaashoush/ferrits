// irreconcilable: a property deleted through a wider type, read through the type that requires it, is what it last held.
//
// `strip` takes a `{ count?: number }` and is handed a `{ count: number }`,
// which `tsc` allows, and deletes the property the second type says is
// always there. node reads `undefined` out of it afterwards, which that type
// says cannot happen. A number is held here as eight bytes of double with no
// value to spare for an absence its type does not admit, so the slot keeps
// what it held and the read answers that.
//
// Everything that asks whether the property is there is right either way:
// the layout keeps a mark for it, so `Object.keys`, `in`, `JSON.stringify`
// and a read through the type that made it optional all find it gone.
interface Loose {
  count?: number;
  name: string;
}
function strip(value: Loose): void {
  delete value.count;
}
function read(value: Loose): string {
  return `${value.count} ${"count" in value}`;
}
const kept = { count: 3, name: "kept" };
strip(kept);
console.log(Object.keys(kept).join(","), JSON.stringify(kept), read(kept));
console.log(kept.count);
