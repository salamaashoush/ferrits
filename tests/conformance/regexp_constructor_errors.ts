// A pattern or flags that arrive as strings are refused at run time with
// node's `SyntaxError`, so a `catch` testing for one takes it. The flags are
// written after the pattern in the order node writes them, and a flag given
// twice, or `u` beside `v`, is refused rather than read once.
const cases: [string, string][] = [
  ["a", "x"],
  ["a", "gg"],
  ["a", "uv"],
  ["a", "mig"],
  ["(", "ug"],
];
for (const [pattern, flags] of cases) {
  try {
    const r = new RegExp(pattern, flags);
    console.log("ok", r.source, r.flags);
  } catch (e) {
    const message = (e as Error).message;
    console.log(e instanceof SyntaxError, (e as Error).name, message.slice(0, message.lastIndexOf(":")));
  }
}

export {};
