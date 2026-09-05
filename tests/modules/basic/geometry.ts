export class Vec {
  x: number;
  y: number;

  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }

  length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y);
  }
}

export interface Segment {
  from: Vec;
  to: Vec;
}

export type Scale = number;

export function scaled(v: Vec, by: Scale): Vec {
  return new Vec(v.x * by, v.y * by);
}

export const ORIGIN = new Vec(0, 0);
