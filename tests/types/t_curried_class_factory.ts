function curry(n: number) {
  return () => class {
    value: number = n;
    read(): number { return n + 1; }
  };
}
class First extends curry(7)() {}
class Second extends curry(11)() {}
console.log(new First().value, new Second().value, new First().read(), new Second().read());
