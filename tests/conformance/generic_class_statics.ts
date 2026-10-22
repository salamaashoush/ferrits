// A static on a generic class is one variable however many instantiations
// the program makes, as JavaScript's one class has: written through one,
// read through another, through a subclass, and with none made at all.
class Never<T> {
  static hits = 0;
  static bump(): number {
    return ++this.hits;
  }
  v: T | undefined;
}
Never.hits = 5;
console.log(Never.bump(), Never.hits);

class Limited<T> {
  static #limit = 3;
  static get limit(): number {
    return Limited.#limit;
  }
  static set limit(n: number) {
    Limited.#limit = n;
  }
  static log: string[] = [];
  static {
    Limited.log.push("init");
  }
  static made = 0;
  static make<U>(x: U): Limited<U> {
    const l = new Limited<U>();
    l.push(x);
    return l;
  }
  items: T[] = [];
  constructor() {
    Limited.made++;
  }
  push(x: T): boolean {
    if (this.items.length >= Limited.limit) return false;
    this.items.push(x);
    return true;
  }
}

const s = new Limited<string>();
const n = new Limited<number>();
Limited.limit = 1;
console.log(s.push("a"), s.push("b"), n.push(1), n.push(2), Limited.limit, Limited.log);
console.log(Limited.make(true).items, Limited.make("x").items, Limited.made);

class Flags extends Limited<boolean> {}
console.log(Flags.limit, Flags.log.length, new Flags() instanceof Limited, Limited.made);
