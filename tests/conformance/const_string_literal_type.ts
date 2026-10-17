// A `const` initialised with a string literal is that literal, as `tsc` types
// it: Effect writes `export const TypeId = "~effect/x/X"` and annotates other
// bindings with `typeof TypeId`. A `let` copied from it widens to `string`.
export const TypeId = "~effect/x/X";
export type TypeId = typeof TypeId;
const id: TypeId = TypeId;
let copy = TypeId;
copy = "other";
const o: { readonly [TypeId]: TypeId } = { [TypeId]: TypeId };
console.log(id, copy, o[TypeId], TypeId.length);
