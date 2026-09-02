const m = new Map<string, number[]>();
m.set("a", [1, 2]);
console.log(m.get("a")?.length ?? 0, m.size);
