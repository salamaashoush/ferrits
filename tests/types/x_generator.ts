function* counter(n: number): Generator<number> {
  for (let i = 0; i < n; i++) yield i;
}
let total = 0;
for (const v of counter(4)) total += v;
console.log(total);
