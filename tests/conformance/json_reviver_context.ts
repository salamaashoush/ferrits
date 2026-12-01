const log: string[] = [];

const parsed = JSON.parse(
  `{"big": 9007199254740993, "flt": 1.50, "s": "hi\\n", "arr": [1, true, null], "obj": {"k": false}}`,
  (key: string, value: unknown, context: { source?: string }): unknown => {
    log.push(`${key}:${typeof value}:${context.source ?? "<none>"}`);
    if (key === "big" && context.source !== undefined) {
      return BigInt(context.source);
    }
    return value;
  },
);

console.log(log.join(" | "));
console.log(typeof (parsed as Record<string, unknown>).big, String((parsed as Record<string, unknown>).big));

// Root primitive with reviver context (ES2026 edition probe)
JSON.parse("9007199254740993", (key: string, value: unknown, context: { source?: string }): unknown => {
  console.log("root:", key, context.source);
  return value;
});

// 2-arg reviver still works unchanged
const doubled = JSON.parse(`{"a": 2, "b": 3}`, (_k: string, v: unknown): unknown => {
  return typeof v === "number" ? v * 2 : v;
});
console.log(JSON.stringify(doubled));

// Symbol.prototype.valueOf
const sym = Symbol("demo");
console.log(sym.valueOf() === sym, sym.valueOf().description);
