const modes = ["read", "write"] as const;
type Mode = (typeof modes)[number];
const m: Mode = "read";
console.log(m, modes.length);
