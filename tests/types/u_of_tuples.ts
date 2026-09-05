// The same over tuples, whose lengths are known at compile time and differ.
function count(p: [number, number] | [string]): number { return p.length; }
console.log(count([1, 2]), count(["a"]));
