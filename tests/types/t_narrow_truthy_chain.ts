// `if (options?.make)` is true only where `options` is there and `make` is,
// so the branch that took it has both, which is how every options bag is
// read. The negation proves nothing about the base: an absent `options` and
// a present one with no `make` both fall through.
interface Options { readonly defaultValue?: string; readonly make?: number; readonly deep?: { readonly n?: number } }
function init(key: string, options?: Options): string {
  let out = key;
  if (options?.defaultValue) {
    out += options.defaultValue;
  }
  if (options?.make) {
    out += String(options.make * 2);
  }
  if (options?.deep?.n) {
    out += `:${options.deep.n}`;
  }
  if (!options?.make) {
    out += "!";
  }
  return out;
}
console.log(
  init("a"),
  init("b", { defaultValue: "d" }),
  init("c", { make: 3 }),
  init("e", { defaultValue: "", make: 0 }),
  init("f", { deep: { n: 4 }, make: 1 }),
);
