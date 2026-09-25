// Writing an array's `length` truncates it, releasing what the cut-off slots
// held, or extends it; anything but a whole number below 2^32 throws.

const xs = [1, 2, 3, 4, 5];
xs.length = 3;
console.log(xs, xs.length);
const set = (xs.length = 2);
console.log(set, xs);
xs.length += 1;
xs[2] = 9;
console.log(xs);
xs.length -= 2;
console.log(xs.length++, xs.length, ++xs.length);
xs[1] = 7;
xs[2] = 8;
console.log(xs);
xs.length = 0;
console.log(xs, xs.length);

const words = ["alpha", "beta", "gamma", "delta"];
const kept = words[3];
words.length = 1;
console.log(words, kept);

class Node2 {
  readonly name: string;
  constructor(name: string) {
    this.name = name;
  }
}
const nodes = [new Node2("a"), new Node2("b"), new Node2("c")];
const survivor = nodes[2];
nodes.length = 1;
nodes.push(new Node2("d"));
console.log(nodes.map((n) => n.name).join(","), survivor?.name);

for (const bad of [-1, 1.5, 2 ** 32, NaN]) {
  const ys = [1, 2];
  try {
    ys.length = bad;
    console.log("set", ys.length);
  } catch (e) {
    console.log(bad, (e as Error).name, (e as Error).message, ys.length);
  }
}

// A loop bounded by the length it shortens.
const zs = [10, 20, 30, 40, 50, 60];
let seen = "";
for (let i = 0; i < zs.length; i++) {
  seen += zs[i] + " ";
  if (i === 1) zs.length = 3;
}
console.log(seen.trim(), zs.length);

let empty: number[] = [];
empty.length ||= 2;
empty[0] = 7;
empty[1] = 8;
console.log(empty, (empty.length &&= 1), empty, (empty.length ??= 5));

function drain(q: string[]): string {
  let out = "";
  while (q.length > 0) {
    out += q[q.length - 1];
    q.length--;
  }
  return out;
}
console.log(drain(["x", "y", "z"]));
