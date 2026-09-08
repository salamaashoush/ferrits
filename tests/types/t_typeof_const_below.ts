// `typeof c` in a type position where `const c` is declared further down the
// file than the type that names it. The annotation is what `typeof` reads,
// resolved in the scope it was written in, so a generic interface built on
// it is provisional until the walk reaches the `const` and is built again
// there. Effect's `interface Defect extends decodeTo<Unknown, typeof Json>`
// is five thousand lines above `const Json: Codec<Json>`.
interface Box<T> { readonly value: T; readonly tag: string }
interface Pair<A, B> { readonly left: A; readonly right: B }
interface Wrapped extends Pair<number, typeof unit> { readonly name: string }

function describe(w: Wrapped): string {
  return `${w.name}:${w.left}:${w.right.tag}=${w.right.value}`;
}

const unit: Box<string> = { value: "one", tag: "u" };
const w: Wrapped = { left: 1, right: unit, name: "w" };
console.log(describe(w), w.right === unit);
