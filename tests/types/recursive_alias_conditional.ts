// A recursive alias reached through the check stage is the sum infer gives
// the alias written: a conditional answering `JSONArray` lowered it again,
// structurally, and refused it for holding itself. That was the one
// declaration in the way of every Hono program, whose `JSONParsed` is such
// a conditional.
type JSONPrimitive = string | boolean | number | null;
type JSONArray = (JSONPrimitive | JSONObject | JSONArray)[];
type JSONObject = { [key: string]: JSONPrimitive | JSONArray | JSONObject };
type ArrayOf<T> = T extends string ? JSONArray : never;

const a: ArrayOf<"x"> = [1, ["a", null], { k: [true] }];
const b: JSONArray = a;
b.push(2);
console.log(a.length, b.length, Array.isArray(a[1]), typeof a[0]);
