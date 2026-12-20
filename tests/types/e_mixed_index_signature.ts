// tsc-rejects: TS2322
// ferrits-refuses: expected
const tag: unique symbol = Symbol.for("mixed-index-invalid");
interface Entries {
  readonly [tag]: typeof tag;
  readonly [key: string]: string;
}
const source: { [tag]: typeof tag; answer: number } = { [tag]: tag, answer: 42 };
const entries: Entries = source;
console.log(entries[tag]);
