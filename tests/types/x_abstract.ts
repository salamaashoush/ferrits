abstract class Shape {
  abstract area(): number;
  describe(): string { return `${this.area()}`; }
}
class Sq extends Shape {
  constructor(private w: number) { super(); }
  area(): number { return this.w * this.w; }
}
console.log(new Sq(2).describe());
