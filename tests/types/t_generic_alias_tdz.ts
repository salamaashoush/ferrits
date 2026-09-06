function make<T>(value: T) { return value; }
function invoke(): string { return alias("after"); }
try { console.log(invoke()); } catch (error) {
  // Bun appends a period to this engine-generated message.
  if (error instanceof Error) console.log(error.name,
    error.message.startsWith("Cannot access 'alias' before initialization"));
}
const alias = make;
console.log(invoke());
