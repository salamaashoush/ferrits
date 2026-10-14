// Functions declared in one body, naming one another wherever they are
// written.
//
// A declaration is hoisted: its name is bound from the top of the body that
// declares it, so a function may call one written below it, two may call each
// other, and a statement may call one the text has not reached yet. Each read
// of a name is the one function, with one identity, whichever of them reads
// it and however it got there.
// A helper below its caller, and one that calls itself.
export {};
function pool(size: number): { grow(count?: number): number; total(): number } {
  let alive = 0;
  function grow(count = 1): number {
    for (; count > 0; count--) start();
    return alive;
  }
  function start(): void {
    if (alive >= size) return;
    alive++;
  }
  function total(): number {
    return alive;
  }
  return { grow, total };
}
const p = pool(3);
console.log("pool:", p.grow(), p.grow(5), p.total());

function countdown(tag: string): (n: number) => string {
  const label = tag + ":";
  function down(n: number): string {
    return n <= 0 ? label : down(n - 1) + n;
  }
  return down;
}
console.log("escaped:", countdown("a")(3), countdown("b")(2));

// Two that call each other, and a use above both.
function parity(n: number): string {
  return even(n) ? "even" : "odd";
  function even(k: number): boolean {
    return k === 0 ? true : odd(k - 1);
  }
  function odd(k: number): boolean {
    return k === 0 ? false : even(k - 1);
  }
}
console.log("parity:", parity(10), parity(7));

// What a member captured is its own, and a call above the declaration waits
// for nothing but the `const` it reads.
function scaled(by: number): number[] {
  const base = 10;
  const out = [twice(1), thrice(1)];
  function twice(n: number): number {
    return n * 2 * by + base;
  }
  function thrice(n: number): number {
    return twice(n) + n * by;
  }
  return out;
}
console.log("scaled:", scaled(3).join(","));

// A closure written above a declaration holds the function it names.
function later(): string {
  const shout = (s: string) => loud(s) + loud("?");
  return shout("x");
  function loud(s: string): string {
    return s.toUpperCase() + "!";
  }
}
console.log("captured above:", later());

// One function is one object: registered by one member, removed by another.
function listeners(): string {
  const target = new EventTarget();
  const heard: string[] = [];
  function onTick(): void {
    heard.push("tick");
  }
  function listen(): void {
    target.addEventListener("tick", onTick);
  }
  function deafen(): void {
    target.removeEventListener("tick", onTick);
  }
  listen();
  target.dispatchEvent(new Event("tick"));
  deafen();
  target.dispatchEvent(new Event("tick"));
  function same(): boolean {
    return onTick === handler();
  }
  function handler(): () => void {
    return onTick;
  }
  return heard.join(",") + " " + same();
}
console.log("identity:", listeners());

// Asynchronous members, a generator, and one handed to a timer by name.
async function fetched(): Promise<string> {
  const log: string[] = [];
  async function first(): Promise<number> {
    log.push("first");
    return (await second(2)) + 1;
  }
  async function second(n: number): Promise<number> {
    log.push("second");
    await Promise.resolve();
    return n <= 0 ? 0 : (await second(n - 1)) + 10;
  }
  function* steps(n: number): Generator<number> {
    if (n > 0) {
      yield n;
      yield* steps(n - 1);
    }
  }
  const total = await first();
  return log.join(",") + " " + total + " " + [...steps(3)].join("");
}

function retried(times: number): Promise<number> {
  return new Promise((resolve) => {
    let asked = 0;
    function ask(): void {
      asked++;
      if (asked < times) setTimeout(ask, 1);
      else resolve(asked);
    }
    ask();
  });
}

// A block has a family of its own, made each time the block is entered.
function perTurn(): string {
  const out: string[] = [];
  for (let i = 0; i < 3; i++) {
    out.push(label());
    function label(): string {
      return i === 0 ? "first" : again(i);
    }
    function again(n: number): string {
      return "turn" + n;
    }
  }
  return out.join(",");
}
console.log("per block:", perTurn());

// A member taken as a value above what it captured: the name is good from
// the top of the body, and the table it reads is there by the time it runs.
function handedEarly(): string {
  const api = { read: readIt, twice: (n: number) => readIt(n) + readIt(n) };
  const table = ["a", "b", "c"];
  function readIt(n: number): string {
    return table[n] ?? "?";
  }
  const memo = (n: number) => cached.get(n) ?? fill(n);
  const cached = new Map<number, string>();
  function fill(n: number): string {
    const made = readIt(n) + "!";
    cached.set(n, made);
    return made;
  }
  return api.read(1) + api.twice(2) + memo(0) + memo(0) + cached.size;
}
console.log("handed early:", handedEarly());

console.log("async:", await fetched());
console.log("retried:", await retried(3));
