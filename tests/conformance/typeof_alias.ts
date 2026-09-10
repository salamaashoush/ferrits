function describe(value: unknown): string {
  const kind = typeof value;
  const alias = kind;
  if (alias === "string") return String(value).toUpperCase();
  if (kind !== "number") return "other";
  return String(value);
}
console.log(describe("sashoush"), describe(2.5), describe(undefined));

function switched(value: unknown): string {
  const kind = typeof value;
  switch (kind) {
    case "string": return String(value).toUpperCase();
    case "number": return String(value);
    default: return "other";
  }
}
console.log(switched("value"), switched(1.75), switched(null));
