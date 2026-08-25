const m = new Map<string, number>();
m.set("a", 1);
console.log(m.get("a") === null, m.get("a") === undefined, m.get("a") == null);
console.log(m.get("zz") === null, m.get("zz") === undefined, m.get("zz") == null);
console.log("printed:", m.get("a"), m.get("zz"));

let a: string | null = null;
let b: string | undefined = undefined;
console.log(a === null, a === undefined, b === null, b === undefined);
console.log("vals:", a, b);

const empty: number[] = [];
console.log("pop empty:", empty.pop(), empty.pop() === undefined);
const one = [7];
console.log("pop one:", one.pop(), one.length);

const found = [1, 2, 3].find((n) => n > 10);
console.log("find miss:", found, found === undefined, found === null);
