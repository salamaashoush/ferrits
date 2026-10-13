// Promises of two types under one name.
//
// `(full && a.get(k)) || b.get(k) || c.get(k)` over maps of
// `Promise<View>` and `Promise<View | undefined>` is a promise of either,
// so `catch` and `await` read it as one promise and not as a value that
// might be one of two.
interface Base { version(v: string): string | undefined }
interface View extends Base { usable(): boolean }
const view: View = { version: (v) => (v === "1" ? "one" : undefined), usable: () => true };
const fullPeeks = new Map<string, Promise<View | undefined>>();
const corgis = new Map<string, Promise<View>>();
const peeks = new Map<string, Promise<View | undefined>>();
corgis.set("a", Promise.resolve(view));
peeks.set("b", Promise.reject(new Error("no")));
fullPeeks.set("c", Promise.resolve(undefined));
async function find(name: string, full: boolean, version: string): Promise<string> {
  const known = (full && fullPeeks.get(name)) || corgis.get(name) || peeks.get(name);
  if (known) {
    const found = (await known.catch(() => undefined))?.version(version);
    if (found) return found;
  }
  return "none";
}
console.log(await find("a", false, "1"), await find("b", true, "1"), await find("c", true, "1"), await find("z", false, "1"));
export {};
