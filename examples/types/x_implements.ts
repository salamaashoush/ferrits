interface Shape { area(): number }
class Sq implements Shape {
  w: number;
  constructor(w: number) { this.w = w; }
  area(): number { return this.w * this.w; }
}
const s: Shape = new Sq(3);
console.log(s.area());
