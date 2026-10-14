// A tuple as a string, and arrays of tuples sorted and flattened.
//
// A tuple converts to a string as an array does, each position with a comma
// between and a position past its length not there. `sort()` with nothing to
// compare by orders by those strings, and `flat()` over `Object.entries` is
// each name and each value in turn.
type Stamp = [size: string, mtime: string, ctime: string, ino: string];
const a: Stamp = ["1", "2", "3", "4"];
const b: Stamp | undefined = Date.now() > 0 ? ["1", "2", "3", "4"] : undefined;
console.log(`${a}` === `${b}`, `${a}`, String(a));
const mixed: [string, number, boolean?, (string | undefined)?] = ["x", 2];
console.log(`${mixed}`, `${["y", 3, true, undefined] as [string, number, boolean?, (string | undefined)?]}|`);
const bin: Record<string, string> = { b: "2", a: "1" };
console.log(Object.entries(bin).sort().flat().join(","), `${Object.entries(bin)}`);
export {};
