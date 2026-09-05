function get<T, K extends keyof T>(o: T, k: K): T[K] { return o[k]; }
const o = { a: 1, b: "s" };
console.log(get(o, "a"), get(o, "b"));
