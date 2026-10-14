interface Shape {
  bin?: Record<string, string>;
  peerDependencies?: Record<string, string>;
  peers?: Record<string, string>;
}
function sorted(map: Record<string, string> | undefined): Record<string, string> | undefined {
  const pairs = Object.entries(map ?? {}).sort(([a], [b]) => (a < b ? -1 : 1));
  return pairs.length === 0 ? undefined : Object.fromEntries(pairs);
}
function sameAll(pairs: { shape: Shape; entry: Shape }[]): boolean {
  return pairs.every(({ shape, entry }) => {
    if (!entry) return false;
    return (["bin", "peerDependencies", "peers"] as const).every(
      (field) => JSON.stringify(sorted(shape[field]) ?? {}) === JSON.stringify(sorted(entry[field]) ?? {}),
    );
  });
}
console.log(
  sameAll([{ shape: { bin: { b: "1", a: "2" } }, entry: { bin: { a: "2", b: "1" } } }]),
  sameAll([{ shape: { peers: { x: "1" } }, entry: {} }]),
);
