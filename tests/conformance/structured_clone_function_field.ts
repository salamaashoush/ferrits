// A layout whose type holds a function is copied as long as no function is in
// it, and node's `DataCloneError` is what a copy meeting one throws.
class Host {
  name = "Salama";
  onChange: ((s: string) => void) | undefined = undefined;
}
const quiet = structuredClone(new Host());
console.log(quiet.name, quiet.onChange);
const loud = new Host();
loud.onChange = (s) => console.log(s);
try {
  structuredClone(loud);
  console.log("cloned");
} catch (e) {
  console.log((e as Error).name);
}
