class Counter {
  readonly limit: number;
  taken: number = 0;

  constructor(limit: number) {
    this.limit = limit;
  }

  get free() {
    return this.limit - this.taken;
  }

  bump() {
    this.taken = this.taken + 1;
    return this.free;
  }
}

const c = new Counter(3);
console.log(c.free, c.bump(), c.free);
