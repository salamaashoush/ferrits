class Box {
  private value: number = 42;
  readonly code: number = 7;
  read(): number { return this.value; }
}
interface Readable { read(): number; }
type Both = Box & Readable;
const value: Both = new Box();
const original: Box = value;
console.log(value.read(), original === value, value instanceof Box);

type Reversed = Readable & Box;
type WithCode = Box & { readonly code: number };
const reversed: Reversed = original;
const withCode: WithCode = original;
console.log(reversed.read(), withCode.code, reversed === withCode);
