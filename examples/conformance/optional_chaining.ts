interface Node2 { name: string; next: Node2 | null; }
const a: Node2 = { name: "a", next: null };
const b: Node2 = { name: "b", next: a };
console.log(b.next?.name, a.next?.name);
console.log(b.next?.next?.name ?? "end");

const m = new Map<string, string>();
m.set("k", "v");
console.log(m.get("k")?.length, m.get("zz")?.length);
console.log(m.get("zz")?.toUpperCase() ?? "missing");

const rows: string[] = ["one"];
console.log(rows[0]?.length, rows[9]?.length, rows[9]?.length ?? -1);
