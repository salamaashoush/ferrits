function adder<T extends number>(base: T): (n: number) => number {
  return (n) => base + n;
}
console.log(adder(10)(5));
