// ferrits-refuses: spreading a `{ x: number }` here may copy a `{ x: number; z: number }` held in its place
// A slot of `P` may hold a value of a wider layout, and node's spread copies
// every property the value has; the copy's layout is decided while compiling
// and has no place for `z`.
type P = { x: number };
function copy(p: P): string {
  return JSON.stringify({ ...p });
}
const wide = { x: 1, z: 2 };
console.log(copy(wide));
