// No annotations anywhere: this is JavaScript. What types it is `lib.d.ts`
// beside it, which is how a published package ships.
export function add(a, b) {
  return a + b;
}

export function greet(who) {
  return "hi " + who;
}

export const VERSION = "1.2.3";
