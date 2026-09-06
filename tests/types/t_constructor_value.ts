class Point {
  x: number;
  constructor(x: number = 2) { this.x = x; }
  read(): number { return this.x; }
}
const C: new(x?: number) => Point = Point;
function make(ctor: new(x?: number) => Point): Point { return new ctor(7); }
function get(): new(x?: number) => Point { return Point; }
console.log(new C(3).read(), new C().read(), make(C).read(), new (get())(4).read());
console.log(Point === Point, C === Point);

type Maker = typeof Point;
const same: Maker = Point;
const holder = { ctor: C };
const constructors: Array<new(x?: number) => Point> = [C, same];
console.log(new holder.ctor(9).read());
for (const ctor of constructors) console.log(new ctor(10).read());
let v = 1;
class Pair {
  first: number;
  second: number;
  constructor(first: number, second: number) { this.first = first; this.second = second; }
}
const P: new(first: number, second: number) => Pair = Pair;
const pair = new P(v, v = 8);
console.log(pair.first, pair.second);
const tuple: [number, number] = [3, 4];
console.log(new P(...tuple).second);
class MayThrow {
  value: string;
  constructor(fail: boolean) {
    this.value = "allocated";
    if (fail) throw new Error("constructor failed");
  }
}
const Thrower: new(fail: boolean) => MayThrow = MayThrow;
try { new Thrower(true); } catch (error) {
  if (error instanceof Error) console.log(error.message);
}
console.log(new Thrower(false).value);

class DoublePoint extends Point {
  constructor(x: number = 2) { super(x * 2); }
}
let selected: new(x?: number) => Point = Point;
function replaceConstructor(): number { selected = DoublePoint; return 5; }
console.log(new selected(replaceConstructor()).x, new selected(5).x);
