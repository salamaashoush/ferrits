type Boxed<T> = T extends unknown ? { v: T } : never;
const a: Boxed<number> = { v: 1 };
console.log(a.v);
