function* range(a: number, b: number, step = 1) { for (let i = a; i < b; i += step) yield i; }
function* take<T>(it: Iterable<T>, n: number) { let i = 0; for (const v of it) { if (i++ >= n) return; yield v; } }
console.log([...take(range(0, 100, 7), 5)]);
const s = new Set([3, 1, 2, 3, 1]);
console.log([...s].sort(), s.has(2), s.size);
const o: Record<string, number> = { a: 1, b: 2 };
for (const [k, v] of Object.entries(o)) console.log(k, v * 10);
console.log(Object.fromEntries(Object.entries(o).map(([k, v]) => [k.toUpperCase(), v + 1])));
