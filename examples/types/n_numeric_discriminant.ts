type Msg = { tag: 0; a: number } | { tag: 1; b: string };
function show(m: Msg): string { return m.tag === 0 ? `${m.a}` : m.b; }
console.log(show({ tag: 0, a: 1 }), show({ tag: 1, b: "x" }));
