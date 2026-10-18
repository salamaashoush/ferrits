// A process holding more than the exit helper's threshold leaves its memory to
// a helper on the way out: the status, the output written just before
// `process.exit`, and stderr all still arrive as node's do.
const keep: number[][] = [];
for (let i = 0; i < 1200; i++) keep.push(new Array<number>(8192).fill(i));
let sum = 0;
for (const row of keep) sum += row[row.length - 1]!;
console.log("rows", keep.length, sum);
console.error("leaving");
process.stdout.write("last line\n");
process.exit(3);
