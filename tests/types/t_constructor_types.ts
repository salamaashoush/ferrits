class Point {
  x: number;
  constructor(x: number) { this.x = x; }
}
type Make = new(x: number) => Point;
type Result = InstanceType<Make>;
type Args = ConstructorParameters<Make>;
type InferInstance<T> = T extends abstract new(...args: any[]) => infer R ? R : never;
type InferArgs<T> = T extends new(...args: infer A) => any ? A : never;
const args: Args = [4];
const inferred: InferArgs<Make> = [5];
const p: Result = new Point(...args);
const q: InferInstance<Make> = new Point(...inferred);
console.log(p.x, q.x);
const C: new(...args: [number]) => Point = Point;
console.log(new C(6).x);
const Variadic: new(...args: number[]) => Point = Point;
const many: number[] = [7, 8];
console.log(new Variadic(...many).x);
console.log(C === Point, Variadic === Point);
console.log(new Variadic(...many, 9).x);
function replaceFirst(): number { many[0] = 100; return 10; }
console.log(new Variadic(...many, replaceFirst()).x, many[0]);
