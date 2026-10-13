// A number literal type is held as a number is, and so is one that may be
// absent: `1 | 2 | undefined` in a field, an element, a class, a map, read
// out of a document and compared, each as `number | undefined` would be.
type Level = 1 | 2 | 3;
interface Holder {
  level?: Level;
  flag?: true;
}
const holders: Holder[] = [{ level: 2 }, {}, { level: 3, flag: true }];
console.log(holders.map((h) => h.level ?? 0), JSON.stringify(holders));

const parsed = JSON.parse('{"level":3}') as Holder;
console.log(parsed.level, parsed.level === 3, parsed.flag);

class Box {
  level: Level | undefined = undefined;
  set(l: Level): void {
    this.level = l;
  }
}
const box = new Box();
console.log(box.level);
box.set(1);
console.log(box.level, box.level === 1);

let maybe: Level | null = null;
console.log(maybe);
maybe = Math.random() < 2 ? 2 : null;
console.log(maybe, typeof maybe, maybe === null ? "none" : maybe + 1);

const levels = new Map<string, Level | undefined>([["a", 1], ["b", undefined]]);
console.log(levels.get("a"), levels.get("b"), levels.get("c"), [...levels.values()]);

const wide: number | undefined = Math.random() < 2 ? 3 : undefined;
const narrow = wide as Level | undefined;
const absent = (Math.random() > 2 ? 3 : undefined) as Level | undefined;
console.log(narrow, absent, [narrow, absent].map((v) => v ?? -1));

function pick(level?: Level): string {
  return level === undefined ? "default" : `level ${level}`;
}
console.log(pick(), pick(2), pick(narrow), pick(absent));
