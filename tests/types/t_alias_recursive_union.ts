// tsllvm-refuses: `JsonArray` expands into itself
type JsonPrimitive = string | number | boolean | null;
type JsonArray = (JsonPrimitive | JsonArray)[];

const a: JsonArray = ["x", 1, [true]];
console.log(a.length);
