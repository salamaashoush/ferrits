interface Named { name: string }
interface Aged { age: number }
interface Person extends Named, Aged { city: string }
const p: Person = { name: "a", age: 2, city: "c" };
console.log(p.name, p.age, p.city);
