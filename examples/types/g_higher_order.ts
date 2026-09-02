function compose<A, B, C>(f: (a: A) => B, g: (b: B) => C): (a: A) => C {
  return (a) => g(f(a));
}
const h = compose((n: number) => n + 1, (n: number) => `${n}`);
console.log(h(1));
