function tag(strings: TemplateStringsArray, ...values: number[]): string {
  return (
    "cooked:" +
    strings.join("|") +
    " raw:" +
    strings.raw.join("|") +
    " len:" +
    strings.length +
    "/" +
    strings.raw.length +
    " vals:" +
    values.join(",") +
    " isArr:" +
    Array.isArray(strings) +
    "/" +
    Array.isArray(strings.raw)
  );
}

function asReadonly(xs: readonly string[]): string {
  return xs.map((s) => `[${s}]`).join("-");
}

function forward(strings: TemplateStringsArray, a: number, b: string): string {
  return asReadonly(strings) + " :: " + String.raw(strings, a, b);
}

console.log(tag`a\nb${1}c\td${2}e`);
console.log(forward`line1\n${42}\t${"ok"}!`);
console.log(String.raw`hello\nworld ${1 + 2}`);
console.log(String.raw({ raw: ["a\\n", "b\\t", "c"] }, 10, 20));
console.log(String.raw({ raw: ["only"] }, 1, 2));
console.log(String.raw({ raw: [] as string[] }, 1, 2));
console.log(String.raw({ raw: "test" }, 0, 1, 2));
console.log(String.raw({ raw: "hi" }, "!"));
