// A double the loop changes and a catch handler reads reaches the handler
// through a slot of its own; every handler here must see the value the loop
// had when the call threw, not the one it had when the loop began.

function maybe(i: number): number {
  if (i % 7 === 3) throw new Error("at " + i);
  return i * 0.5;
}

const fs: ((i: number) => number)[] = [maybe, (i: number) => i * 0.25];

let total = 0.25;
let caught = "";
for (let i = 0; i < 12; i++) {
  total += 1.5;
  try {
    total += maybe(i);
  } catch (e) {
    caught += `${(e as Error).message}:${total} `;
    total -= 0.125;
  }
}
console.log(total, caught.trim());

function run(f: (i: number) => number, n: number): string {
  let s = 0.5;
  let t = 1.25;
  const seen: number[] = [];
  for (let i = 0; i < n; i++) {
    t *= 1.5;
    try {
      s += f(i);
    } catch (e) {
      seen.push(s, t);
    } finally {
      s += 0.0625;
    }
  }
  return `${s} ${t} ${seen.join(",")}`;
}
for (const f of fs) console.log(run(f, 9));

let outer = 0.5;
for (let i = 0; i < 5; i++) {
  try {
    outer += 2.5;
    try {
      outer *= 1.25;
      if (i === 2) throw new Error("inner");
    } finally {
      outer -= 0.5;
    }
  } catch {
    console.log("outer caught", outer);
  }
}
console.log(outer);
