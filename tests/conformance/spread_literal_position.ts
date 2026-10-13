// A literal spread into another is typed by the position the outer one is in.
//
// `...(off && { offRegistry: true })` into a layout declaring
// `offRegistry?: true` writes the `true` the layout names, where a literal on
// its own would have written a `boolean` and been refused. The inner literal
// is held to the properties it writes and to nothing else of the position.
interface Entry { name: string; fetchName?: string; offRegistry?: true; kind?: "tarball" | "git"; version: string }
function make(name: string, real: string, elsewhere: boolean): Entry {
  return {
    name,
    ...(real !== name && { fetchName: real }),
    ...(elsewhere && { offRegistry: true, kind: "git" }),
    version: "1",
  };
}
console.log(JSON.stringify(make("a", "a", false)), JSON.stringify(make("a", "b", true)));
const plain: Entry = { ...{ name: "p", kind: "tarball" }, version: "2" };
console.log(JSON.stringify(plain));
export {};
