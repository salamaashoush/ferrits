// tsc-rejects: TS2345
class Point {
  x: number;
  constructor(x: number) { this.x = x; }
}
const C: new(x: number) => Point = Point;
new C("wrong");
