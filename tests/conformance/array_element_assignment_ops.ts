// `??=`, `||=`, `&&=` and `op=` on an array's element, which read what is
// there before they write. Past the end there is nothing, and nothing is
// `undefined`: nullish and falsy, NaN to add to and the word to append to.
// Growing the array first put a zero there, so `list[3] ??= 7` stored nothing
// and `&&=` past the end made the array longer.

const list: (number | undefined)[] = [1, undefined, 3];
list[1] ??= 5;
list[0] ??= 9;
list[3] ??= 7;
console.log(list, list.length);
const flags: boolean[] = [true, false];
flags[0] &&= false;
flags[1] ||= true;
flags[2] &&= true;
console.log(flags, flags.length);
const names: (string | null)[] = [null, "b"];
names[0] ??= "a";
names[1] ??= "z";
names[2] ??= "c";
console.log(names);
const counts: number[] = [0, 2];
counts[0] ||= 10;
counts[1] &&= 20;
counts[1]! **= 2;
counts[2] ||= 30;
console.log(counts, (counts[3] ||= 40), counts.length);
let i = 0;
const xs: (number | undefined)[] = [undefined, undefined];
xs[i++] ??= 1;
console.log(xs, i);
const grid: number[][] = [[0, 1], [2, 0]];
grid[0]![0] ||= 9;
grid[1]![1] ||= 8;
console.log(grid);
const t: [number | undefined, string] = [undefined, "x"];
t[0] ??= 4;
console.log(t);
const totals: number[] = [1.5];
totals[1]! += 2;
totals[0]! += 2;
const words: string[] = ["a"];
words[1] += "!";
words[0] += "!";
console.log(totals, words);
const lists: number[][] = [];
(lists[0] ??= []).push(1);
(lists[0] ??= []).push(2);
console.log(lists);
