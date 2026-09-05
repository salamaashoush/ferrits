interface HasId { id: number }
type WithName = { name: string };
const v: HasId & WithName = { id: 1, name: "x" };
console.log(v.id, v.name);
