// An optional method on an interface. A witness keeps its methods in a table
// rather than at an offset in the value, so an absent member is a null in the
// slot and `?.()` is a read of that slot and a test on it. A value that has
// the member gets an entry there like any other, so the same interface reaches
// both without either knowing about the other.
interface Sink {
  write(s: string): void;
  flush?(): void;
  measure?(n: number): number;
}
class Buf implements Sink {
  out = "";
  write(s: string): void { this.out += s; }
}
class Full implements Sink {
  out = "";
  write(s: string): void { this.out += s; }
  flush(): void { this.out += "|"; }
  measure(n: number): number { return n * 2; }
}
function drive(s: Sink): string {
  s.write("hi");
  s.flush?.();
  return `${s.measure?.(3) ?? "none"}`;
}
const b = new Buf();
const f = new Full();
console.log(drive(b), b.out);
console.log(drive(f), f.out);

// Through an array of them, where which one is in hand is not known until the
// loop runs and the two answers have to come out of the same call site.
const all: Sink[] = [b, f];
for (const s of all) { s.flush?.(); }
console.log(b.out, f.out);
