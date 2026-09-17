type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number } | { kind: "tri"; b: number; h: number };
function area(s: Shape): number {
  switch (s.kind) {
    case "circle": return Math.PI * s.r ** 2;
    case "rect": return s.w * s.h;
    case "tri": return (s.b * s.h) / 2;
  }
}
const shapes: Shape[] = [{ kind: "circle", r: 1 }, { kind: "rect", w: 2, h: 3 }, { kind: "tri", b: 4, h: 5 }];
console.log(shapes.map(area).map((a) => a.toFixed(3)));
const tall = shapes.filter((s): s is Extract<Shape, { h: number }> => "h" in s);
console.log(tall.map((s) => s.h));
