// Functions declared in one body that name one another, every turn.
//
//   ./target/release/ferrits --stats tests/leaks/function_families.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A function that calls itself, and two that call each other, used to be
// closures holding a cell holding the closure, which counting never frees and
// the collector cannot walk: 184 bytes a turn for one that escaped. A family
// shares one environment that holds none of its members, so what is left to
// go wrong is that environment's count and the slot each member is kept in.
const N = Number(process.argv[2] ?? "500");

function countdown(tag: string): (n: number) => number {
  const label = tag + "!";
  function down(n: number): number {
    return n <= 0 ? label.length : 1 + down(n - 1);
  }
  return down;
}

function parity(n: number, tag: string): boolean {
  const seen: string[] = [];
  return even(n);
  function even(k: number): boolean {
    seen.push(tag);
    return k === 0 ? true : odd(k - 1);
  }
  function odd(k: number): boolean {
    return k === 0 ? false : even(k - 1);
  }
}

// One member kept and the other let go, then read again through the first.
function kept(tag: string): () => number {
  const text = tag + tag;
  function size(): number {
    return text.length;
  }
  function measure(): number {
    const again = size;
    return again() + size();
  }
  return measure;
}

async function chained(tag: string): Promise<number> {
  const parts: string[] = [];
  async function first(): Promise<number> {
    parts.push(tag);
    return (await second(2)) + parts.length;
  }
  async function second(n: number): Promise<number> {
    await Promise.resolve();
    return n <= 0 ? 0 : (await second(n - 1)) + 1;
  }
  return first();
}

function handed(tag: string): number {
  const target = new EventTarget();
  let heard = 0;
  function onTick(): void {
    heard += tag.length;
  }
  function listen(): void {
    target.addEventListener("tick", onTick);
  }
  listen();
  target.dispatchEvent(new Event("tick"));
  target.removeEventListener("tick", onTick);
  return heard;
}

let seen = 0;
for (let i = 0; i < N; i++) {
  const tag = "t" + (i % 7);
  seen += countdown(tag)(3);
  seen += parity(i % 5, tag) ? 1 : 0;
  seen += kept(tag)();
  seen += await chained(tag);
  seen += handed(tag);
}
console.log("seen " + seen);
