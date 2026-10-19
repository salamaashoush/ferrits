// Locals that only ever hold a string literal or a union's discriminant need
// no count, and the ones that also hold a string the program built do. Each
// shape below is one that has to stay right either way: kept in an array,
// returned, captured, compared, and mixed with a computed string.
type Shape = { kind: "circle"; r: number } | { kind: "square"; side: number };

const shapes: Shape[] = [{ kind: "circle", r: 1 }, { kind: "square", side: 2 }, { kind: "circle", r: 3 }];

function kindOf(s: Shape): string {
  const k = s.kind;
  return k;
}

const kept: string[] = [];
let circles = 0;
for (const s of shapes) {
  const k = s.kind;
  if (k === "circle") circles++;
  kept.push(k);
}

function label(n: number): string {
  let l = "small";
  if (n > 1) l = "large";
  if (n > 2) l = "huge " + String(n);
  return l;
}

const later = shapes.map((s) => {
  const k = s.kind;
  return () => k + "!";
});

console.log(circles, kept.join(","), shapes.map(kindOf).join(","));
console.log([1, 2, 3].map(label).join(","));
console.log(later.map((f) => f()).join(","));
