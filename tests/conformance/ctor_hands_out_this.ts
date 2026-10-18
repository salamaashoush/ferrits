// A constructor that hands `this` to an object that keeps it: the object
// built by `new` is reachable from what it handed itself to, so it cannot
// live in the frame that ran `new` even where that frame only reads one field.
abstract class Mapper { abstract map(t: number): number; }
class Plain extends Mapper { map(t: number): number { return t; } }
class Info { p: number; constructor(p: number) { this.p = p; } }
class Ctx {
  inferences: Info[];
  mapper: Mapper;
  other: Mapper;
  sites: number[] = [];
  constructor(inferences: Info[]) {
    this.inferences = inferences;
    this.mapper = new InfMapper(this, true);
    this.other = new InfMapper(this, false);
  }
}
class InfMapper extends Mapper {
  readonly context: Ctx;
  readonly fixing: boolean;
  constructor(context: Ctx, fixing: boolean) { super(); this.context = context; this.fixing = fixing; }
  map(t: number): number {
    const inf = this.context.inferences;
    for (let i = 0; i < inf.length; i++) if (inf[i]!.p === t) return i + 100;
    return t;
  }
}
function make(n: number): Mapper {
  const c = new Ctx([new Info(n), new Info(n + 1)]);
  return c.mapper;
}
let sum = 0;
const kept: Mapper[] = [new Plain()];
for (let i = 0; i < 20000; i++) {
  const m = make(i);
  kept.push(m);
  if (kept.length > 50) kept.shift();
  sum += m.map(i + 1);
}
console.log(sum, kept.length);

// The same built by a function that only answers it, whose storage would
// otherwise be the caller's frame.
function create(n: number): Ctx {
  return new Ctx([new Info(n)]);
}
function viaCreate(n: number): Mapper {
  const c = create(n);
  return c.mapper;
}
let total = 0;
for (let i = 0; i < 1000; i++) total += viaCreate(i).map(i);
console.log(total);
