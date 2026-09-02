// tsllvm-refuses: a witness slot has no absent case to test
// An optional method on an interface. A class that has it satisfies the
// interface, which works; what does not is calling one. A witness slot is a
// function pointer, so an absent member is a null in it, and there is no place
// to test that first: a witness is not a `FieldOwner`, so `?.()` has nothing to
// load the slot as a value. A required method, or a field of function type,
// both work today.
interface Sink { write(s: string): void; flush?(): void }
class Buf implements Sink {
  out = "";
  write(s: string): void { this.out += s; }
}
const b = new Buf();
const s: Sink = b;
s.write("hi");
s.flush?.();
console.log(b.out);
