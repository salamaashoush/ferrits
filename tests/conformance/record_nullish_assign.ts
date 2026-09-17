function groupBy<T, K extends string | number>(xs: T[], key: (x: T) => K): Record<K, T[]> {
  const out = {} as Record<K, T[]>;
  for (const x of xs) (out[key(x)] ??= []).push(x);
  return out;
}
const g = groupBy([1, 2, 3, 4, 5, 6], (n) => (n % 2 === 0 ? "even" : "odd"));
console.log(g.even, g.odd);
const words = ["apple", "avocado", "banana", "blueberry", "cherry"];
const byLetter = groupBy(words, (w) => w[0]!);
console.log(Object.keys(byLetter), byLetter["b"]);
const byLen = groupBy(["a", "bb", "cc"], (w) => w.length);
console.log(byLen[2], Object.keys(byLen));
