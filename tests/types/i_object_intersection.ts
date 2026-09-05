type Named = { name: string };
type Aged = { age: number };
function show(v: Named & Aged): string { return `${v.name}:${v.age}`; }
console.log(show({ name: "a", age: 2 }));
