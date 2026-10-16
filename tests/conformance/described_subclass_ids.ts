// A box made of a base-typed value carries its own class's id, which every
// switch over a box's id has an arm for: printed, stringified, written as
// JSON and listed as the subclass, beside the base boxed as itself.
class Zed { n = 1; toString() { return "Zed"; } }
class Aa extends Zed { m = 2; toString() { return "Aa"; } }
const z: Zed = new Aa();
const u: unknown[] = [z, { x: 1 }, new Zed(), [1, "a"], () => 1];
console.log(String(u[0]), String(u[1]), String(u[2]), `${u[0]}`);
console.log(u[0], u[1], u[2]);
console.log(u);
console.log(JSON.stringify(u[0]), JSON.stringify(u.slice(0, 3)));
const one: unknown = z;
if (typeof one === "object" && one !== null) {
  console.log("m" in one, "n" in one, "q" in one, Object.keys(one));
}
