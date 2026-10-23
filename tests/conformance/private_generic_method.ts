// A private method with type parameters of its own is one body per set of
// arguments, as a public one is, reached by the instance the call settles.
class Store<T = unknown> {
  #items: unknown[] = [];
  #put<E>(value: E, times: number): E {
    for (let i = 0; i < times; i++) this.#items.push(value);
    return value;
  }
  add<E>(value: E): E {
    return this.#put<E>(value, 1);
  }
  twice(value: string): string {
    return this.#put(value, 2);
  }
  get size(): number {
    return this.#items.length;
  }
}
const s = new Store<number>();
console.log(s.add(3) + 1, s.add("x").toUpperCase(), s.twice("y"), s.size);
