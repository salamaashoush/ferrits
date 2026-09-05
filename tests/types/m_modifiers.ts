type Mut<T> = { -readonly [K in keyof T]-?: T[K] };
const m: Mut<{ readonly a?: number }> = { a: 1 };
console.log(m.a);
