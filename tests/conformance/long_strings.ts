// A string built by repeated appending is a deeply nested rope internally.
// Flattening it must not recurse or cap its depth: this used to spin forever
// once the chain passed 64 links.
let s = "";
for (let i = 0; i < 5000; i++) { s = s + "ab"; }
console.log(s.length, s.slice(0, 6), s.slice(9994));
console.log(s.indexOf("ab"), s.lastIndexOf("ab"), s === s);

let mixed = "";
for (let i = 0; i < 300; i++) { mixed = mixed + i + ","; }
console.log(mixed.length, mixed.split(",").length, mixed.slice(0, 12));
