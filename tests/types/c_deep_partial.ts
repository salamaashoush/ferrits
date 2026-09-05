type Conf = { a: number; b: string };
type Opt<T> = { [K in keyof T]?: T[K] };
function fill(c: Opt<Conf>): string { return `${c.a ?? 0}${c.b ?? "-"}`; }
console.log(fill({ a: 1 }), fill({ b: "x" }));
