type Prefixed = { [K in `on${"a" | "b"}`]: number };
const p: Prefixed = { ona: 1, onb: 2 };
console.log(p.ona, p.onb);
