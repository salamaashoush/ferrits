function keyed<T, K extends keyof T = keyof T>(o: T, k: K): T[K] { return o[k]; }
console.log(keyed({ a: 1 }, "a"));
