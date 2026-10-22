// `JSON.stringify` of an `unknown` holding `undefined` answers `undefined`,
// not the `null` a value position would write.
const held = new Map<string, unknown>();
held.set("gone", undefined);
held.set("here", { name: "salama" });
const gone: unknown = held.get("gone");
console.log(JSON.stringify(gone), JSON.stringify(held.get("here")));
const answer = (): unknown => undefined;
console.log(JSON.stringify(answer()));
for (const [k, v] of held) console.log(k, JSON.stringify(v));
