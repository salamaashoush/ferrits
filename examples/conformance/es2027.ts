// The ECMAScript 2027 members this compiler has.
//
// `NEXT-ES2027.md` is the brief and `es/LEDGER.md` the inventory. Four
// proposals join the seven ES2026 added, and only one of them is here so far:
// Explicit Resource Management waits on computed method names and on `Symbol`
// being a type, Joint Iteration is declared and not built, and Temporal is
// nine types before it is a surface.

// `Atomics.pause` is the one member of `Atomics` that needs no threads. It
// says the caller is spinning, and doing nothing is a valid implementation, so
// having no other thread to yield to makes it cheap rather than wrong. Every
// other member of that surface is an operation on memory another thread can
// see, and every count here is thread-local, so all of those are declared and
// refused by name.
function pause(label: string, run: () => void): void {
  try {
    run();
    console.log(label, "undefined");
  } catch (e) {
    console.log(label, (e as Error).name);
  }
}

pause("none    ", () => Atomics.pause());
pause("zero    ", () => Atomics.pause(0));
pause("positive", () => Atomics.pause(10));

// A negative count is allowed, the argument being a hint about how long the
// caller has already spun rather than a length.
pause("negative", () => Atomics.pause(-5));

// The argument has to be an integer, and that is the specification's
// `IsIntegralNumber` rather than "has no fractional part": an infinity is its
// own truncation and is still refused, and NaN fails either way. A large
// finite double is an integer to both this and node.
pause("float   ", () => Atomics.pause(1.5));
pause("nan     ", () => Atomics.pause(NaN));
pause("infinity", () => Atomics.pause(Infinity));
pause("large   ", () => Atomics.pause(1e21));

// What it is for: a back-off inside a loop that is waiting on something. With
// one thread there is nothing to wait for, so what this checks is that the
// hint costs the loop nothing observable.
let spins = 0;
for (let i = 0; i < 5; i++) {
  Atomics.pause(i);
  spins += 1;
}
console.log("spun    ", spins);
