function describeKey(key: PropertyKey): string {
  if (typeof key === "symbol") return key.description ?? "";
  if (typeof key === "number") return (key + 0.5).toString();
  return key.toUpperCase();
}

function identityKey<K extends PropertyKey>(key: K): K {
  return key;
}

console.log(describeKey("sashoush"), describeKey(2), describeKey(Symbol("key")));
console.log(identityKey(3) + 1, identityKey("key").length);
const symbol = Symbol("identity");
console.log(identityKey(symbol) === symbol);

function readKey(values: Record<PropertyKey, number>, key: string): number {
  return values[key] ?? 0;
}
function readIndex(values: { [key: PropertyKey]: number }, key: string): number {
  return values[key] ?? 0;
}
console.log(readKey({ value: 4 }, "value"), readIndex({ value: 5 }, "value"));
