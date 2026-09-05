type Inner = "a" | "b";
type Outer = Inner | "c";
function show(v: Outer): string { return v; }
console.log(show("a"), show("c"));
