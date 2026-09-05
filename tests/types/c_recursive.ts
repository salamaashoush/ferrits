type Flat<T> = T extends (infer U)[] ? Flat<U> : T;
const a: Flat<number[][]> = 1;
console.log(a);
