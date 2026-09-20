import { strictEqual } from "node:assert";

// A union of a class and a string literal is a tagged sum holding either a
// counted object or a `TsString`. A literal string is a `string`, so its count
// is its first field; reading it eight bytes in front of the pointer, which is
// where a class keeps its own, walks into whatever global sits there.
class Layout {
  handle: number;
  constructor(handle: number) { this.handle = handle; }
}

interface Descriptor { layout: Layout | "auto"; label?: string; }

function handleOf(descriptor: Descriptor): number | undefined {
  const layout = descriptor.layout;
  if (layout instanceof Layout) return layout.handle;
  return undefined;
}

function modeOf(descriptor: Descriptor): string {
  return typeof descriptor.layout === "string" ? descriptor.layout : "explicit";
}

const auto: Descriptor = { layout: "auto" };
const explicit: Descriptor = { layout: new Layout(9), label: "salama" };
strictEqual(handleOf(auto), undefined);
strictEqual(handleOf(explicit), 9);
strictEqual(modeOf(auto), "auto");
strictEqual(modeOf(explicit), "explicit");

// The same through a held union, kept across a call so the value is retained
// rather than only read.
const kept: (Layout | "auto")[] = [];
for (let i = 0; i < 4; i++) kept.push(i % 2 === 0 ? "auto" : new Layout(i));
let sum = 0;
let autos = 0;
for (const value of kept) {
  if (value instanceof Layout) sum += value.handle;
  else autos++;
}
strictEqual(sum, 4);
strictEqual(autos, 2);

// And a set of literals beside a class, which is the same slot.
type Mode = "auto" | "manual";
function label(value: Layout | Mode): string {
  if (value instanceof Layout) return `layout ${value.handle}`;
  return value;
}
strictEqual(label("manual"), "manual");
strictEqual(label(new Layout(3)), "layout 3");
console.log("sum literal string:", modeOf(auto), sum, autos);
