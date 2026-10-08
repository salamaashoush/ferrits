// An array spread into a list whose element is wider than its own is
// converted a value at a time. Each element was read as the type it was going
// into, which put a `double` where the IR wanted a `ptr` and the module did
// not assemble.

const words = ["a", "b"];
const halves = [1.5, 2];
const counts = [3, 4];

const mixed: (string | number)[] = [...words, ...halves];
const optional: (number | undefined)[] = [...counts, undefined];
const labelled: (string | boolean)[] = ["start", ...words, true];

console.log(mixed, optional, labelled);
console.log(mixed.map((v) => typeof v), optional.length, labelled.join("/"));
