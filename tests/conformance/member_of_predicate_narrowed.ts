// A member read off an object a type predicate narrowed. The member itself
// was never tested: it holds what the narrowed object's type says, here a
// `string` where the declared type says it may be absent.
interface Entry { name?: string; version?: string; link?: boolean }
const registry = (entry: Entry | undefined): entry is Entry & { version: string } => !!entry?.version && !entry.link;
function one(entry: Entry | undefined): string {
  if (registry(entry)) return entry.version.toUpperCase();
  return "none";
}
function two(entry: Entry): string {
  if (!registry(entry)) return "none";
  const v: string = entry.version;
  return v;
}
function three(entry: Entry | undefined): string {
  if (!registry(entry)) return "none";
  const node = { version: entry.version };
  const typed: { version: string } = node;
  return typed.version;
}
console.log(one({ version: "x" }), two({ version: "y" }), three({ version: "z" }), one(undefined));

// The same in a loop that skips what the predicate turns down.
const paths = new Map<string, Entry>([
  ["node_modules/a", { version: "1.0.0" }],
  ["node_modules/b", { link: true, version: "2.0.0" }],
  ["node_modules/c", {}],
]);
const kept: { name: string; version: string }[] = [];
for (const [path, entry] of paths) {
  if (!path.startsWith("node_modules/") || !registry(entry)) continue;
  kept.push({ name: path.slice("node_modules/".length), version: entry.version });
}
console.log(JSON.stringify(kept));

export {};
