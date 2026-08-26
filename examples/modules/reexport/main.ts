import { name, betaName, SIZE, Tag } from "./index.ts";

console.log("main evaluated");
console.log(name());
console.log(betaName());
console.log(SIZE);
console.log(new Tag("b").render());

const later = await import("./alpha.ts");
console.log(later.name(), later.SIZE);
