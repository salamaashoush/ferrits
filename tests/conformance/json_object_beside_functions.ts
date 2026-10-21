// A record whose values name `object`, a function and a symbol beside the
// JSON shapes is eight members, more than a cell has tags for: the function
// and the symbol are held in the box `object` already is. `JSON.stringify`
// leaves a property holding one out, and `undefined` with it, as node does.
type Invalid = undefined | symbol | ((...args: unknown[]) => unknown);
type Primitive = string | boolean | number | null | undefined;
type JArray = (Primitive | JObject | JArray)[];
type JObject = { [key: string]: Primitive | JArray | JObject | object | Invalid };
type JValue = JObject | JArray | Primitive;
function send(v: JValue): string {
  return JSON.stringify(v);
}
const parsed: unknown = JSON.parse('{"a":1,"b":[true,"x"],"c":{"d":null}}');
console.log(send(parsed as JObject));
console.log(send({ hello: "salama", f: () => 1, n: 2, s: Symbol("s"), u: undefined }));
const record: Record<string, unknown> = { a: 1, u: undefined, s: "x", f: () => 2 };
console.log(JSON.stringify(record), JSON.stringify([undefined, () => 1, 2]));
