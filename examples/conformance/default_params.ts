function greet(name: string, greeting: string = "Hello", times: number = 1): string {
  let out = "";
  for (let i = 0; i < times; i++) { out = out + greeting + ", " + name + "! "; }
  return out.trim();
}
console.log(greet("a"));
console.log(greet("b", "Hi"));
console.log(greet("c", "Yo", 2));

function scaled(n: number, factor: number = n * 2): number { return n + factor; }
console.log(scaled(3), scaled(3, 1));

class Box2 {
  w: number = 0;
  h: number = 0;
  constructor(w: number, h: number = w) { this.w = w; this.h = h; }
  area(): number { return this.w * this.h; }
}
console.log(new Box2(3).area(), new Box2(3, 4).area());

function maybe(x?: number): string { return x === undefined ? "none" : "got " + x; }
console.log(maybe(), maybe(5));
