// bun-diverges: JavaScriptCore writes its own JSON errors ("JSON Parse error:
// Expected '}'") and prints an object with double quotes and trailing commas.
// Node is the engine the contract names and what this file is held against.
//
// `JSON.parse`, which answers an `unknown`: the six shapes a value from
// outside the program can have, narrowed by `typeof`, `Array.isArray` or a
// comparison with `null`. What this pins is that the narrowing reads the same
// values every engine reads, which is the part a tagged representation can
// silently get wrong.
//
// The numbers matter more than they look. A significand of seventeen digits
// does not fit the fifty-three bits a double stores outright, so the reader
// takes a different path for those than for `1` or `0.5`, and a value that
// prints the same to three places can still be one bit out.
const doc = `{
  "id": 42,
  "name": "a name with \\"quotes\\" and a \\t tab",
  "unicode": "na\\u00efve caf\\u00e9 \\ud83d\\ude00",
  "ok": true,
  "missing": null,
  "ratios": [0.1, 0.30000000000000004, 6055694829324743.5, 1e21, 5e-324, 1e-7],
  "nested": { "deep": { "deeper": [1, [2, [3]]] } },
  "empty": {},
  "none": []
}`;

const parsed = JSON.parse(doc);
console.log(parsed);

// Every branch of the narrowing, over a value nothing knew the shape of.
function describe(v: unknown): string {
  if (v === null) return "null";
  if (v === undefined) return "undefined";
  if (typeof v === "string") return "string(" + String(v.length) + ")";
  if (typeof v === "number") return "number(" + String(v) + ")";
  if (typeof v === "boolean") return "boolean(" + String(v) + ")";
  if (Array.isArray(v)) return "array(" + String(v.length) + ")";
  return "record";
}

const values = JSON.parse('["s", 1, true, null, [1, 2], {"k": 1}]');
if (Array.isArray(values)) {
  for (const v of values) console.log(describe(v));
}

// A document goes back out the way it came in.
console.log(JSON.stringify(parsed));
console.log(JSON.stringify(JSON.parse('[1,[2,[3,{"a":[]}]]]')));
console.log(JSON.stringify(JSON.parse(doc), null, 2).length);

// Round tripping every number in the document, which is the claim the reader
// makes: the shortest decimal that reads back as the same double.
const nums = JSON.parse("[0,-0,1,-1,0.1,1e308,1e-308,5e-324,3.141592653589793,9007199254740993,1e21,123456789012345678901234567890]");
console.log(JSON.stringify(nums));

// Duplicate names keep the last, and `__proto__` is a name like any other.
console.log(JSON.stringify(JSON.parse('{"a":1,"a":2,"__proto__":3}')));

// What a document that does not parse says, which is a `SyntaxError` carrying
// the position and the line and column.
const bad = ["", "{", '{"a"', '{"a":1,', "[1 2]", "01", "1.", "-", "1e", "[1] x", "nan", "undefined", '"\\u12"'];
for (const b of bad) {
  try {
    JSON.parse(b);
    console.log(JSON.stringify(b), "parsed");
  } catch (e) {
    console.log(JSON.stringify(b), (e as Error).name + ": " + (e as Error).message);
  }
}
