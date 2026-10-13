// A tuple written from another, and an array read as one.
//
// `[...stamp, integrity]` is each position of `stamp` and then one more, so
// it is as long as those come to and each lands where the tuple it is
// written into says. `xs.slice(0, 4) as Stamp` reads an array as a tuple:
// long enough, and each position what the tuple names, or the program stops
// where the assertion is written.
type Stamp = [size: string, mtime: string, ctime: string, ino: string];
type TarballStamp = [...Stamp, integrity?: string];
const stamped = new Map<string, TarballStamp>();
function same(a: Stamp | undefined, b: Stamp): boolean {
  return !!a && a.every((x, i) => x === b[i]);
}
function keep(source: string, stamp: Stamp, integrity: string | undefined): void {
  stamped.set(source, [...stamp, integrity]);
}
function check(stamp: Stamp | undefined, recorded: TarballStamp | null | undefined, integrity: string | undefined): boolean {
  if (recorded?.[4] === undefined || recorded[4] !== integrity) return false;
  return same(stamp, recorded.slice(0, 4) as Stamp);
}
keep("s", ["1", "2", "3", "4"], "sha");
console.log(stamped.get("s")?.join("|"), check(["1", "2", "3", "4"], stamped.get("s"), "sha"), check(["1", "2", "3", "5"], stamped.get("s"), "sha"));
function pair(xs: (number | undefined)[]): string {
  try {
    const [a, b] = xs as [number, number];
    return `${a}+${b}`;
  } catch (error) {
    return (error as Error).name;
  }
}
console.log(pair([1, 2]), pair([1, 2, 3]));
const wide: [string, number, boolean?] = [...(["a", 1] as [string, number])];
console.log(wide.length, wide[2], wide[0], wide[1]);
export {};
