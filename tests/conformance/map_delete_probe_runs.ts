// Deleting from a Map or a Set keeps every other key findable, whatever run
// of colliding slots it sat in, and deleting one key at a time from a large
// table costs what node's does rather than a walk over the table each time.
const m = new Map<number, number>();
const s = new Set<string>();
const N = 20000;
for (let i = 0; i < N; i++) {
  m.set(i * 7919, i);
  s.add(`k${i}`);
}
let missing = 0;
for (let i = 0; i < N; i += 3) {
  m.delete(i * 7919);
  s.delete(`k${i}`);
}
for (let i = 0; i < N; i++) {
  const want = i % 3 === 0 ? undefined : i;
  if (m.get(i * 7919) !== want) missing++;
  if (s.has(`k${i}`) !== (i % 3 !== 0)) missing++;
}
console.log(m.size, s.size, missing);
for (let i = 0; i < N; i++) m.delete(i * 7919);
for (let round = 0; round < 3; round++) {
  for (let i = 0; i < 1000; i++) m.set(i, i * round);
  let sum = 0;
  for (const [k, v] of m) sum += k + v;
  for (let i = 0; i < 1000; i += 2) m.delete(i);
  console.log(round, m.size, sum, [...m.keys()].slice(0, 3).join(","));
}
const big = new Map<string, number>();
for (let i = 0; i < 200000; i++) big.set(`x${i}`, i);
for (let i = 0; i < 200000; i++) big.delete(`x${i}`);
console.log(big.size);
