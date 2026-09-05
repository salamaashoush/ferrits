// A `bigint` divided by more than one limb, which is the shape the general
// division path is for.
//
// It used to be a loop over every *bit* of the dividend with an O(limbs)
// subtract inside it, which is what a two-limb divisor was enough to reach:
// the multiply-and-take-a-remainder loop below was 111 milliseconds against
// node's 14. Knuth's algorithm D is one estimated digit and one
// multiply-and-subtract per limb of quotient instead.
const N = 300000;
const M = 1234567890123456789n;
const start = Date.now();
let s = 0n;
for (let i = 0; i < N; i++) { s = (s + M * BigInt(i)) % 987654321987654321n; }
console.log("bigintdiv:" + (Date.now() - start));
console.log("check:" + s);
