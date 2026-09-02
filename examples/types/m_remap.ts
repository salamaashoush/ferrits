type Getters<T> = { [K in keyof T as `get${Capitalize<string & K>}`]: () => T[K] };
const g: Getters<{ a: number }> = { getA: () => 1 };
console.log(g.getA());
