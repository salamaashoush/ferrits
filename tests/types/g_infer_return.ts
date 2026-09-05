function first<T>(xs: T[]): T | undefined { return xs[0]; }
const a = first([1, 2, 3]);
console.log(a ?? 0);
