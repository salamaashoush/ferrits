// A function compiled again for what a call hands it, where that is not the
// type its parameter declares but has what the body reads: a layout without
// a member the parameter makes optional, a union each of whose members is the
// declared one with more in it, and a record where every declared member is
// optional. Nothing is copied on the way in.
interface PartFile { path: string; size: number; chunk: number }
type BinFile = PartFile & { mode: number; hash?: string };
interface Part { data: ArrayBuffer[]; files: PartFile[]; name?: string }
interface Bin { data: ArrayBuffer[]; files: BinFile[]; weight: number }
function packed({ data }: Part, { chunk, size }: PartFile): Uint8Array {
  return new Uint8Array(data[chunk]!, 0, size);
}
function named(part: Part): string {
  return `${part.files.map((f) => f.path).join(",")} ${part.files.length}`;
}
const bin: Bin = { data: [new ArrayBuffer(8)], files: [{ path: "p", size: 4, chunk: 0, mode: 1 }], weight: 1 };
console.log(packed(bin, bin.files[0]!).length, named(bin));
const part: Part = { data: [new ArrayBuffer(4)], files: [{ path: "q", size: 2, chunk: 0 }], name: "n" };
console.log(packed(part, part.files[0]!).length, named(part));

type Ask = { op: "manifest"; name: string; version: string } | { op: "pinned"; name: string; pin: number };
type Question = Ask & { id: number };
async function answer(prefix: string, q: Ask): Promise<string> {
  await Promise.resolve();
  return q.op === "manifest" ? `${prefix} m ${q.name}@${q.version}` : `${prefix} p ${q.name}#${q.pin}`;
}
const questions: Question[] = [{ op: "manifest", name: "a", version: "1", id: 7 }, { op: "pinned", name: "b", pin: 2, id: 8 }];
for (const question of questions) console.log(question.id, await answer(">", question));
const plain: Ask = { op: "pinned", name: "c", pin: 3 };
console.log(await answer("=", plain));

const GROUPS = ["dependencies", "devDependencies", "optionalDependencies"] as const;
function rootOf(top: Partial<Record<(typeof GROUPS)[number], Record<string, string>>>, target: (name: string) => string | undefined): string {
  const root: Record<string, string> = {};
  const seen: string[] = [];
  for (const group of GROUPS) {
    const declared = top[group];
    if (!declared || Object.keys(declared).length === 0) continue;
    seen.push(group);
    for (const name of Object.keys(declared)) {
      const version = target(name);
      if (version || group !== "optionalDependencies") root[name] = version ?? "";
    }
  }
  return `${seen.join("+")} ${JSON.stringify(root)}`;
}
interface Doc { workspaces?: Record<string, Record<string, Record<string, string>>> }
const doc: Doc = JSON.parse('{"workspaces":{"":{"dependencies":{"a":"^1"},"optionalDependencies":{"o":"*"},"extra":{"x":"y"}}}}');
console.log(rootOf(doc.workspaces?.[""] ?? {}, (name) => (name === "a" ? "1.2.3" : undefined)));
const none: Doc = {};
console.log(rootOf(none.workspaces?.[""] ?? {}, () => undefined));
console.log(rootOf({ devDependencies: { d: "1" } }, () => "9"));

export {};
