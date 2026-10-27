// A `number` parameter every caller passes an integer, which the body then
// assigns a fraction to: from the call on it is a double, in a function, a
// method, a private method reached through a subclass, and an arrow.
type Callback = (err?: Error | null) => void;

function quarter(n: number): number {
  n = n / 4;
  return n;
}

class Base {
  #kept = 0;
  run(flag: number, cb: Callback): void {
    this.#step(flag, cb);
  }
  half(n: number): number {
    if (n > 1) n = n / 2;
    return n;
  }
  #step(flag: number, cb: Callback): void {
    this.#kept = flag;
    if (flag > 2) flag = flag / 4;
    console.log("step", flag, this.#kept);
    cb(null);
  }
}

class Mid extends Base {}
class Leaf extends Mid {
  go(): void {
    this.run(3, (e) => console.log("leaf done", e));
  }
}

const tenth = (n: number): number => {
  n /= 10;
  return n;
};

console.log(quarter(3), new Base().half(3), tenth(7));
new Leaf().go();
new Base().run(1, (e) => console.log("base done", e));
