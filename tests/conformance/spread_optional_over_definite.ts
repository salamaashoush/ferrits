interface Styles {
  heading: (s: string) => string;
  flag: (s: string) => string;
  width: number;
}
interface Named {
  name: string;
  help?: string;
}

const plain: Styles = { heading: (s) => s, flag: (s) => s, width: 80 };

function styles(overrides?: Partial<Styles>): Styles {
  return overrides ? { ...plain, ...overrides } : plain;
}

function named(values: readonly (string | Named)[]): readonly Named[] {
  const out = values.map((v) => (typeof v === "string" ? { name: v } : v));
  return out;
}

const loud = styles({ heading: (s) => s.toUpperCase() });
console.log(loud.heading("a"), loud.flag("b"), loud.width);
const narrow = styles({ width: 40 });
console.log(narrow.heading("a"), narrow.width);
console.log(styles().width);
const all = named(["x", { name: "y", help: "why" }]);
console.log(all.map((v) => `${v.name}:${v.help ?? "-"}`).join(" "));
console.log(JSON.stringify(all));
