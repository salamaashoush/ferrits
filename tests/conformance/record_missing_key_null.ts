// A record whose values may be `null` answers `undefined` for a key it has
// not got, which the type does not say: `||`, `??` and a test each take
// either absence, as `matchers[method] || matchers[ALL]` in a router does.
type Matcher = [RegExp, string[]];
const matchers: Record<string, Matcher | null> = Object.create(null);
matchers["ALL"] = [/x/, ["salama"]];
matchers["GET"] = null;
for (const m of ["GET", "POST", "ALL"]) {
  const matcher = (matchers[m] || matchers["ALL"]) as Matcher;
  const found = matchers[m];
  console.log(m, matcher[1][0], found ?? "absent", found === undefined, found === null, found ? "yes" : "no");
}
const lists: Record<string, string[] | null> = { a: ["ashoush"] };
const picked = lists["b"] || lists["a"];
console.log(picked?.[0], lists["b"]?.length, !lists["b"]);
