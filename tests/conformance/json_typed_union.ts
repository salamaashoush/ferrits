function src(s: string): string { return s.trim(); }
type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number };
const shapes = JSON.parse(src('[{"kind":"circle","r":2},{"w":2,"h":3,"kind":"rect"}]')) as Shape[];
let area = 0;
for (const s of shapes) area += s.kind === "circle" ? Math.round(Math.PI * s.r * s.r) : s.w * s.h;
console.log(area, shapes.length, shapes[1]!.kind);
enum Level { Low = "low", High = "high" }
enum Num { A, B }
const e = JSON.parse(src('{"l":"high","n":1}')) as { l: Level; n: Num };
console.log(e.l === Level.High, e.n === Num.B);
