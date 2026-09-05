function twice(n: number): string {
  return `${n * 2}`;
}

class Box {
  label = twice(21);
  readonly kind = "box";

  describe() {
    return `${this.kind}:${this.label}`;
  }
}

const b = new Box();
console.log(b.label, b.kind, b.describe());
