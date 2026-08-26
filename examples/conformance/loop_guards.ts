// `b[i] = v` inside `for (i = 0; i < a.length; i++)` cannot grow `b` when `b`
// is already as long as `a`, so the loop is emitted twice: once behind that
// test with the growth check gone, and once exactly as it was. Every shape
// below has to answer the same either way, and the ones that must not be
// guarded at all are the point of most of them.

const src = [1, 2, 3, 4, 5];

// The destination is longer, the same length, and shorter. Only the first two
// take the fast copy; the third has to grow as it goes.
const longer = [0, 0, 0, 0, 0, 0, 0];
for (let i = 0; i < src.length; i++) longer[i] = src[i]! * 2;
console.log("longer :", longer.join(","), longer.length);

const same = [0, 0, 0, 0, 0];
for (let i = 0; i < src.length; i++) same[i] = src[i]! * 2;
console.log("same   :", same.join(","), same.length);

const shorter: number[] = [];
for (let i = 0; i < src.length; i++) shorter[i] = src[i]! * 2;
console.log("shorter:", shorter.join(","), shorter.length);

// Leaving early must leave the destination exactly as long as JavaScript does,
// which is why the guard tests rather than growing up front.
const broke: number[] = [];
for (let i = 0; i < src.length; i++) { if (i === 2) break; broke[i] = i; }
console.log("break  :", broke.join(","), broke.length);

const skipped = [0, 0, 0, 0, 0];
for (let i = 0; i < src.length; i++) { if (i % 2 === 1) continue; skipped[i] = 9; }
console.log("cont   :", skipped.join(","), skipped.length);

// A loop that never runs must not touch the destination at all.
const empty: number[] = [];
const never: number[] = [];
for (let i = 0; i < empty.length; i++) never[i] = 1;
console.log("never  :", never.length);

// A second store at another index can grow it, so this one is not guarded.
const two: number[] = [0, 0, 0, 0, 0];
for (let i = 0; i < src.length; i++) { two[i] = i; two[i + 5] = i * 10; }
console.log("two    :", two.join(","), two.length);

// Pushing inside the body changes the length under the guard, so nor is this.
const pushed: number[] = [0, 0, 0, 0, 0];
for (let i = 0; i < src.length; i++) { pushed[i] = i; pushed.push(i); }
console.log("push   :", pushed.join(","), pushed.length);

// Several destinations at once, each needing its own length tested.
const p = [0, 0, 0, 0, 0];
const q: number[] = [];
for (let i = 0; i < src.length; i++) { p[i] = src[i]! + 1; q[i] = src[i]! - 1; }
console.log("three  :", p.join(","), q.join(","));

// Two names for one array: the guard is about lengths, not identity.
const one = [0, 0, 0, 0, 0];
const alias = one;
for (let i = 0; i < src.length; i++) alias[i] = src[i]! * 3;
console.log("alias  :", one.join(","), alias.length);

// Nested, where the inner loop's bound is a different array.
const grid: number[] = [0, 0, 0, 0];
const rows = [1, 2];
const cols = [1, 2, 3, 4];
for (let r = 0; r < rows.length; r++) {
  for (let c = 0; c < cols.length; c++) grid[c] = grid[c]! + rows[r]! * cols[c]!;
}
console.log("nested :", grid.join(","));

// The destination is read as well as written, so the fast copy has to keep the
// two agreeing about where the payload is.
const rw = [10, 20, 30, 40, 50];
for (let i = 0; i < src.length; i++) rw[i] = rw[i]! + src[i]!;
console.log("rw     :", rw.join(","));

// A throw out of the middle leaves the destination where JavaScript leaves it.
const thrown: number[] = [];
try {
  for (let i = 0; i < src.length; i++) { thrown[i] = i; if (i === 2) throw new Error("stop"); }
} catch (e) { console.log("threw  :", thrown.join(","), thrown.length); }
