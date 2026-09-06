function make(label: string) {
  class Product {
    value: string = label;
    read(): string { return this.value; }
  }
  return Product;
}
const A = make("a");
const B = make("b");
console.log(new A().read(), new B().read(), A === B);

function counter(seed: number) {
  let value = seed;
  class Counter {
    next(): number { return ++value; }
    read(): () => number { return () => value; }
    copy(): Counter { return new Counter(); }
  }
  return Counter;
}
const C = counter(10);
const D = counter(100);
const first = new C();
const second = new C();
const reader = first.read();
console.log(first.next(), second.next(), new D().next(), reader());
console.log(first.copy().next(), reader());

const anonymous = (tag: string) => class {
  value: number;
  constructor(value: number = tag.length) { this.value = value; }
  read(): string { return tag + ":" + this.value; }
};
const E = anonymous("hello");
console.log(new E().read(), new E(7).read());

class Base {
  value: number;
  constructor(value: number) { this.value = value; }
}
function derived(tag: string) {
  return class extends Base {
    read(): string { return tag + ":" + this.value; }
  };
}
const F = derived("base");
console.log(new F(8).read());
