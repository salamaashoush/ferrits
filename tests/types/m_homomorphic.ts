type Opt<T> = { [K in keyof T]?: T[K] };
const o: Opt<{ a: number; b: string }> = { a: 1 };
console.log(o.a);
