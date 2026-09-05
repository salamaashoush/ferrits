// tsc-diverges: TS2532 -- `rmw[i] += 10` under an index this compiler proved
// inside the array keeps the plain element type. `tsc
// --noUncheckedIndexedAccess` has no such proof and always adds `undefined`,
// so it asks for a check that cannot fail.
// A store past the end of an array grows it, and growing it moves the payload.
// The compiler skips that call only where it proved the index inside the array
// already, so every shape that is not that one has to still grow.

// The shape that is proved: the index is the loop's own variable and the loop
// is bounded by this array's length, so nothing here can grow.
const same = [1, 2, 3, 4];
for (let i = 0; i < same.length; i++) same[i] = same[i]! * 2;
console.log(same.join(","), same.length);

// A different array, which may be shorter than the one bounding the loop.
const src = [1, 2, 3, 4, 5];
const dst: number[] = [];
for (let i = 0; i < src.length; i++) dst[i] = src[i]! + 100;
console.log(dst.join(","), dst.length);

// A shifted index into the bounding array, which runs one past the end. The
// bound is taken first, because reading `length` afresh each turn against an
// index that grows it is a loop with no end.
const shifted = [1, 2, 3];
const shiftEnd = shifted.length;
for (let i = 0; i < shiftEnd; i++) shifted[i + 1] = i;
console.log(shifted.join(","), shifted.length);

// A second store at a different index disqualifies the whole loop, so the
// bounded one keeps its check too.
const both = [0, 0, 0];
const bothEnd = both.length;
for (let i = 0; i < bothEnd; i++) { both[i] = i; both[i + 3] = i * 10; }
console.log(both.join(","), both.length);

// Growing by assignment outside any loop. What the skipped indices read back
// as is where a dense payload and a sparse JavaScript array part company, so
// this asks only about the length and the element that was written.
const holes: number[] = [];
holes[3] = 9;
console.log(holes.length, holes[3]);

// A loop whose body pushes is not the shape either, and it terminates because
// the bound is read afresh each turn.
const grow = [1, 2];
let guard = 0;
for (let i = 0; i < grow.length; i++) {
  grow[i] = grow[i]! + 1;
  if (guard < 2) { grow.push(9); guard = guard + 1; }
}
console.log(grow.join(","), grow.length);

// Read-modify-write and compound assignment through the proved index.
const rmw = [1, 2, 3];
for (let i = 0; i < rmw.length; i++) rmw[i] += 10;
console.log(rmw.join(","));
