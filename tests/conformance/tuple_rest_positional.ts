// `(...args: [A, B]) => R` is `(a: A, b: B) => R`. A function of either
// spelling goes where the other is declared, a listener list typed through a
// generic rest calls each listener with its own arguments, and a rest a
// callee only reads is its own however the caller passed it.
type Listener<A extends unknown[]> = (...args: A) => void;

class Slot<A extends unknown[]> {
  fns: Listener<A>[] = [];
  call(...args: A): void {
    for (const f of this.fns) f(...args);
  }
}

const words = new Slot<[string, number]>();
words.fns.push((w, n) => console.log("plain", w.repeat(n)));
words.fns.push((...args: [string, number]) => console.log("rest", args.length, args[0], args[1]));
words.fns.push(function (this: void, ...args) {
  args[0] = "changed";
  console.log("mutated", args[0]);
});
words.fns.push((w) => console.log("after", w));
words.call("ab", 2);

function declared(...args: [number, number]): void {
  console.log("declared", args[0] + args[1]);
}
const asPlain: (a: number, b: number) => void = declared;
asPlain(1, 2);
const asRest: Listener<[number, number]> = declared;
asRest(3, 4);

let kept: [string] | undefined;
function keep(...args: [string]): void {
  kept = args;
}
keep("held");
keep(`made ${String(kept?.[0])}`);
console.log(kept?.[0]);

function count(...args: [string, string]): number {
  return args[0].length + args[1].length;
}
let total = 0;
for (let i = 0; i < 3; i++) total += count(`a${i}`, "bc".repeat(i));
console.log(total);
