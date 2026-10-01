// A parameter with a default and no annotation takes the default's type,
// widened, in a closure and a nested function as well as at the top level.

const cores = (us = "", period = "") => `${us.length}:${period.length}`;
console.log(cores(), cores("200000", "100000"));

function outer(): number[] {
  const seen: number[] = [];
  function grow(count = 1): void {
    seen.push(seen.length + count);
  }
  grow();
  grow(10);
  return seen;
}
console.log(outer());

const step = (from = 0, by = 1.5, wrap = false) => (wrap ? (from + by) % 2 : from + by);
console.log(step(), step(1), step(1, 1, true));

const limit = (behind = Infinity) => behind > 3;
console.log(limit(), limit(2));
