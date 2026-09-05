type Shape =
  | { kind: "circle"; r: number }
  | { kind: "square"; w: number }
  | { kind: "rect"; w: number; h: number };
function area(s: Shape): number {
  switch (s.kind) {
    case "circle": return 3 * s.r * s.r;
    case "square": return s.w * s.w;
    case "rect": return s.w * s.h;
  }
}
console.log(area({ kind: "rect", w: 2, h: 3 }), area({ kind: "square", w: 4 }));
