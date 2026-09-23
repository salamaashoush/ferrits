// `["a", "b"] as const` keeps each element's literal type, and a walk over
// it binds their union: what a parameter typed with that union accepts.
type Shape = "sine" | "square";

function take(s: Shape): string {
  return s.toUpperCase();
}

const shapes = ["sine", "square"] as const;
for (const s of shapes) console.log(take(s));
for (const s of ["sine", "square"] as const) console.log(take(s));
const first: "sine" = shapes[0];
const sizes = [1, 2, 4] as const;
let total = 0;
for (const n of sizes) total += n;
console.log(first, shapes.length, total);
