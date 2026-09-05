type Ret<T> = T extends (...a: never[]) => infer R ? R : never;
const n: Ret<() => number> = 3;
console.log(n);
