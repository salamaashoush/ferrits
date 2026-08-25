interface P { x: number; y: number; label: string; }
const p: P = { x: 1, y: 2, label: "pt" };

const { x, y, label } = p;
console.log(x, y, label);

const { x: a, y: b } = p;
console.log(a + b);

const arr = [10, 20, 30];
const [first, second] = arr;
console.log(first, second, first === undefined);

const [only] = [42];
const [missing] = [] as number[];
console.log(only, missing, missing === undefined);

const { x: xx = 99 } = p;
console.log("with default:", xx);

function dist({ x, y }: P): number { return Math.sqrt(x * x + y * y); }
console.log(dist(p).toFixed(4));

function head([h]: number[]): number | undefined { return h; }
console.log(head([7]), head([]));
