export type Issue = { code: string; message: string };

export interface Sized {
  n: number;
}

export type Boxed<T> = { held: T };

export type Fold = (s: string) => number;

export class Thing {
  v: number;
  constructor(v: number) {
    this.v = v;
  }
}
