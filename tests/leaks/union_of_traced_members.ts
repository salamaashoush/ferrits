// A union told apart by a discriminant, one member of which reaches itself,
// built and let go of every turn through an array of the union.
//
//   ./target/release/ferrits --stats tests/leaks/union_of_traced_members.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A member that can reach itself is one the cycle collector walks, and its
// header says so in a bit above the layout's number. The union's release
// switches on that number, so it has to read the number without the bit: read
// with it, no arm matched and every tree stayed.
type Tree = { kind: "leaf"; n: number } | { kind: "pair"; left: Tree; right: Tree; up?: Tree };

const N = Number(process.argv[2] ?? "500");

function build(depth: number): Tree {
  if (depth === 0) return { kind: "leaf", n: depth };
  return { kind: "pair", left: build(depth - 1), right: build(depth - 1) };
}

function sum(t: Tree): number {
  return t.kind === "leaf" ? t.n + 1 : sum(t.left) + sum(t.right);
}

let seen = 0;
const kept: Tree[] = [];
for (let i = 0; i < N; i++) {
  kept.push(build(2));
  seen += sum(kept[kept.length - 1]!);
  kept.pop();
}
console.log("seen " + seen);
