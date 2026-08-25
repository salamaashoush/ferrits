class Vec2 {
  x: number = 0;
  y: number = 0;

  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }

  len(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y);
  }

  scale(k: number): Vec2 {
    return new Vec2(this.x * k, this.y * k);
  }

  show(): string {
    return `(${this.x}, ${this.y})`;
  }
}

const a: Vec2 = new Vec2(3, 4);
console.log(a.show(), "len =", a.len());

const b: Vec2 = a.scale(2);
console.log(b.show(), "len =", b.len());

const points: Vec2[] = [];
for (let i = 0; i < 5; i++) {
  points.push(new Vec2(i, i * i));
}

let longest: number = 0;
for (const p of points) {
  if (p.len() > longest) longest = p.len();
}
console.log("count =", points.length, "longest =", longest);
console.log("third point:", points[2]!.show());
