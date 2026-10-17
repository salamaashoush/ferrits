// An alias for a union of interfaces that hold the alias, read while those
// interfaces are still being laid out: the members' discriminant is not there
// yet, and the alias is still the one discriminated union everywhere.
interface JsonNull { readonly type: "null" }
interface JsonNumber { readonly type: "number"; readonly value: number }
interface JsonArray { readonly type: "array"; readonly items: readonly JsonValue[] }
interface JsonObject { readonly type: "object"; readonly entries: ReadonlyMap<string, JsonValue> }
type JsonValue = JsonNull | JsonNumber | JsonArray | JsonObject;

function count(v: JsonValue): number {
  switch (v.type) {
    case "array":
      return v.items.reduce((n, x) => n + count(x), 1);
    case "object": {
      let n = 1;
      for (const x of v.entries.values()) n += count(x);
      return n;
    }
    case "number":
      return v.value;
    default:
      return 1;
  }
}

const v: JsonValue = {
  type: "array",
  items: [
    { type: "number", value: 10 },
    { type: "null" },
    { type: "object", entries: new Map<string, JsonValue>([["Salama", { type: "null" }]]) },
  ],
};
console.log(count(v));
