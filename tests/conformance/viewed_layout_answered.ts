interface Identity {
  name: string;
  version: string;
}
interface Pkg {
  name: string;
  version: string;
  fetchName?: string;
}
function identityOf(pkg: Pkg): Identity {
  return { name: pkg.fetchName ?? pkg.name, version: pkg.version };
}
function show(id: Identity): string {
  return `${id.name}@${id.version}`;
}
const plain: Pkg = { name: "a", version: "1.0.0" };
const alias: Pkg = { name: "b", version: "2.0.0", fetchName: "real-b" };
// A `Pkg` read as an `Identity` makes the layout a view, so what `identityOf`
// answers with is a witness and not something a caller's frame can hold.
console.log(show(plain), show(alias));
console.log(identityOf(plain).version, identityOf(alias).name);
const kept = [plain, alias].map((p) => identityOf(p));
console.log(kept.map(show).join(" "), show(identityOf(alias)));
