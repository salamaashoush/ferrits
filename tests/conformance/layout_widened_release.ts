// A wider layout released through a narrower type. `B` begins with `A`, so a
// `B` sits in an `A` slot by the prefix rule, and the slot's release is
// chosen by its static type. Every layout on either side of such a pair
// writes its number into the header at allocation, and a release through
// the narrower one reads it back and runs the release the value actually
// needs, so under `--rc-check` the block is freed at the size it was
// allocated with and the fields past the prefix are dropped rather than
// leaked. `docs/design/contract.md` carried this as the open invariant.
interface A { a: string }
interface B extends A { z: string }
interface C extends B { q: string[] }

function widen(b: B): A { return b; }
// Two hops: a `C` reaches a `B` slot and the `B` reaches an `A` slot, so the
// record has the two pairs and the release through `A` has to know a `C`
// may be there.
function makeB(n: number): B {
  const c: C = { a: `a${n}`, z: "z", q: ["one", "two"] };
  return c;
}
const hopped: A = widen(makeB(1));

const b: B = { a: "AYE", z: "ZED" };
const c: C = { a: "AC", z: "ZC", q: ["one", "two"] };
const list: A[] = [b, c, { a: "plain" }];
const one: A = widen({ a: "fresh", z: "made" });
const holder: { inner: A | null } = { inner: null };
for (let i = 0; i < 3; i++) {
  holder.inner = i % 2 === 0 ? c : b;
}
console.log(list.map((x) => x.a).join(","), one.a, holder.inner?.a, list.length, hopped.a);
