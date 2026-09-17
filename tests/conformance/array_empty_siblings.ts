const integers = [[], [1n, -2n], []];
integers[0]!.push(1n << 100n);
console.log(integers.map(row => row.join(",")).join(";"));

const strings = [[], ["saladin"], []];
strings[0]!.push("sashoush");
console.log(strings.map(row => row.join(",")).join(";"));

const nested = [[[]], [[1, 2]], [[]]];
nested[0]![0]!.push(3);
console.log(nested.map(rows => rows.map(row => row.join(",")).join(";")).join("|"));

const populated = [[4n], [5n]];
const spread = [[], ...populated];
spread[0]!.push(6n);
console.log(spread.map(row => row.join(",")).join(";"));

let visits = "";
function visit(value: number): number {
  visits += value;
  return value;
}
const ordered = [[], [visit(1)], [], [visit(2)]];
console.log(visits, ordered.map(row => row.join(",")).join(";"));
