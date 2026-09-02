// tsc-rejects: TS2322
// tsllvm-refuses: found `Date`
//
// The cell a recursive alias settles on is `unknown`'s six shapes and not
// `unknown`: `unknown` is those six plus the described box, which holds a
// `Date` beside the identity of its type, and a JSON document holds no such
// thing. Answering `unknown` for the alias was the first attempt and this is
// the line it compiled.
//
// `examples/conformance/recursive_json.ts` is the other half: every shape the
// alias does hold, running byte for byte as node and bun run it.

type JSONPrimitive = string | boolean | number | null;
type JSONValue = JSONPrimitive | JSONObject | JSONArray;
type JSONObject = { [key: string]: JSONValue };
type JSONArray = JSONValue[];

const bad: JSONValue = new Date(0);
console.log(typeof bad);
