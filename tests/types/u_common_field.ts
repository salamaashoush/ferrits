type A = { kind: "a"; shared: number };
type B = { kind: "b"; shared: number };
function pick(v: A | B): number { return v.shared; }
console.log(pick({ kind: "a", shared: 1 }), pick({ kind: "b", shared: 2 }));
