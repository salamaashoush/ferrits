// `x!` over a `null`, which fails the check behind the assertion as an
// `undefined` does, with node's message for reading through a `null`.
function find(key: string): Float32Array | null {
  return key === "a" ? new Float32Array(2) : null;
}

try {
  console.log(find("a")!.length);
  console.log(find("b")!.length);
} catch (e) {
  console.log((e as Error).name, (e as Error).message.startsWith("Cannot read properties of null"));
}
