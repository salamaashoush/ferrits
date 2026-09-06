// The array itself is the last parameter of every array callback, which is
// node's own signature and which nothing here read: `xs.map((v, i, all) =>
// ...)` said it could not infer the third parameter's type.
//
// The loop passes it only where the callback declared one, because the entry a
// closure has is the arity its type says and an argument for a parameter
// nobody wrote is one the loop pays for on every element.
const xs = [1, 2, 3];
const ys = ["a", "bb", "ccc"];

console.log(xs.map((v) => v * 2).join(","));
console.log(xs.map((v, i) => v + i).join(","));
console.log(xs.map((v, i, all) => v + i + all.length).join(","));
console.log(xs.filter((v, i, all) => i < all.length - 1).join(","));
console.log(xs.reduce((acc, v, i, all) => acc + v * i * all.length, 0));
console.log(ys.find((v, i, all) => v.length === all.length) ?? "-");
console.log(xs.some((v, i, all) => v === all.length));
console.log(xs.every((v, i, all) => i < all.length));
console.log(xs.findIndex((v, i, all) => v === all.length));
console.log(ys.flatMap((v, i, all) => [v, `${i}/${all.length}`]).join(","));
xs.forEach((v, i, all) => console.log(v, i, all.length));

const bytes = new Uint8Array([4, 5, 6]);
console.log(bytes.filter((v, i, all) => i < all.length - 1).join(","));
