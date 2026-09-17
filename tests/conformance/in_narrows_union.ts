type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number } | { kind: "tri"; b: number; h: number };
const shapes: Shape[] = [{ kind: "circle", r: 1 }, { kind: "rect", w: 2, h: 3 }, { kind: "tri", b: 4, h: 5 }];
for (const s of shapes) {
  if ("h" in s) console.log(s.kind, s.h);
  else console.log(s.kind, s.r);
  if ("w" in s) console.log("wide", s.w);
}
function isTall(s: Shape): s is Extract<Shape, { h: number }> { return "h" in s; }
const tall = shapes.filter(isTall);
console.log(tall.map((s) => s.h));
const circles = shapes.filter((s): s is Extract<Shape, { kind: "circle" }> => s.kind === "circle");
console.log(circles.map((c) => c.r));
