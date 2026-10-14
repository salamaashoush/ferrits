// A closure that names a binding declared below it.
//
// JavaScript captures the binding and not its value, so `const ask = () =>
// clearTimeout(hedge)` written above `const hedge = ...` reads what `hedge`
// holds when it runs. The closure takes a cell where it is made and the
// declaration below stores into that cell; a read while the cell is still
// empty is the temporal dead zone's `ReferenceError`.
function hedged(times: number): Promise<string> {
  return new Promise((resolve) => {
    let asked = 0;
    const ask = (): void => {
      asked++;
      if (asked < times) return;
      clearTimeout(hedge);
      resolve("asked " + asked + " " + label.length);
    };
    const hedge = setTimeout(() => resolve("too late"), 500);
    const label = "done";
    for (let i = 0; i < times; i++) ask();
  });
}
// A closure above a function declared below it that captures something later still.
function memoised(): string {
  const cache = new Map<string, string>();
  const corgi = (name: string) => cache.get(name) ?? load(name);
  const prefix = "p:";
  function load(name: string): string {
    const made = prefix + name;
    cache.set(name, made);
    return made;
  }
  return corgi("a") + corgi("a") + corgi("b");
}
// One with a destructured binding below, and a `let` assigned later.
function stopper(): string {
  const log: string[] = [];
  const stop = (): void => {
    log.push("stop " + state.count + " " + first + " " + extra);
  };
  const state = { count: 2 };
  const [first] = ["f"];
  let extra = "e1";
  stop();
  extra = "e2";
  state.count = 3;
  stop();
  return log.join(",");
}
console.log(await hedged(3));
console.log(memoised());
console.log(stopper());

// Read before its declaration has run: the temporal dead zone.
function early(): string {
  const peek = (): string => late.toUpperCase();
  try {
    return peek();
  } catch (error) {
    return (error as Error).name + ": " + (error as Error).message;
  } finally {
    void 0;
  }
  const late = "x";
}
console.log(early());
export {};
