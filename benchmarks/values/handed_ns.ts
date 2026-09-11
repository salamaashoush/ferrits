// The module `handed.ts` reaches through `import * as`.
export class Vector2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
export class Raw {
  id: number;
  constructor(id: number) { this.id = id; }
}
let acc = 0;
export function place(raw: Raw, at: Vector2, scale: number): void {
  acc += (raw.id + at.x * scale + at.y) % 1000;
}
export function total(): number { return acc; }
