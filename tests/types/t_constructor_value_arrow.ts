// tsc-rejects: TS2322
class Point { x = 1; }
const C: new() => Point = () => new Point();
console.log(new C().x);
