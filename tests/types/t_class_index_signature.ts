class Box {
  private value: number = 7;
  readonly label: string = "box";
  count: number = 1;
  read(): number { return this.value; }
  bump(amount: number): number { this.count += amount; return this.count; }
}

type OpenBox = Box & Record<string, unknown>;
type ReversedBox = Record<string, unknown> & Box;
type TwiceIndexed = OpenBox & Record<string, unknown>;
type Entry = OpenBox[string];
type Label = OpenBox["label"];

const original = new Box();
const open = original as OpenBox;
const reversed = original as ReversedBox;
const twice = open as TwiceIndexed;
const base: Box = open;
const entry: Entry = 42;
const label: Label = open.label;
console.log(open === original, reversed === original, twice === original, base === original);
console.log(open.read(), reversed.read(), twice.read(), open instanceof Box, entry, label);
open.count = 1.25;
console.log(open.bump(0.5), original.count, base.count);
