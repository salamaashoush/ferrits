// Test Iterator.prototype.{includes, join, chunks, windows} (stage proposals
// beyond Node 26.10, so tested under tests/runtime rather than conformance).

function assert(cond: boolean, msg: string): void {
  if (!cond) throw new Error("FAIL: " + msg);
}

// includes
assert([1, 2, 3].values().includes(2) === true, "includes hit");
assert([1, 2, 3].values().includes(9) === false, "includes miss");
assert(["a", "b"].values().includes("b") === true, "includes str");

// join
assert([1, 2, 3].values().join("-") === "1-2-3", "join sep");
assert(["x", "y"].values().join() === "x,y", "join default sep");
assert(([] as number[]).values().join(",") === "", "join empty");

// chunks
const c1 = [1, 2, 3, 4, 5].values().chunks(2).toArray();
assert(JSON.stringify(c1) === "[[1,2],[3,4],[5]]", "chunks 2: " + JSON.stringify(c1));
const c2 = [1, 2, 3, 4].values().chunks(2).toArray();
assert(JSON.stringify(c2) === "[[1,2],[3,4]]", "chunks exact");
const c3 = ([] as number[]).values().chunks(3).toArray();
assert(JSON.stringify(c3) === "[]", "chunks empty");

// windows
const w1 = [1, 2, 3, 4].values().windows(2).toArray();
assert(JSON.stringify(w1) === "[[1,2],[2,3],[3,4]]", "windows 2: " + JSON.stringify(w1));
const w2 = [1, 2].values().windows(3).toArray();
assert(JSON.stringify(w2) === "[]", "windows larger than len");

// RangeError on invalid size
let threwChunk = false;
try {
  [1, 2].values().chunks(0).toArray();
} catch (e) {
  threwChunk = e instanceof RangeError;
}
assert(threwChunk, "chunks(0) throws RangeError");

let threwWin = false;
try {
  [1, 2].values().windows(-1).toArray();
} catch (e) {
  threwWin = e instanceof RangeError;
}
assert(threwWin, "windows(-1) throws RangeError");

console.log("iterator_extra_helpers ok");
