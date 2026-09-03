// tsllvm-refuses: has no property `y`
//
// A class and an interface of the same name merge in TypeScript and do not
// here. Refused rather than built, because the merge as TypeScript defines it
// is unsound: nothing assigns `y`, `tsc` types it `number`, and node prints
// `undefined`. A `number` field in the layout would print `0`, which is a
// divergence; leaving it out and refusing the read is a refusal.
class Point {
  x = 1;
}
interface Point {
  y: number;
}

const p = new Point();
console.log(p.x, p.y);
