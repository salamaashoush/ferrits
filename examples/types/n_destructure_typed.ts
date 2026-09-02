type P = { x: number; y: number };
function len({ x, y }: P): number { return Math.sqrt(x * x + y * y); }
const [a, b]: [number, string] = [3, "s"];
console.log(len({ x: 3, y: 4 }), a, b);
