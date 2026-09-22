// A number beside an interface whose members are all optional.
//
// `tsc` calls such an interface weak and refuses a primitive that shares none
// of its names (TS2559), so `number | PointInit` is two members. Taken as a
// value the interface could hold, the number was built into a witness of it
// and the module did not assemble. The class below is what makes the
// interface one values are viewed through rather than a plain layout.
interface PointInit { x?: number; y?: number; }

class Point {
  private readonly _x: number;
  private readonly _y: number;
  constructor(x: number, y: number) { this._x = x; this._y = y; }
  get x(): number { return this._x; }
  get y(): number { return this._y; }
}

function norm(p: PointInit): number { return Math.abs(p.x ?? 0) + Math.abs(p.y ?? 0); }

function total(radii: number | PointInit | (number | PointInit)[]): number {
  const list: (number | PointInit)[] = [];
  if (Array.isArray(radii)) {
    for (const r of radii) list.push(r);
  } else {
    list.push(radii);
  }
  let sum = 0;
  for (const r of list) sum += typeof r === "number" ? r : norm(r);
  return sum;
}

console.log(norm(new Point(3, -4)), total(3), total({ x: 1, y: 2 }), total([1, { x: 2 }]));
export {};
