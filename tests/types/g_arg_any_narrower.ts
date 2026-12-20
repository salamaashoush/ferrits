// ferrits-refuses: expected `Cell$unknown`, found `Cell$string`
class Cell<T> {
  v: T;
  constructor(v: T) {
    this.v = v;
  }
}

function kind(c: Cell<any>): string {
  return typeof c.v;
}

console.log(kind(new Cell<string>("s")));
