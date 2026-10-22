// A method with type parameters of its own is a member per set of type
// arguments, and a call reads its answer at the representation that member
// settled on: an integer here, which a call read as a double printed the
// bits of, 1e-323 for 2.
class Counter {
  #lists = new Map<string, number[]>();
  add(name: string, v: number): void {
    const list = this.#lists.get(name);
    if (list === undefined) this.#lists.set(name, [v]);
    else list.push(v);
  }
  count<K extends string>(name: K, only?: number): number {
    const list = this.#lists.get(name);
    if (list === undefined) return 0;
    if (only === undefined) return list.length;
    let n = 0;
    for (const v of list) if (v === only) n++;
    return n;
  }
}
class Sub extends Counter {}

const c = new Sub();
c.add("a", 1);
c.add("a", 2);
c.add("a", 1);
console.log(c.count("a"), c.count("a", 1), c.count("b"));
const n: number = c.count("a");
console.log(n + 0.5);
