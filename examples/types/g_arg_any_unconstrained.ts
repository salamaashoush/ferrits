type Boxed<O> = { tag: string; body: O };

class Cell<R extends Boxed<any> = any> {
  v: R;
  constructor(v: R) {
    this.v = v;
  }
  tag(): string {
    return this.v.tag;
  }
}

const c = new Cell({ tag: "t", body: "s" });
console.log(c.tag());
