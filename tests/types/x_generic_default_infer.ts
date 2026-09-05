function wrap<T, U = T[]>(x: T, y: U): [T, U] { return [x, y]; }
const w = wrap(1, [1]);
console.log(w[0]);
