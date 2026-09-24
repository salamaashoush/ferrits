// A method read as a value off an object typed by an interface, or off a
// class instance viewed through a type naming it: what JavaScript reads is
// the function, called later with no receiver. A member the value does not
// have reads `undefined` through a view that declares it optional.
interface Maybe { hit?(k: number): number; }
class Doubler implements Maybe {
  hit(k: number): number { return k * 2; }
}
class Tripler implements Maybe {
  factor = 3;
  hit(k: number): number { return k * 3; }
}
function takeView(m: Maybe): void {
  const g = m.hit;
  console.log(typeof g, g?.(7));
}
takeView({ hit: (k: number) => k + 1 });
takeView({});
takeView(new Doubler());
takeView(new Tripler());
interface MaybeHit { hit?(k: number): number; }
const fullHit: MaybeHit = { hit: (k: number) => k * 2 };
const emptyHit: MaybeHit = {};
console.log((fullHit.hit as (k: number) => number)(4));
const gHit = fullHit.hit as (k: number) => number;
console.log(gHit(5));
try { console.log((emptyHit.hit as (k: number) => number)(1)); } catch (e) { console.log((e as Error).name, (e as Error).message); }
const hHit = fullHit.hit;
console.log(hHit?.(6));
class Ctx { length = 256; start(): number { return 1; } }
const ctx = new Ctx();
console.log("close", typeof (ctx as unknown as { close?: unknown }).close);
console.log("length", (ctx as unknown as { length?: number }).length);
const s = (ctx as unknown as { start?: () => number }).start;
console.log(typeof s, s?.());
export {};
