type Ev = `on${Capitalize<"click" | "move">}`;
const e: Ev = "onClick";
console.log(e);
