// A record assigned to an optional property and answered in one expression,
// and a `let` that starts as `{}` and is assigned records.
//
// `return (index.aliases = aliases)` answers what it stored, which is a value
// of its own to the caller: it named the field itself once, and the caller
// then released a reference the object was still holding. `let aliases = {}`
// assigned records of one type is a record of that type that starts empty.
interface Index { aliases?: Record<string, string>; text: string }
function aliasesOf(json: unknown): Record<string, string> {
  const out: Record<string, string> = {};
  if (json && typeof json === "object") for (const [k, v] of Object.entries(json)) if (typeof v === "string") out[k] = v;
  return out;
}
function read(index: Index, again?: boolean): Record<string, string> {
  const kept = index.aliases;
  if (kept && !again) return kept;
  let aliases = {};
  try {
    aliases = aliasesOf(JSON.parse(index.text));
  } catch {
    if (kept) return kept;
  }
  return (index.aliases = aliases);
}
const index: Index = { text: '{"a":"b","n":1}' };
console.log(JSON.stringify(read(index)), JSON.stringify(read({ text: "nope" })), read(index) === index.aliases);
interface Kept { held?: Record<string, string>; text: string }
function keep(into: Kept): Record<string, string> {
  const made: Record<string, string> = {};
  made.a = into.text;
  return (into.held = made);
}
let total = 0;
for (let i = 0; i < 3; i++) total += Object.keys(keep({ text: "x" })).length;
console.log(total);
export {};
