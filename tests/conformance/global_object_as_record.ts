// The global object read as a record: what it has under a name, a namespace
// or a builtin's static side among them, and nothing under a name it has not
// got or under a symbol nothing put there.
const DISPATCHER = Symbol.for("undici.globalDispatcher.1");
const bySymbol = globalThis as unknown as Record<symbol, object | undefined>;
console.log(typeof bySymbol[DISPATCHER], bySymbol[Symbol.for("x")] === undefined);
const byName = globalThis as unknown as Record<string, unknown>;
const name: string = ["pro", "cess"].join("");
console.log(typeof byName[name], typeof byName["nothing"], "nothing" in byName);
console.log(typeof byName["Math"], typeof byName["globalThis"], byName["NaN"], byName["undefined"]);
export {};
