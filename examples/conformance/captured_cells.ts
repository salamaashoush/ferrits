// A captured variable that is also assigned lives in a heap cell the closure
// and the frame share. Reading one borrows: the cell goes on holding what it
// holds, so anything that takes ownership of the value needs a reference of
// its own.
//
// Handing a cell read straight to a `return` gave away a reference nobody gave
// up. The caller released it, and the next read of the variable was a read of
// freed memory. It stayed hidden because a store into a cell did not release
// what it replaced either, and the two mistakes cancelled: fixing the leak is
// what made the wrong answer visible. A literal hides it too, because a
// literal is persistent and releasing one does nothing, so the value here has
// to be freshly built every turn.

function counter(): () => string {
  let held = "seed";
  return (): string => {
    held = "held " + held.length;
    return held;
  };
}

function accumulate(): () => number {
  let parts: string[] = [];
  return (): number => {
    parts = parts.concat(["p" + parts.length]);
    return parts.length;
  };
}

// The same value returned, thrown, put in an array, and put in an object, each
// of which takes ownership of what it is given.
function everyWay(): string {
  let held = "x";
  const ret = (): string => { held = held + "y"; return held; };
  const arr = (): string[] => { held = held + "y"; return [held, held]; };
  const obj = (): { f: string } => { held = held + "y"; return { f: held }; };
  const thrown = (): string => {
    held = held + "y";
    try { throw new Error(held); } catch (e) { return (e instanceof Error ? e.message : String(e)); }
  };
  return ret() + " " + arr().join("|") + " " + obj().f + " " + thrown();
}

const next = counter();
for (let i = 0; i < 4; i++) { console.log(next()); }

const add = accumulate();
for (let i = 0; i < 3; i++) { console.log("count:", add()); }

console.log(everyWay());

// Two closures over one cell see the same variable, and each of them
// reassigning it has to leave the other reading something live.
function shared(): string {
  let slot = "a";
  const write = (s: string): void => { slot = slot + s; };
  const read = (): string => { return slot; };
  write("b");
  const first = read();
  write("c");
  return first + "/" + read();
}
console.log(shared());

// `++` on a binding from an enclosing scope, which is not the same code path
// as `n = n + 1` and used to refuse it: the update looked only at the
// function's own locals and a module-level `let` is a global, so it answered
// "not in scope" for something the ordinary assignment beside it handled.
let ticks = 0;
function tick(): number {
  ticks++;
  return ticks;
}
const before = ticks;
tick();
tick();
console.log(before, ticks, tick());

// The same from inside a lambda, and both forms of it: the postfix answers
// what it was and the prefix what it became.
let inner = 10;
const bump = (): number => inner++;
const raise = (): number => ++inner;
console.log(bump(), raise(), inner);

// A `const` whose every use is a field access can live in the frame rather
// than on the heap, which is what makes a small object cost nothing. A closure
// is what takes that away, and used not to: what a lambda names it keeps, so
// an object read inside one outlives the statement that built it. Reading it
// after the frame returned was a read of freed memory, and the object never
// being allocated is why what leaked was the array under it rather than the
// object itself.
class Held {
  parts: string[];
  n: number;
  constructor(n: number) {
    this.parts = ["p", `${n}`];
    this.n = n;
  }
}

function keeps(): () => string {
  const p = new Held(3);
  return (): string => `${p.n}:${p.parts.join("")}`;
}
console.log(keeps()());

// The same binding written at the top of a file, which every function can
// reach without capturing anything: it becomes a module global, and a module
// global outlives every frame and is never dropped, so what it holds has to be
// on the heap or its fields are never released at all.
const origin = new Held(7);
function readsOrigin(): string {
  return `${origin.n}/${origin.parts.length}`;
}
console.log(readsOrigin());
