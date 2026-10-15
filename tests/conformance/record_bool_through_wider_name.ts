// A boolean stored through the wider name of a record of booleans,
// whether written there or parsed from a document.
const flags: Record<string, boolean> = { a: false };
const wide: Record<string, unknown> = flags;
wide["b"] = true;
wide["c"] = JSON.parse("true");
console.log(flags);
export {};
